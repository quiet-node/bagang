//! Accounts as stored (ADR-0023 decision 1, ADR-0024 decisions 12 and 13): created and closed through the journal, never deleted.

use super::journal::Record;
use super::{ConnectionId, Journal, Reader, StorageError};
use jiff::Timestamp;
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};

/// An account's identifier.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    serde::Serialize,
    serde::Deserialize,
    rmcp::schemars::JsonSchema,
)]
#[schemars(crate = "rmcp::schemars")]
#[serde(transparent)]
pub(crate) struct AccountId(pub(crate) i64);

/// A stored account. The institution and the last four digits are set only for an account a provider supplied.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct Account {
    pub(crate) id: AccountId,
    pub(crate) name: String,
    pub(crate) institution: Option<String>,
    pub(crate) last_four: Option<String>,
    pub(crate) closed: bool,
}

impl Account {
    /// The account of a row whose first columns are the identifier, name, institution, last four digits, and whether it is closed.
    pub(super) fn stored(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            id: AccountId(row.get(0)?),
            name: row.get(1)?,
            institution: row.get(2)?,
            last_four: row.get(3)?,
            closed: row.get(4)?,
        })
    }
}

/// The journal's field for the bank's account that a stored account was given.
pub(super) const BANK_ACCOUNT: &str = "bank_account";

impl Journal<'_> {
    /// Journals the owner's answer that the provider's `provider_account` of `connection` belongs to `account`, with the name and last digits the bank reports for it. The newest answer for a bank's account is the one in force, also when no account row names it.
    pub(super) fn give_bank_account(
        &mut self,
        account: AccountId,
        connection: ConnectionId,
        provider_account: &str,
        name: &str,
        last_four: Option<&str>,
    ) -> Result<(), StorageError> {
        let answer = json!({
            "provider_connection": connection.0,
            "provider_account": provider_account,
            "name": name,
            "last_four": last_four,
        });
        self.record(
            Record::Account(account),
            Some(BANK_ACCOUNT),
            None,
            Some(&answer),
        )
    }

    /// Opens or closes `account`, and gives it the feed `feed`, a connection and the provider's identifier for the account, or none. An account with a feed counts as listed by the bank now. Journals each field that changes.
    pub(super) fn set_feed(
        &mut self,
        account: AccountId,
        feed: Option<(ConnectionId, &str)>,
        closed: bool,
    ) -> Result<(), StorageError> {
        let old: (bool, Option<i64>, Option<String>) = self.tx.query_row(
            "SELECT closed, provider_connection_id, provider_account FROM accounts WHERE id = ?1",
            params![account.0],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?;
        let (connection, provider_account) = feed
            .map(|(connection, account)| (connection.0, account))
            .unzip();
        self.tx.execute(
            "UPDATE accounts SET closed = ?1, provider_connection_id = ?2, provider_account = ?3, last_listed_at = ?4 WHERE id = ?5",
            params![
                closed,
                connection,
                provider_account,
                connection.map(|_| self.now),
                account.0
            ],
        )?;
        for (field, old, new) in [
            ("closed", json!(old.0), json!(closed)),
            ("provider_connection", json!(old.1), json!(connection)),
            ("provider_account", json!(old.2), json!(provider_account)),
        ] {
            if old != new {
                self.record(
                    Record::Account(account),
                    Some(field),
                    Some(&old),
                    Some(&new),
                )?;
            }
        }
        Ok(())
    }

    /// Stores a new open account with no provider, and journals the new row under its column names.
    pub(crate) fn create_account(&mut self, name: &str) -> Result<AccountId, StorageError> {
        self.tx
            .execute("INSERT INTO accounts (name) VALUES (?1)", params![name])?;
        let account = AccountId(self.tx.last_insert_rowid());
        let row = json!({
            "name": name,
            "institution": null,
            "last_four": null,
            "closed": false,
        });
        self.record(Record::Account(account), None, None, Some(&row))?;
        Ok(account)
    }

    /// Marks an account closed, and journals the change. The row is kept. Closing a closed account changes nothing and returns false. An account whose provider connection exists, not removed, is refused, because the bank still sends its purchases, unless [`Reader::unlisted_accounts`] names it: removing the connection closes the others (ADR-0024 decision 13). `keys_stored` says whether Plaid keys are stored: without them the status names no account, so none is closed here either.
    pub(crate) fn close_account(
        &mut self,
        account: AccountId,
        keys_stored: bool,
    ) -> Result<bool, StorageError> {
        let (closed, connected): (bool, bool) = self
            .tx
            .query_row(
                "SELECT accounts.closed, provider_connections.removed_at IS NULL AND provider_connections.id IS NOT NULL
                 FROM accounts LEFT JOIN provider_connections ON provider_connections.id = accounts.provider_connection_id
                 WHERE accounts.id = ?1",
                params![account.0],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?
            .ok_or(StorageError::AccountNotFound)?;
        if closed {
            return Ok(false);
        }
        if connected && !self.unlisted(account, keys_stored)? {
            return Err(StorageError::AccountConnected);
        }
        self.tx.execute(
            "UPDATE accounts SET closed = 1 WHERE id = ?1",
            params![account.0],
        )?;
        self.record(
            Record::Account(account),
            Some("closed"),
            Some(&json!(false)),
            Some(&json!(true)),
        )?;
        Ok(true)
    }

    /// Whether the bank's list has not named `account` for so long that the status warns about it.
    fn unlisted(&self, account: AccountId, keys_stored: bool) -> Result<bool, StorageError> {
        let now = Timestamp::from_millisecond(self.now)
            .map_err(|error| StorageError::Internal(Box::new(error)))?;
        let reader = Reader { conn: self.tx };
        let live = reader.live_connections(keys_stored, now)?;
        let unlisted = reader.unlisted_accounts(&live, now)?;
        Ok(unlisted.iter().any(|(unlisted, _)| *unlisted == account))
    }

    /// Opens each closed account of `connection` whose provider's identifier is in `listed`, because the bank's list names it again and its purchases arrive (ADR-0013 decision 8). A connection that is removed, or is no longer `provider_item`, opens none.
    pub(super) fn open_listed(
        &mut self,
        connection: ConnectionId,
        provider_item: &str,
        listed: &str,
    ) -> Result<(), StorageError> {
        let closed: Vec<(AccountId, String)> = {
            let mut statement = self.tx.prepare(
                "SELECT accounts.id, provider_account
                 FROM accounts JOIN provider_connections ON provider_connections.id = provider_connection_id
                 WHERE provider_connections.id = ?1 AND provider_item = ?2 AND removed_at IS NULL
                     AND closed = 1 AND provider_account IN (SELECT value FROM json_each(?3))
                 ORDER BY accounts.id",
            )?;
            let rows = statement
                .query_map(params![connection.0, provider_item, listed], |row| {
                    Ok((AccountId(row.get(0)?), row.get(1)?))
                })?;
            rows.collect::<Result<_, _>>()?
        };
        for (account, provider_account) in closed {
            self.set_feed(account, Some((connection, &provider_account)), false)?;
        }
        Ok(())
    }
}

impl Reader<'_> {
    /// At most `limit` accounts, closed ones included, in the order made, starting at the account `from` when given.
    pub(crate) fn accounts(
        &self,
        from: Option<AccountId>,
        limit: usize,
    ) -> Result<Vec<Account>, StorageError> {
        let mut statement = self.conn.prepare(
            "SELECT id, name, institution, last_four, closed FROM accounts
             WHERE id >= ?1 ORDER BY id LIMIT ?2",
        )?;
        let from = from.map_or(i64::MIN, |account| account.0);
        let limit =
            i64::try_from(limit).map_err(|error| StorageError::Internal(Box::new(error)))?;
        let rows = statement.query_map(params![from, limit], Account::stored)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// How many accounts exist, closed ones included.
    pub(crate) fn accounts_total(&self) -> Result<u64, StorageError> {
        let count: i64 = self
            .conn
            .query_row("SELECT count(*) FROM accounts", [], |row| row.get(0))?;
        u64::try_from(count).map_err(|error| StorageError::Internal(Box::new(error)))
    }
}

/// A connection's bank, and whether the connection was removed.
pub(super) struct Bank {
    pub(super) environment: String,
    /// Plaid's identifier for the bank, when Plaid named one.
    pub(super) institution: Option<String>,
    pub(super) removed: bool,
}

impl Bank {
    /// Whether both are surely one bank. A bank Plaid has not named is no other connection's.
    pub(super) fn is(&self, other: &Self) -> bool {
        self.may_be(other) && self.institution.is_some() && other.institution.is_some()
    }

    /// Whether both can be one bank, as far as Plaid has named them.
    pub(super) fn may_be(&self, other: &Self) -> bool {
        self.environment == other.environment
            && (self.institution == other.institution
                || self.institution.is_none()
                || other.institution.is_none())
    }
}

/// The bank of `connection`.
fn bank_of(conn: &Connection, connection: ConnectionId) -> Result<Bank, StorageError> {
    conn.query_row(
        "SELECT environment, provider_institution, removed_at IS NOT NULL FROM provider_connections WHERE id = ?1",
        params![connection.0],
        |row| {
            Ok(Bank {
                environment: row.get(0)?,
                institution: row.get(1)?,
                removed: row.get(2)?,
            })
        },
    )
    .optional()?
    .ok_or(StorageError::ConnectionNotFound)
}

/// The banks of the connections that ever reported each account, as the journal holds them. An account that no connection reported is left out.
pub(super) fn reporters(conn: &Connection) -> Result<BTreeMap<AccountId, Vec<Bank>>, StorageError> {
    let mut statement = conn.prepare(
        "SELECT reports.account_id, reporter.environment, reporter.provider_institution, reporter.removed_at IS NOT NULL
         FROM (
             SELECT account_id,
                 json_extract(new_value, CASE WHEN field IS NULL THEN '$.provider_connection' ELSE '$' END) AS connection
             FROM journal_entries
             WHERE account_id IS NOT NULL AND (field IS NULL OR field = 'provider_connection')
         ) AS reports
         JOIN provider_connections AS reporter ON reporter.id = reports.connection",
    )?;
    let mut rows = statement.query([])?;
    let mut reporters: BTreeMap<AccountId, Vec<Bank>> = BTreeMap::new();
    while let Some(row) = rows.next()? {
        let banks = reporters.entry(AccountId(row.get(0)?)).or_default();
        banks.push(Bank {
            environment: row.get(1)?,
            institution: row.get(2)?,
            removed: row.get(3)?,
        });
    }
    Ok(reporters)
}

/// The accounts that the bank of `connection`, and no other bank, ever reported, as the journal holds it. Banks are told apart by Plaid's identifier in one environment, never by name, because two banks can have the same name. A bank Plaid has not named is no other connection's bank, nor its own.
pub(super) fn accounts_of_bank(
    conn: &Connection,
    connection: ConnectionId,
) -> Result<BTreeSet<AccountId>, StorageError> {
    let asked = bank_of(conn, connection)?;
    Ok(reporters(conn)?
        .into_iter()
        .filter(|(_, banks)| banks.iter().all(|bank| bank.is(&asked)))
        .map(|(account, _)| account)
        .collect())
}

#[cfg(test)]
mod tests;
