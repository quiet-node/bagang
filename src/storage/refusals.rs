//! Refused provider transactions (ADR-0023 decision 36): each transaction the engine refuses is kept with what could be read of it, and no description, until the bank's latest word resolves it. Only the provider sync stores and resolves one, in its own batch, and none is ever undone or deleted.

use super::journal::{Journal, Record};
use super::sync::{ConnectionId, RefusalId};
use super::{Reader, StorageError};
use crate::money::Cents;
use crate::plaid::Refused;
use jiff::civil::Date;
use rusqlite::{OptionalExtension, params};
use serde_json::json;

/// Why a stored transaction was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Reason {
    MoreThanTwoDecimals,
    Unreadable,
    /// Its account is not one of the connection's accounts.
    UnknownAccount,
    /// It is not in US dollars, or the bank sent no currency code (ADR-0023 decision 25).
    NotUsd,
}

impl Reason {
    fn stored(self) -> &'static str {
        match self {
            Self::MoreThanTwoDecimals => "more_than_two_decimals",
            Self::Unreadable => "unreadable",
            Self::UnknownAccount => "unknown_account",
            Self::NotUsd => "not_usd",
        }
    }

    fn from_stored(text: &str) -> Result<Self, StorageError> {
        match text {
            "more_than_two_decimals" => Ok(Self::MoreThanTwoDecimals),
            "unreadable" => Ok(Self::Unreadable),
            "unknown_account" => Ok(Self::UnknownAccount),
            "not_usd" => Ok(Self::NotUsd),
            _ => Err(StorageError::Internal(
                "a refused transaction holds an unknown reason".into(),
            )),
        }
    }

    /// The plain warning given with each count of this reason.
    fn warning(self) -> &'static str {
        match self {
            Self::NotUsd => NOT_IN_US_DOLLARS,
            Self::MoreThanTwoDecimals | Self::Unreadable | Self::UnknownAccount => NOT_TAKEN_IN,
        }
    }
}

impl From<Refused> for Reason {
    fn from(refused: Refused) -> Self {
        match refused {
            Refused::MoreThanTwoDecimals => Self::MoreThanTwoDecimals,
            Refused::Unreadable => Self::Unreadable,
            Refused::NotUsd => Self::NotUsd,
        }
    }
}

/// How the bank's latest word resolved a refusal.
#[derive(Clone, Copy)]
pub(super) enum Resolution {
    /// A readable copy was taken in.
    Readable,
    /// The bank removed the transaction.
    Removed,
    /// The bank sent the transaction again, and it was refused again.
    RefusedAgain,
}

impl Resolution {
    fn stored(self) -> &'static str {
        match self {
            Self::Readable => "readable",
            Self::Removed => "removed",
            Self::RefusedAgain => "refused_again",
        }
    }
}

/// A refusal about to be stored.
pub(super) struct NewRefusal<'a> {
    pub(super) identifier: Option<&'a str>,
    pub(super) account: Option<&'a str>,
    pub(super) amount_text: Option<String>,
    pub(super) posted_date: Option<String>,
    pub(super) reason: Reason,
}

/// The decimal text of an amount, such as `-12.50`, made with integer arithmetic only.
pub(super) fn amount_text(amount: Cents) -> String {
    let count = amount.count();
    let sign = if count < 0 { "-" } else { "" };
    let cents = count.unsigned_abs();
    format!("{sign}{}.{:02}", cents / 100, cents % 100)
}

/// The refused transactions still open, for one connection and reason (ADR-0025 decision 27).
#[derive(Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct RefusedCount {
    pub(crate) connection: ConnectionId,
    pub(crate) reason: Reason,
    pub(crate) count: u64,
    pub(crate) warning: &'static str,
}

/// The warning for a copy that Bagang could not take in.
const NOT_TAKEN_IN: &str = "Bagang could not take in a copy of these transactions that the bank sent. Each can be missing from the totals or counted with an earlier amount and date, so totals can be lower or higher than the bank reports. One leaves this list only when the bank later sends a copy that Bagang can take in, or removes the transaction.";

/// The warning for transactions that are not in US dollars.
const NOT_IN_US_DOLLARS: &str = "These bank transactions are not in US dollars, so Bagang does not take them in and no total includes them. Say so when you give the totals. If one was taken in as US dollars before, that earlier amount is still counted. One leaves this count when the bank removes it or sends it in US dollars. For a removed connection it stays, and a new connection may have sent the same transaction again.";

impl Journal<'_> {
    /// Resolves the open refusal of `identifier` from `connection`, if there is one, and journals it.
    pub(super) fn resolve_refusal(
        &mut self,
        connection: ConnectionId,
        identifier: &str,
        resolution: Resolution,
    ) -> Result<(), StorageError> {
        let open: Option<i64> = self
            .tx
            .query_row(
                "SELECT id FROM refused_transactions
                 WHERE provider_connection_id = ?1 AND source_identifier = ?2 AND resolution IS NULL",
                params![connection.0, identifier],
                |row| row.get(0),
            )
            .optional()?;
        let Some(id) = open else {
            return Ok(());
        };
        self.tx.execute(
            "UPDATE refused_transactions SET resolution = ?1, resolved_batch_id = ?2 WHERE id = ?3",
            params![resolution.stored(), self.batch.0, id],
        )?;
        self.record(
            Record::RefusedTransaction(RefusalId(id)),
            Some("resolution"),
            None,
            Some(&json!(resolution.stored())),
        )
    }

    /// Stores a refusal from `connection` and journals it. An open refusal of the same identifier is resolved as refused again first.
    pub(super) fn refuse(
        &mut self,
        connection: ConnectionId,
        refusal: NewRefusal<'_>,
    ) -> Result<(), StorageError> {
        if let Some(identifier) = refusal.identifier {
            self.resolve_refusal(connection, identifier, Resolution::RefusedAgain)?;
        }
        self.tx.execute(
            "INSERT INTO refused_transactions
                 (provider_connection_id, source_identifier, provider_account, amount_text, posted_date, reason,
                  refused_batch_id)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                connection.0,
                refusal.identifier,
                refusal.account,
                refusal.amount_text,
                refusal.posted_date,
                refusal.reason.stored(),
                self.batch.0
            ],
        )?;
        let id = RefusalId(self.tx.last_insert_rowid());
        let row = json!({
            "connection": connection.0,
            "source_identifier": refusal.identifier,
            "provider_account": refusal.account,
            "amount_text": refusal.amount_text,
            "posted_date": refusal.posted_date,
            "reason": refusal.reason.stored(),
        });
        self.record(Record::RefusedTransaction(id), None, None, Some(&row))
    }
}

impl Reader<'_> {
    /// The refused transactions still open, counted per connection and reason, removed connections included. With a `period`, first and last day included, one that is not in US dollars counts only when its posted date is in the period or not known, or when an earlier copy in US dollars is stored, its link is live, and its stored posted date is in the period; every other reason counts whatever the period (ADR-0025 decision 27). Reads every refusal once.
    pub(crate) fn refused_counts(
        &self,
        period: Option<(Date, Date)>,
    ) -> Result<Vec<RefusedCount>, StorageError> {
        let (from, to) = period
            .map(|(from, to)| (from.to_string(), to.to_string()))
            .unzip();
        let mut statement = self.conn.prepare(
            "SELECT provider_connection_id, reason, count(*) FROM refused_transactions
             WHERE resolution IS NULL
                 AND (
                     ?1 IS NULL OR reason <> 'not_usd' OR posted_date IS NULL OR posted_date BETWEEN ?1 AND ?2
                     OR EXISTS (
                         SELECT 1 FROM live_transaction_links AS links
                         JOIN transactions ON transactions.id = links.transaction_id
                         WHERE links.provider_connection_id = refused_transactions.provider_connection_id
                             AND links.source_identifier = refused_transactions.source_identifier
                             AND transactions.posted_date BETWEEN ?1 AND ?2
                     )
                 )
             GROUP BY provider_connection_id, reason
             ORDER BY provider_connection_id, reason",
        )?;
        let rows = statement.query_map(params![from, to], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
            ))
        })?;
        let mut counts = Vec::new();
        for row in rows {
            let (connection, reason, count) = row?;
            let reason = Reason::from_stored(&reason)?;
            counts.push(RefusedCount {
                connection: ConnectionId(connection),
                reason,
                count: u64::try_from(count)
                    .map_err(|error| StorageError::Internal(Box::new(error)))?,
                warning: reason.warning(),
            });
        }
        Ok(counts)
    }
}
