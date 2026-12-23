//! Accounts as stored (ADR-0023 decision 1, ADR-0024 decisions 12 and 13): created and closed through the journal, never deleted.

use super::journal::Record;
use super::{ConnectionId, Journal, Reader, StorageError};
use rusqlite::{OptionalExtension, Row, params};
use serde_json::json;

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

impl Journal<'_> {
    /// Opens or closes `account`, and gives it the feed `feed`, a connection and the provider's identifier for the account, or none. Journals each field that changes.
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
            "UPDATE accounts SET closed = ?1, provider_connection_id = ?2, provider_account = ?3 WHERE id = ?4",
            params![closed, connection, provider_account, account.0],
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

    /// Marks an account closed, and journals the change. The row is kept. Closing a closed account changes nothing and returns false. An account whose provider connection exists, not removed, is refused: removing the connection closes it (ADR-0024 decision 13).
    pub(crate) fn close_account(&mut self, account: AccountId) -> Result<bool, StorageError> {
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
        if connected {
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

#[cfg(test)]
mod tests;
