//! Provider connections, transactions, and their links as stored, and one provider update applied whole (ADR-0013 decisions 3, 10, 11 and 13, ADR-0023 decisions 2, 4, 5 and 28).

use super::journal::{self, Actor, Journal, Mode, NewBatch, Operation, Record};
use super::refusals::{self, NewRefusal, Resolution};
use super::rules::Setter;
use super::undo::Category;
use super::{AccountId, BatchId, CategoryId, Database, Reader, Reply, StorageError};
use crate::plaid::{Changes, Environment, History, List};
use crate::secret::Secret;
use jiff::Timestamp;
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use serde_json::json;

/// The transaction held that a posted transaction of account `?1`, with amount `?2` on posted date `?3`, matches for provider connection `?4` (ADR-0006 decisions 2, 6 and 10): a posted transaction of the account with that amount and posted date, not marked as a duplicate and with no live link to the account's live feed on the connection, whatever its other links, so a purchase only an ended feed of the account links is matched (ADR-0023 decision 18). The one the most live sources report is taken first; among those no live source reports, one that holds a category is taken before one that holds none, so a purchase sent again is counted on the copy that holds its category; then the oldest, so the copies each source reports stay nested: each source links to the same transactions, two real purchases of one amount stay two, and as many are counted as the source that reports the most.
pub(super) const MATCH: &str = "SELECT id FROM transactions
     WHERE account_id = ?1 AND amount = ?2 AND posted_date = ?3
         AND state = 'posted' AND duplicate_of_id IS NULL
         AND NOT EXISTS (
             SELECT 1 FROM transaction_links
             WHERE transaction_links.transaction_id = transactions.id AND transaction_links.provider_connection_id = ?4
                 AND transaction_links.provider_account = (SELECT provider_account FROM accounts WHERE id = ?1)
                 AND transaction_links.removed_at IS NULL
         )
     ORDER BY (
             SELECT count(*) FROM live_transaction_links WHERE live_transaction_links.transaction_id = transactions.id
         ) DESC,
         category_id IS NULL AND NOT EXISTS (
             SELECT 1 FROM live_transaction_links WHERE live_transaction_links.transaction_id = transactions.id
         ),
         id
     LIMIT 1";

/// A provider connection's identifier.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
#[serde(transparent)]
pub(crate) struct ConnectionId(pub(crate) i64);

/// One provider account of one connection, the source a provider link names (ADR-0023 decision 5). An account row names its live feed; a feed whose identifier the provider replaced has ended.
#[derive(Clone, Copy)]
struct Feed<'a> {
    connection: ConnectionId,
    /// The provider's identifier for the account.
    account: &'a str,
}

/// A transaction's identifier.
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
pub(crate) struct TransactionId(pub(crate) i64);

/// A link's identifier.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize)]
#[serde(transparent)]
pub(crate) struct LinkId(pub(crate) i64);

/// A stored refusal's identifier (ADR-0023 decision 36).
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(transparent)]
pub(crate) struct RefusalId(pub(crate) i64);

/// A sync that failed.
pub(crate) struct SyncFailure {
    /// The words the owner reads as the connection's error. They name no secret.
    pub(crate) reason: String,
    /// Whether the owner must sign in again (ADR-0013 decision 6).
    pub(crate) needs_repair: bool,
    /// When the sync failed.
    pub(crate) now: Timestamp,
}

/// A connection the poll fetches: one that is not removed. Its `Debug` prints the token as `[redacted]`.
#[derive(Debug)]
pub(crate) struct PolledConnection {
    pub(crate) id: ConnectionId,
    /// The provider's identifier for the connection.
    pub(crate) provider_item: String,
    pub(crate) access_token: Secret,
    /// The stored bookmark, empty before the first fetch.
    pub(crate) cursor: String,
    /// When a sync last succeeded, in milliseconds, or `None` before the first.
    pub(crate) last_ok_at: Option<i64>,
    /// Whether the last sync failed.
    pub(crate) failing: bool,
    /// Whether Plaid asked for a repair that the owner has not made.
    pub(crate) repair_needed: bool,
    /// When the owner last repaired the connection, in milliseconds.
    pub(crate) repaired_at: Option<i64>,
    /// When the connection's last sync failed, in milliseconds, or `None` when it is not failing or failed before this time was kept.
    pub(crate) poll_failed_at: Option<i64>,
    /// Whether the provider reported the connection's whole history imported.
    pub(crate) history_complete: bool,
}

/// A connection's access token, read for an owner command, and whether the connection was removed. Its `Debug` prints the token as `[redacted]`.
#[derive(Debug)]
pub(crate) struct ConnectionToken {
    pub(crate) access_token: Secret,
    pub(crate) removed: bool,
}

/// What applying one update changed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Applied {
    /// The batch of the update, or `None` when it changed nothing.
    pub(crate) batch: Option<BatchId>,
    /// Transactions stored for the first time.
    pub(crate) added: usize,
    /// Posted transactions linked to a transaction already held that they match (ADR-0006 decisions 2 and 5).
    pub(crate) linked: usize,
    /// Transactions held from this connection whose bank facts changed, or that the connection reported again after removing them.
    pub(crate) updated: usize,
    /// Links this connection ended.
    pub(crate) removed: usize,
    /// Posted transactions linked to the pending transaction they replaced.
    pub(crate) replaced_pending: usize,
    /// Transactions not stored because their account is not one of this connection's accounts: each is kept as a refusal.
    pub(crate) unknown_account: usize,
    /// Refused transactions kept, those for an unknown account included (ADR-0023 decision 36).
    pub(crate) refused: usize,
}

impl Reader<'_> {
    /// Every connection that is not removed, oldest first, with the state that tells whether its sync is due.
    pub(crate) fn connections_to_poll(&self) -> Result<Vec<PolledConnection>, StorageError> {
        let mut statement = self.conn.prepare(
            "SELECT id, provider_item, access_token, cursor, last_ok_at, last_error IS NOT NULL, repair_needed_at IS NOT NULL, repaired_at, last_failed_at, history_complete
             FROM provider_connections WHERE removed_at IS NULL ORDER BY id",
        )?;
        let rows = statement.query_map([], |row| {
            Ok(PolledConnection {
                id: ConnectionId(row.get(0)?),
                provider_item: row.get(1)?,
                access_token: Secret::new(row.get(2)?),
                cursor: row.get(3)?,
                last_ok_at: row.get(4)?,
                failing: row.get(5)?,
                repair_needed: row.get(6)?,
                repaired_at: row.get(7)?,
                poll_failed_at: row.get(8)?,
                history_complete: row.get(9)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Each live connection of `environment` that has no identifier for its bank, oldest first: its identifier, Plaid's identifier for it, and its access token.
    pub(crate) fn unnamed_connections(
        &self,
        environment: Environment,
    ) -> Result<Vec<(ConnectionId, String, Secret)>, StorageError> {
        let mut statement = self.conn.prepare(
            "SELECT id, provider_item, access_token FROM provider_connections
             WHERE environment = ?1 AND provider_institution IS NULL AND removed_at IS NULL ORDER BY id",
        )?;
        let rows = statement.query_map([environment.as_str()], |row| {
            Ok((
                ConnectionId(row.get(0)?),
                row.get(1)?,
                Secret::new(row.get(2)?),
            ))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The access token of connection `id`, and whether it was removed, or `None` when no connection has this identifier.
    pub(crate) fn connection_token(
        &self,
        id: ConnectionId,
    ) -> Result<Option<ConnectionToken>, StorageError> {
        Ok(self
            .conn
            .query_row(
                "SELECT access_token, removed_at IS NOT NULL FROM provider_connections WHERE id = ?1",
                [id.0],
                |row| {
                    Ok(ConnectionToken {
                        access_token: Secret::new(row.get(0)?),
                        removed: row.get(1)?,
                    })
                },
            )
            .optional()?)
    }

    /// The Plaid environment of each stored provider connection, removed ones included, and of each connection still to be removed at Plaid, each named once. An environment the schema does not allow is an error.
    pub(crate) fn connection_environments(&self) -> Result<Vec<Environment>, StorageError> {
        let mut statement = self.conn.prepare(
            "SELECT environment FROM provider_connections
             UNION SELECT environment FROM connections_to_remove ORDER BY environment",
        )?;
        let rows = statement.query_map([], |row| row.get::<_, String>(0))?;
        rows.map(|name| environment(&name?)).collect()
    }
}

/// The environment of the stored name `name`.
pub(super) fn environment(name: &str) -> Result<Environment, StorageError> {
    Environment::parse(name).ok_or_else(|| {
        StorageError::Internal("a provider connection names an unknown environment".into())
    })
}

impl Database {
    /// Applies one whole update from `connection` in one write transaction: the bank facts of the transactions the connection still links, then the removed transactions, then the added and modified ones matched or stored, then the links from posted to pending transactions, then the new bookmark and the history status (ADR-0013 decision 3). An update that changes nothing writes no batch, but its bookmark is still saved. Any failure saves nothing, the bookmark included.
    ///
    /// `provider_item` is the provider's identifier of the connection the update was fetched for, and `from` the bookmark the fetch began from. When the connection stored under `connection` is no longer that one, or its bookmark is no longer `from`, such as after a restore replaced the database while the update was fetched, nothing is saved, so no change is applied to another connection and no change between the two bookmarks is skipped; the connection's next sync fetches again from the stored one. When the connection was removed while the update was fetched, nothing is saved and the answer is [`StorageError::ConnectionRemoved`].
    pub(crate) fn apply_changes(
        &self,
        connection: ConnectionId,
        provider_item: String,
        from: String,
        changes: Changes,
        now: Timestamp,
    ) -> Reply<Result<Applied, StorageError>> {
        let batch = NewBatch {
            actor: Actor::Engine,
            operation: Operation::ProviderSync,
            now,
        };
        let (reply, receiver) = tokio::sync::oneshot::channel();
        self.writer.submit(Box::new(move |conn| {
            let written = journal::write_batch_keeping(
                conn,
                &batch,
                |journal| journal.apply(connection, &changes),
                |tx| keep(tx, connection, &provider_item, &from, &changes, now),
            );
            let _ = reply.send(written.map(|(batch, applied)| Applied { batch, ..applied }));
        }));
        receiver
    }

    /// Records `failure` on `connection`, unless the owner finished a repair after the sync read `repaired_at`: the failure then says nothing about the repaired connection, which stays due at once. A connection that is no longer `provider_item`, because a restore put another in its place, keeps its state too. It is the engine's own bookkeeping and writes no batch.
    pub(crate) fn record_sync_failure(
        &self,
        connection: ConnectionId,
        provider_item: String,
        repaired_at: Option<i64>,
        failure: SyncFailure,
    ) -> Reply<Result<(), StorageError>> {
        let (reply, receiver) = tokio::sync::oneshot::channel();
        self.writer.submit(Box::new(move |conn| {
            let _ = reply.send(save_failure(conn, connection, failure, |item, repaired| {
                item == provider_item && repaired == repaired_at
            }));
        }));
        receiver
    }

    /// Records `reason` as the connection's current error, whatever its last repair.
    #[cfg(test)]
    pub(crate) fn record_sync_error(
        &self,
        connection: ConnectionId,
        reason: String,
        now: Timestamp,
    ) -> Reply<Result<(), StorageError>> {
        self.record_any_failure(
            connection,
            SyncFailure {
                reason,
                needs_repair: false,
                now,
            },
        )
    }

    /// Records `reason` as the connection's current error, and that it needs the owner's repair, whatever its last repair.
    #[cfg(test)]
    pub(crate) fn record_repair_needed(
        &self,
        connection: ConnectionId,
        reason: String,
        now: Timestamp,
    ) -> Reply<Result<(), StorageError>> {
        self.record_any_failure(
            connection,
            SyncFailure {
                reason,
                needs_repair: true,
                now,
            },
        )
    }

    #[cfg(test)]
    fn record_any_failure(
        &self,
        connection: ConnectionId,
        failure: SyncFailure,
    ) -> Reply<Result<(), StorageError>> {
        let (reply, receiver) = tokio::sync::oneshot::channel();
        self.writer.submit(Box::new(move |conn| {
            let _ = reply.send(save_failure(conn, connection, failure, |_, _| true));
        }));
        receiver
    }

    /// Stores when the consent of a connection ends, as Plaid reports it, or clears it when Plaid reports none (ADR-0013 decision 6). It is the engine's own bookkeeping and writes no batch. A connection removed meanwhile keeps what it held, and so does one that a restore put under the same identifier, which `provider_item` tells apart.
    pub(crate) fn record_consent_expiry(
        &self,
        connection: ConnectionId,
        provider_item: String,
        ends: Option<Timestamp>,
    ) -> Reply<Result<(), StorageError>> {
        let (reply, receiver) = tokio::sync::oneshot::channel();
        self.writer.submit(Box::new(move |conn| {
            let recorded = (|| {
                let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
                tx.execute(
                    "UPDATE provider_connections SET consent_expires_at = ?1 WHERE id = ?2 AND provider_item = ?3 AND removed_at IS NULL",
                    params![ends.map(Timestamp::as_millisecond), connection.0, provider_item],
                )?;
                tx.commit()?;
                Ok(())
            })();
            let _ = reply.send(recorded);
        }));
        receiver
    }

    /// Removes a connection at the owner's command, in one owner batch that cannot be undone: marks it removed at `now`, so polling it stops, ends its links to pending transactions, which it can never post, and closes its accounts. Its links to posted transactions stay live, so its transactions stay counted (ADR-0013 decision 13). A waiting repair sign-in of the connection is cancelled, as bookkeeping in the same transaction. Returns false, and writes no batch, when it was already removed.
    pub(crate) fn remove_connection(
        &self,
        connection: ConnectionId,
        now: Timestamp,
    ) -> Reply<Result<bool, StorageError>> {
        let batch = NewBatch {
            actor: Actor::Owner,
            operation: Operation::RemoveConnection,
            now,
        };
        let (reply, receiver) = tokio::sync::oneshot::channel();
        self.writer.submit(Box::new(move |conn| {
            let written = journal::write_batch(conn, &batch, Mode::Save, |journal| {
                let exists = journal
                    .tx
                    .query_row(
                        "SELECT 1 FROM provider_connections WHERE id = ?1",
                        [connection.0],
                        |_| Ok(()),
                    )
                    .optional()?;
                if exists.is_none() {
                    return Err(StorageError::ConnectionNotFound);
                }
                journal.remove_connection(connection)
            });
            let _ = reply.send(written.map(|(batch, ())| batch.is_some()));
        }));
        receiver
    }

    /// Marks a connection the provider no longer knows as removed, ends its links to pending transactions, and closes its accounts, in one batch with the engine as actor. Its links to posted transactions stay live (ADR-0013 decision 13). A waiting repair sign-in of the connection is cancelled, as bookkeeping in the same transaction. A connection already removed changes nothing. A connection that is no longer `provider_item`, because a restore put another in its place, is an error, and stays.
    pub(crate) fn remove_gone_item(
        &self,
        connection: ConnectionId,
        provider_item: String,
        now: Timestamp,
    ) -> Reply<Result<Option<BatchId>, StorageError>> {
        self.remove_gone(connection, now, move |stored| stored == provider_item)
    }

    /// [`Database::remove_gone_item`] for a test that names the connection by its identifier.
    #[cfg(test)]
    pub(crate) fn remove_gone_connection(
        &self,
        connection: ConnectionId,
        now: Timestamp,
    ) -> Reply<Result<Option<BatchId>, StorageError>> {
        self.remove_gone(connection, now, |_| true)
    }

    fn remove_gone(
        &self,
        connection: ConnectionId,
        now: Timestamp,
        still: impl FnOnce(String) -> bool + Send + 'static,
    ) -> Reply<Result<Option<BatchId>, StorageError>> {
        let batch = NewBatch {
            actor: Actor::Engine,
            operation: Operation::ProviderSync,
            now,
        };
        let (reply, receiver) = tokio::sync::oneshot::channel();
        self.writer.submit(Box::new(move |conn| {
            let written = journal::write_batch(conn, &batch, Mode::Save, |journal| {
                let stored = journal.tx.query_row(
                    "SELECT provider_item FROM provider_connections WHERE id = ?1",
                    [connection.0],
                    |row| row.get(0),
                )?;
                if !still(stored) {
                    return Err(StorageError::Internal(
                        "the connection changed while its state was read".into(),
                    ));
                }
                journal.remove_connection(connection)
            });
            let _ = reply.send(written.map(|(batch, ())| batch));
        }));
        receiver
    }

    /// Stores `institution`, Plaid's identifier for the bank of `connection`, when the connection has none, in one batch with the engine as actor, so a second sign-in at the bank is refused (ADR-0013 decision 5). Changes nothing when the connection is removed, is no longer `provider_item`, or when another live connection has the identifier: one bank has one live connection by it.
    pub(crate) fn name_institution(
        &self,
        connection: ConnectionId,
        provider_item: String,
        institution: String,
        now: Timestamp,
    ) -> Reply<Result<Option<BatchId>, StorageError>> {
        let batch = NewBatch {
            actor: Actor::Engine,
            operation: Operation::ProviderSync,
            now,
        };
        let (reply, receiver) = tokio::sync::oneshot::channel();
        self.writer.submit(Box::new(move |conn| {
            let written = journal::write_batch(conn, &batch, Mode::Save, |journal| {
                let named = journal.tx.execute(
                    "UPDATE provider_connections SET provider_institution = ?1
                     WHERE id = ?2 AND provider_item = ?3 AND provider_institution IS NULL AND removed_at IS NULL
                         AND NOT EXISTS (SELECT 1 FROM provider_connections AS other
                             WHERE other.environment = provider_connections.environment
                                 AND other.provider_institution = ?1 AND other.removed_at IS NULL)",
                    params![institution, connection.0, provider_item],
                )?;
                if named == 1 {
                    journal.record(
                        Record::ProviderConnection(connection),
                        Some("provider_institution"),
                        None,
                        Some(&json!(institution)),
                    )?;
                }
                Ok(())
            });
            let _ = reply.send(written.map(|(batch, ())| batch));
        }));
        receiver
    }
}

/// Saves the bookmark, the history status and the time of this successful update, and clears the connection's error and its need of repair (ADR-0023 decision 2), only while the connection stored under `connection` is still the provider's `provider_item`, its bookmark is still `from`, and it is not removed. A connection removed while its update was fetched is refused with [`StorageError::ConnectionRemoved`]. Once the history is complete it stays complete.
fn keep(
    tx: &Transaction<'_>,
    connection: ConnectionId,
    provider_item: &str,
    from: &str,
    changes: &Changes,
    now: Timestamp,
) -> Result<(), StorageError> {
    let changed = tx.execute(
        "UPDATE provider_connections
         SET cursor = ?1, history_complete = max(history_complete, ?2), last_ok_at = ?3, last_error = NULL, last_failed_at = NULL, repair_needed_at = NULL
         WHERE id = ?4 AND provider_item = ?5 AND cursor = ?6 AND removed_at IS NULL",
        params![
            changes.cursor,
            changes.history == History::Complete,
            now.as_millisecond(),
            connection.0,
            provider_item,
            from
        ],
    )?;
    if changed == 1 {
        return Ok(());
    }
    let removed = tx
        .query_row(
            "SELECT 1 FROM provider_connections WHERE id = ?1 AND removed_at IS NOT NULL",
            [connection.0],
            |_| Ok(()),
        )
        .optional()?;
    if removed.is_some() {
        Err(StorageError::ConnectionRemoved)
    } else {
        Err(StorageError::Internal(
            "the connection or its bookmark changed while its update was fetched".into(),
        ))
    }
}

/// Saves `failure` on `connection` in one immediate transaction, when `still` accepts its provider identifier and the time of its last repair as stored. The time a needed repair was first learned is kept until a finished repair or a successful update clears it.
fn save_failure(
    conn: &mut Connection,
    connection: ConnectionId,
    failure: SyncFailure,
    still: impl FnOnce(String, Option<i64>) -> bool,
) -> Result<(), StorageError> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let (provider_item, repaired_at) = tx.query_row(
        "SELECT provider_item, repaired_at FROM provider_connections WHERE id = ?1",
        [connection.0],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    if still(provider_item, repaired_at) {
        tx.execute(
            "UPDATE provider_connections SET last_error = ?1, last_failed_at = ?2,
                 repair_needed_at = CASE WHEN ?3 THEN coalesce(repair_needed_at, ?2) ELSE repair_needed_at END
             WHERE id = ?4",
            params![
                failure.reason,
                failure.now.as_millisecond(),
                failure.needs_repair,
                connection.0
            ],
        )?;
        tx.commit()?;
    }
    Ok(())
}

/// A transaction's bank facts, as stored and as journaled.
#[derive(Debug, PartialEq, Eq)]
struct Facts {
    account: i64,
    amount: i64,
    posted_date: String,
    authorized_date: Option<String>,
    description: String,
    state: &'static str,
}

impl Facts {
    /// Whether both are of one account, amount and posted date.
    fn same_purchase(&self, other: &Self) -> bool {
        self.account == other.account
            && self.amount == other.amount
            && self.posted_date == other.posted_date
    }

    fn reported(account: AccountId, transaction: &crate::plaid::Transaction) -> Self {
        Self {
            account: account.0,
            amount: transaction.amount.count(),
            posted_date: transaction.date.to_string(),
            authorized_date: transaction.authorized_date.map(|date| date.to_string()),
            description: transaction.description.as_received().to_owned(),
            state: if transaction.pending {
                "pending"
            } else {
                "posted"
            },
        }
    }

    /// The whole row, as the journal entry of a new transaction holds it.
    fn row(&self) -> serde_json::Value {
        json!({
            "account": self.account,
            "amount": self.amount,
            "posted_date": self.posted_date,
            "authorized_date": self.authorized_date,
            "description": self.description,
            "state": self.state,
        })
    }

    /// Each fact that differs from `new`, by its journal field, with its old and new value.
    fn differences(&self, new: &Self) -> Vec<(&'static str, serde_json::Value, serde_json::Value)> {
        let mut differences = Vec::new();
        let mut compare = |field, old: serde_json::Value, new: serde_json::Value| {
            if old != new {
                differences.push((field, old, new));
            }
        };
        compare("account", json!(self.account), json!(new.account));
        compare("amount", json!(self.amount), json!(new.amount));
        compare(
            "posted_date",
            json!(self.posted_date),
            json!(new.posted_date),
        );
        compare(
            "authorized_date",
            json!(self.authorized_date),
            json!(new.authorized_date),
        );
        compare(
            "description",
            json!(self.description),
            json!(new.description),
        );
        compare("state", json!(self.state), json!(new.state));
        differences
    }
}

/// A transaction this connection already supplied: its link, whether that link is the arriving feed's own, and its stored facts.
struct Held {
    link: LinkId,
    own: bool,
    transaction: TransactionId,
    removed_at: Option<i64>,
    facts: Facts,
}

/// Another copy of a purchase that a connection reports: its live link, the identifier it holds, and the transaction it joins.
struct OtherCopy {
    link: LinkId,
    identifier: String,
    transaction: TransactionId,
}

/// A provider link that an update ended, and the feed it named.
struct EndedLink {
    link: LinkId,
    transaction: TransactionId,
    connection: ConnectionId,
    account: String,
}

impl EndedLink {
    /// Reads a link's id, transaction, connection and feed account, in that order.
    fn stored(row: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            link: LinkId(row.get(0)?),
            transaction: TransactionId(row.get(1)?),
            connection: ConnectionId(row.get(2)?),
            account: row.get(3)?,
        })
    }

    fn feed(&self) -> Feed<'_> {
        Feed {
            connection: self.connection,
            account: &self.account,
        }
    }
}

/// How the first pass of an update treated a transaction the connection still links under an identifier the update sends.
#[derive(Clone, Copy)]
enum Refresh {
    /// Its facts were applied; true when its account, amount or posted date changed or a pending one posted, so it is matched again.
    Applied(bool),
    /// It changes a transaction that another source also reports, as [`Journal::corrects_shared`] says. The transaction is never rewritten: the links under the identifier leave it with the removals, and the purchase arrives as a new report (ADR-0006 decision 14). With the category the transaction held before the update, and what set it.
    Shared(TransactionId, Category),
}

/// A stored state name, checked.
fn state(name: &str) -> rusqlite::Result<&'static str> {
    match name {
        "pending" => Ok("pending"),
        "posted" => Ok("posted"),
        _ => Err(rusqlite::Error::InvalidColumnType(
            0,
            "state".to_owned(),
            rusqlite::types::Type::Text,
        )),
    }
}

/// A refusal keeps no empty text: an empty identifier or account is no identifier or account.
fn stored_text(text: Option<&str>) -> Option<&str> {
    text.filter(|text| !text.is_empty())
}

/// A refusal keeps its date only as `YYYY-MM-DD` with a four-digit year; a date outside years 0000 to 9999 is kept as no date, so the refusal is still kept.
fn stored_date(date: jiff::civil::Date) -> Option<String> {
    (0..=9999).contains(&date.year()).then(|| date.to_string())
}

/// A journal value for an absent value: `None` when JSON null.
fn value(value: serde_json::Value) -> Option<serde_json::Value> {
    (!value.is_null()).then_some(value)
}

impl Journal<'_> {
    /// Applies one update in three passes (ADR-0006 decision 6). First the bank facts of each added or modified transaction the connection still links, so a link a removal moves is decided on the facts as they are after the update, and a link that moves onto a transaction another live source reports never rewrites it. A change of the amount or posted date of a transaction another source also links never rewrites it (ADR-0006 decision 14): the connection's link leaves it with the removals. An identifier the live feed sends for the first time is a new report of that feed; when an ended feed of the connection links it live to a transaction of other facts, the ended feed's link leaves that transaction the same way. Then the removals, every link ended before any copy is nested again, so a purchase the update removes and sends again under a new identifier is matched once its old link has ended, as in two separate updates. Then the matches: each transaction sent that the connection does not link live is matched or stored, each one whose amount or posted date the first pass changed, or that it posted, is matched again as a newly reported one would be, and each corrected purchase whose link left a transaction another source links is matched or stored as a new report. A removal wins over an addition or a modification of the same identifier in the update: that transaction is not stored or changed, and its removal ends only a link held before the update. An identifier the update sends twice, in its added and its modified transactions or twice in one of them, is applied once, from its later copy, its added transactions taken before its modified ones (ADR-0006 decision 14). Then it links each posted transaction to the pending one it replaced (ADR-0023 decision 28), then applies the rules to each transaction first supplied by this update that still has no category (ADR-0004 decision 1), except a corrected purchase whose link left a transaction another source links: no rule runs for it, and the transaction it lands on keeps its own category if it has one; otherwise it takes the category the transaction the link left held before the update, whether or not that transaction stays counted (ADR-0006 decision 14). A posted transaction the connection never sent before that matches a transaction already held is linked to it, which keeps its category; any other is stored as a new transaction (ADR-0006 decisions 2 to 7 and 10).
    ///
    /// Last, each transaction a removal or a match again moved a link to that has no category takes the category of the copy the link left, when that copy is no longer counted, in the order the links moved (ADR-0006 decision 11). The copy's category is read only once the pending categories have carried over and the rules have run, so after the update the counted copy of a purchase holds the category its other copy ends the update with.
    fn apply(
        &mut self,
        connection: ConnectionId,
        changes: &Changes,
    ) -> Result<Applied, StorageError> {
        let mut applied = Applied::default();
        let mut replacing = Vec::new();
        let mut supplied = Vec::new();
        let mut moved = Vec::new();
        let removed: std::collections::HashSet<&str> = changes
            .removed
            .iter()
            .map(|removed| removed.transaction_id.as_str())
            .collect();
        let listed: Vec<&crate::plaid::Transaction> =
            changes.added.iter().chain(&changes.modified).collect();
        // The place of each identifier's later copy: one sent twice, in `added` and `modified` or twice in one of them, is applied once (ADR-0006 decision 14).
        let later: std::collections::HashMap<&str, usize> = listed
            .iter()
            .enumerate()
            .map(|(place, transaction)| (transaction.transaction_id.as_str(), place))
            .collect();
        let sent: Vec<&crate::plaid::Transaction> = listed
            .into_iter()
            .enumerate()
            .filter(|(place, transaction)| {
                let identifier = transaction.transaction_id.as_str();
                !removed.contains(identifier) && later.get(identifier) == Some(place)
            })
            .map(|(_, transaction)| transaction)
            .collect();
        // The bank's latest word on an identifier resolves its open refusal: a removal here, a readable copy in the matches (ADR-0023 decision 36).
        for identifier in &removed {
            self.resolve_refusal(connection, identifier, Resolution::Removed)?;
        }
        // The links that ended, each of whose transactions is nested again.
        let mut left = Vec::new();
        // Each identifier the connection still links, and how the first pass treated it.
        let mut refreshed = std::collections::HashMap::new();
        for transaction in &sent {
            let Some(account) = self.account_of(connection, &transaction.account_id)? else {
                continue;
            };
            let feed = Feed {
                connection,
                account: &transaction.account_id,
            };
            let identifier = transaction.transaction_id.as_str();
            let reported = Facts::reported(account, transaction);
            let Some(held) = self
                .held(feed, identifier)?
                .filter(|held| held.removed_at.is_none())
            else {
                continue;
            };
            // A pending transaction takes no part in matching, so one that posts is matched for the first time.
            let rematch =
                !held.facts.same_purchase(&reported) || held.facts.state != reported.state;
            let shared = self.corrects_shared(feed, identifier, &held, &reported)?;
            // Nothing changed, and this feed already reports the transaction under another identifier: a second purchase, matched with the new ones below.
            if shared && !rematch && !held.own {
                continue;
            }
            let refresh = if shared {
                Refresh::Shared(held.transaction, self.category_of(held.transaction)?)
            } else {
                if rematch {
                    self.end_others(feed, identifier, held.transaction, &mut left)?;
                }
                self.take(feed, identifier, held, &reported, &mut applied)?;
                Refresh::Applied(rematch)
            };
            refreshed.insert(identifier, refresh);
        }
        let shared = sent
            .iter()
            .map(|transaction| transaction.transaction_id.as_str())
            .filter(|identifier| matches!(refreshed.get(identifier), Some(Refresh::Shared(..))));
        // Every link ends before a copy is nested again, so no link moves off or onto a transaction it is about to leave.
        for identifier in changes
            .removed
            .iter()
            .map(|removed| removed.transaction_id.as_str())
            .chain(shared)
        {
            if self.end_links(connection, identifier, &mut left)? {
                applied.removed += 1;
            }
        }
        for link in left {
            self.nest(link.feed(), link.transaction, &mut moved)?;
        }
        let mut unknown = Vec::new();
        for transaction in sent {
            let Some(account) = self.account_of(connection, &transaction.account_id)? else {
                applied.unknown_account += 1;
                unknown.push(transaction);
                continue;
            };
            self.resolve_refusal(
                connection,
                &transaction.transaction_id,
                Resolution::Readable,
            )?;
            let feed = Feed {
                connection,
                account: &transaction.account_id,
            };
            let reported = Facts::reported(account, transaction);
            let refresh = refreshed.get(transaction.transaction_id.as_str()).copied();
            let id = if let Some(Refresh::Applied(rematch)) = refresh {
                self.match_again(
                    feed,
                    &transaction.transaction_id,
                    &reported,
                    rematch,
                    &mut moved,
                )?
            } else if let Some(Refresh::Shared(left, category)) = refresh {
                let id = if let Some(matched) = self.matching(connection, &reported)? {
                    applied.linked += 1;
                    self.link(feed, matched, &transaction.transaction_id)?;
                    matched
                } else {
                    applied.added += 1;
                    self.add(feed, &transaction.transaction_id, &reported)?
                };
                self.carry(left, category, id)?;
                id
            } else {
                let held = self.held(feed, &transaction.transaction_id)?;
                let matched = self.matching(connection, &reported)?;
                let own = match held {
                    Some(held)
                        if matched.is_none_or(|matched| matched == held.transaction)
                            && !self.corrects_shared(
                                feed,
                                &transaction.transaction_id,
                                &held,
                                &reported,
                            )? =>
                    {
                        Some(held)
                    }
                    _ => None,
                };
                if let Some(held) = own {
                    self.take(
                        feed,
                        &transaction.transaction_id,
                        held,
                        &reported,
                        &mut applied,
                    )?
                } else {
                    let id = if let Some(matched) = matched {
                        applied.linked += 1;
                        self.link(feed, matched, &transaction.transaction_id)?;
                        matched
                    } else {
                        applied.added += 1;
                        self.add(feed, &transaction.transaction_id, &reported)?
                    };
                    supplied.push(id);
                    id
                }
            };
            let pending_id = transaction
                .pending_transaction_id
                .as_deref()
                .filter(|id| !id.is_empty());
            if let (false, Some(pending_id)) = (transaction.pending, pending_id) {
                replacing.push((id, pending_id));
            }
        }
        // A refusal is kept unless the bank removed its identifier or sent a readable copy after it in this update; refusals are stored once every readable copy has resolved what it resolves. A refusal at place `at` came before the readable copy at `at`.
        let position = |list: List, place: usize| match list {
            List::Added => place,
            List::Modified => changes.added.len() + place,
        };
        let mut last_refused = std::collections::HashMap::new();
        for refusal in &changes.refused {
            let at = position(refusal.list, refusal.place);
            if let Some(identifier) = refusal.transaction_id.as_deref() {
                last_refused.insert(identifier, at);
            }
        }
        for refusal in &changes.refused {
            let at = position(refusal.list, refusal.place);
            if let Some(identifier) = refusal.transaction_id.as_deref()
                && (removed.contains(identifier)
                    || later.get(identifier).is_some_and(|place| *place >= at))
            {
                continue;
            }
            applied.refused += 1;
            self.refuse(
                connection,
                NewRefusal {
                    identifier: stored_text(refusal.transaction_id.as_deref()),
                    account: stored_text(refusal.account_id.as_deref()),
                    amount_text: refusal.amount_text.clone(),
                    posted_date: refusal.date.and_then(stored_date),
                    reason: refusal.reason.into(),
                },
            )?;
        }
        for transaction in unknown {
            let identifier = transaction.transaction_id.as_str();
            // A refused copy sent after this one is the bank's latest word.
            if last_refused
                .get(identifier)
                .zip(later.get(identifier))
                .is_some_and(|(refused, sent)| refused > sent)
            {
                continue;
            }
            applied.refused += 1;
            self.refuse(
                connection,
                NewRefusal {
                    identifier: stored_text(Some(&transaction.transaction_id)),
                    account: stored_text(Some(&transaction.account_id)),
                    amount_text: Some(refusals::amount_text(transaction.amount)),
                    posted_date: stored_date(transaction.date),
                    reason: refusals::Reason::UnknownAccount,
                },
            )?;
        }
        for (posted, pending_id) in replacing {
            if self.replace_pending(connection, posted, pending_id)? {
                applied.replaced_pending += 1;
            }
        }
        self.apply_rules(&supplied)?;
        for (copy, kept) in moved {
            self.carry_category(copy, kept)?;
        }
        Ok(applied)
    }

    /// The engine's account for the provider's account identifier, among this connection's accounts.
    fn account_of(
        &self,
        connection: ConnectionId,
        provider_account: &str,
    ) -> Result<Option<AccountId>, StorageError> {
        Ok(self
            .tx
            .query_row(
                "SELECT id FROM accounts WHERE provider_connection_id = ?1 AND provider_account = ?2",
                params![connection.0, provider_account],
                |row| row.get(0).map(AccountId),
            )
            .optional()?)
    }

    /// The transaction `feed`'s connection supplied under `identifier`, whichever of its feeds sent it: the provider's identifier names one purchase, also after the account has a new feed or the bank moved the purchase to another account (ADR-0006 decision 1). It is the one a live link joins, the feed's own before another's, or else the one the latest removed link joins.
    fn held(&self, feed: Feed<'_>, identifier: &str) -> Result<Option<Held>, StorageError> {
        Ok(self
            .tx
            .query_row(
                "SELECT transaction_links.id, transaction_id, removed_at, account_id, amount, posted_date, authorized_date,
                        description, state, provider_account = ?2
                 FROM transaction_links JOIN transactions ON transactions.id = transaction_links.transaction_id
                 WHERE provider_connection_id = ?1 AND source_identifier = ?3
                 ORDER BY removed_at IS NOT NULL, removed_at IS NULL AND provider_account = ?2 DESC, transaction_links.id DESC
                 LIMIT 1",
                params![feed.connection.0, feed.account, identifier],
                |row| {
                    Ok(Held {
                        link: LinkId(row.get(0)?),
                        own: row.get(9)?,
                        transaction: TransactionId(row.get(1)?),
                        removed_at: row.get(2)?,
                        facts: Facts {
                            account: row.get(3)?,
                            amount: row.get(4)?,
                            posted_date: row.get(5)?,
                            authorized_date: row.get(6)?,
                            description: row.get(7)?,
                            state: state(&row.get::<_, String>(8)?)?,
                        },
                    })
                },
            )
            .optional()?)
    }

    /// Applies `reported`, which `feed` sends under `identifier`, to the transaction `held` joins. When another feed of the connection linked it, `feed` links it first, under the same identifier.
    fn take(
        &mut self,
        feed: Feed<'_>,
        identifier: &str,
        held: Held,
        reported: &Facts,
        applied: &mut Applied,
    ) -> Result<TransactionId, StorageError> {
        let (joined, held) = if held.own {
            (false, held)
        } else {
            self.link(feed, held.transaction, identifier)?;
            let held = self
                .held(feed, identifier)?
                .ok_or_else(|| StorageError::Internal("a new link is not found".into()))?;
            (true, held)
        };
        let changed = self.update(&held, reported)?;
        if joined {
            applied.linked += 1;
        } else if changed {
            applied.updated += 1;
        }
        Ok(held.transaction)
    }

    /// Ends every live link that another feed of `feed`'s connection has under `identifier`: `feed` now reports the purchase on `held` with other facts, which take the place of what the other feeds reported. Adds each link that ends on another transaction to `left`.
    fn end_others(
        &mut self,
        feed: Feed<'_>,
        identifier: &str,
        held: TransactionId,
        left: &mut Vec<EndedLink>,
    ) -> Result<(), StorageError> {
        let others = {
            let mut statement = self.tx.prepare(
                "SELECT id, transaction_id, provider_connection_id, provider_account FROM transaction_links
                 WHERE provider_connection_id = ?1 AND source_identifier = ?2 AND provider_account <> ?3 AND removed_at IS NULL
                 ORDER BY id",
            )?;
            let rows = statement.query_map(
                params![feed.connection.0, identifier, feed.account],
                EndedLink::stored,
            )?;
            rows.collect::<Result<Vec<_>, _>>()?
        };
        for link in others {
            self.end(link.link)?;
            if link.transaction != held {
                left.push(link);
            }
        }
        Ok(())
    }

    /// The transaction already held that a reported transaction matches for this connection (ADR-0006 decisions 2, 6 and 10), or `None`. A pending transaction matches none.
    fn matching(
        &self,
        connection: ConnectionId,
        reported: &Facts,
    ) -> Result<Option<TransactionId>, StorageError> {
        if reported.state != "posted" {
            return Ok(None);
        }
        Ok(self
            .tx
            .query_row(
                MATCH,
                params![
                    reported.account,
                    reported.amount,
                    reported.posted_date,
                    connection.0
                ],
                |row| row.get(0).map(TransactionId),
            )
            .optional()?)
    }

    /// Stores a new transaction and its link to `feed`, each with its journal entry.
    fn add(
        &mut self,
        feed: Feed<'_>,
        identifier: &str,
        facts: &Facts,
    ) -> Result<TransactionId, StorageError> {
        self.tx.execute(
            "INSERT INTO transactions (account_id, amount, posted_date, authorized_date, description, state)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                facts.account,
                facts.amount,
                facts.posted_date,
                facts.authorized_date,
                facts.description,
                facts.state
            ],
        )?;
        let transaction = TransactionId(self.tx.last_insert_rowid());
        self.record(
            Record::Transaction(transaction),
            None,
            None,
            Some(&facts.row()),
        )?;
        self.link(feed, transaction, identifier)?;
        Ok(transaction)
    }

    /// Links `transaction` to `feed` under `identifier`, and journals the link.
    fn link(
        &mut self,
        feed: Feed<'_>,
        transaction: TransactionId,
        identifier: &str,
    ) -> Result<(), StorageError> {
        self.tx.execute(
            "INSERT INTO transaction_links (transaction_id, provider_connection_id, provider_account, source_identifier)
             VALUES (?1, ?2, ?3, ?4)",
            params![transaction.0, feed.connection.0, feed.account, identifier],
        )?;
        let link = LinkId(self.tx.last_insert_rowid());
        let row = json!({"transaction": transaction.0, "provider_connection": feed.connection.0, "provider_account": feed.account, "source_identifier": identifier});
        self.record(Record::TransactionLink(link), None, None, Some(&row))?;
        Ok(())
    }

    /// Applies the provider's facts to a transaction it already supplied, journaling each fact that changed, and makes a link the connection had removed live again. Returns whether anything changed.
    fn update(&mut self, held: &Held, reported: &Facts) -> Result<bool, StorageError> {
        let differences = held.facts.differences(reported);
        let changed = !differences.is_empty();
        if changed {
            self.tx.execute(
                "UPDATE transactions
                 SET account_id = ?1, amount = ?2, posted_date = ?3, authorized_date = ?4, description = ?5, state = ?6
                 WHERE id = ?7",
                params![
                    reported.account,
                    reported.amount,
                    reported.posted_date,
                    reported.authorized_date,
                    reported.description,
                    reported.state,
                    held.transaction.0
                ],
            )?;
            for (field, old, new) in differences {
                self.record(
                    Record::Transaction(held.transaction),
                    Some(field),
                    value(old).as_ref(),
                    value(new).as_ref(),
                )?;
            }
        }
        let revived = held.removed_at.is_some();
        if let Some(removed_at) = held.removed_at {
            self.tx.execute(
                "UPDATE transaction_links SET removed_at = NULL WHERE id = ?1",
                params![held.link.0],
            )?;
            self.record(
                Record::TransactionLink(held.link),
                Some("removed_at"),
                Some(&json!(removed_at)),
                None,
            )?;
        }
        Ok(changed || revived)
    }

    /// Whether `transaction` has a live link to `feed`.
    fn has_live_link(
        &self,
        feed: Feed<'_>,
        transaction: TransactionId,
    ) -> Result<bool, StorageError> {
        Ok(self.tx.query_row(
            "SELECT EXISTS (
                 SELECT 1 FROM transaction_links
                 WHERE transaction_id = ?1 AND provider_connection_id = ?2 AND provider_account = ?3
                     AND removed_at IS NULL
             )",
            params![transaction.0, feed.connection.0, feed.account],
            |row| row.get(0),
        )?)
    }

    /// The transaction `feed` reports under `identifier`, whose facts this update applied before its removals. When `rematch`, because the update changed its amount or posted date or posted a pending one (decision 10), it is matched again as a newly reported one would be (ADR-0006 decision 6): when another transaction of the new facts, which the feed does not report, has more live sources than the held one has besides this feed, the feed's link moves to it, unless the held one is counted and, with the link left on it, no purchase of the new facts is counted more often than the live source that reports the most of its copies, as [`Journal::counted_beyond_reported`] counts them, a source's rows marked as a duplicate of a copy included: then the move would count one of the purchases a source reports no more. The move is added to `moved` as (copy, transaction kept) for its category to carry.
    fn match_again(
        &mut self,
        feed: Feed<'_>,
        identifier: &str,
        reported: &Facts,
        rematch: bool,
        moved: &mut Vec<(TransactionId, TransactionId)>,
    ) -> Result<TransactionId, StorageError> {
        let held = self
            .held(feed, identifier)?
            .filter(|held| held.removed_at.is_none())
            .ok_or_else(|| StorageError::Internal("a refreshed link is no longer live".into()))?;
        if !rematch {
            return Ok(held.transaction);
        }
        let Some(matched) = self.matching(feed.connection, reported)? else {
            return Ok(held.transaction);
        };
        let (more, counted): (bool, bool) = self.tx.query_row(
            "SELECT (SELECT count(*) FROM live_transaction_links WHERE transaction_id = ?1)
                     > (SELECT count(*) FROM live_transaction_links WHERE transaction_id = ?2) - 1,
                 EXISTS (SELECT 1 FROM counted_transactions WHERE id = ?2)",
            params![matched.0, held.transaction.0],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        if !more
            || (counted
                && self
                    .counted_beyond_reported(&[held.transaction])?
                    .is_empty())
        {
            return Ok(held.transaction);
        }
        self.end(held.link)?;
        self.link(feed, matched, identifier)?;
        moved.push((held.transaction, matched));
        Ok(matched)
    }

    /// Whether `reported`, sent by `feed` under `identifier`, would change a transaction that another source also reports. A new account, amount or posted date, or a return to pending, never rewrites a transaction that a file import, excluded or not, or another connection links, whatever the state of that link, or that another feed of this connection still links under another identifier (ADR-0006 decision 14). And a transaction that a live feed of this connection reports under another identifier is that purchase, not this one. A link of this connection under `identifier`, or one that ended, is an earlier report of the same purchase, not another source.
    fn corrects_shared(
        &self,
        feed: Feed<'_>,
        identifier: &str,
        held: &Held,
        reported: &Facts,
    ) -> Result<bool, StorageError> {
        let corrected = !held.facts.same_purchase(reported)
            || (held.facts.state == "posted" && reported.state == "pending");
        Ok(self.tx.query_row(
            "SELECT EXISTS (
                 SELECT 1 FROM transaction_links AS links
                 WHERE links.transaction_id = ?1 AND (
                     (?5 AND (links.provider_connection_id IS NOT ?2
                         OR (links.provider_account <> ?3 AND links.source_identifier <> ?4 AND links.removed_at IS NULL)))
                     OR (links.provider_connection_id = ?2 AND links.source_identifier <> ?4 AND links.removed_at IS NULL
                         AND EXISTS (
                             SELECT 1 FROM accounts
                             WHERE accounts.provider_connection_id = ?2 AND accounts.provider_account = links.provider_account
                         ))
                 )
             )",
            params![
                held.transaction.0,
                feed.connection.0,
                feed.account,
                identifier,
                corrected
            ],
            |row| row.get(0),
        )?)
    }

    /// Ends every live link of this connection under `identifier`, which it removed or corrected (ADR-0006 decisions 11 and 14), and, when such a link's feed is the live feed of the transaction's account, every live link to that transaction from a removed connection or from an ended feed of this connection: the live feed alone decides whether a purchase it reported still exists (ADR-0013 decision 13). So a withdrawal for an ended feed ends that feed's link only. Adds each link ended to `left`, the live feed's before those that end with it. Returns whether a live link ended.
    fn end_links(
        &mut self,
        connection: ConnectionId,
        identifier: &str,
        left: &mut Vec<EndedLink>,
    ) -> Result<bool, StorageError> {
        let links = {
            let mut statement = self.tx.prepare(
                "WITH named AS (
                     SELECT links.id, links.transaction_id,
                         accounts.provider_connection_id IS links.provider_connection_id
                             AND accounts.provider_account IS links.provider_account AS live_feed
                     FROM transaction_links AS links
                     JOIN transactions ON transactions.id = links.transaction_id
                     JOIN accounts ON accounts.id = transactions.account_id
                     WHERE links.provider_connection_id = ?1 AND links.source_identifier = ?2 AND links.removed_at IS NULL
                 )
                 SELECT links.id, links.transaction_id, links.provider_connection_id, links.provider_account
                 FROM transaction_links AS links
                 JOIN provider_connections ON provider_connections.id = links.provider_connection_id
                 WHERE links.removed_at IS NULL AND (
                     links.id IN (SELECT id FROM named)
                     OR (links.transaction_id IN (SELECT transaction_id FROM named WHERE live_feed)
                         AND (provider_connections.removed_at IS NOT NULL OR provider_connections.id = ?1))
                 )
                 ORDER BY links.id IN (SELECT id FROM named WHERE live_feed) DESC, links.id",
            )?;
            let rows = statement.query_map(params![connection.0, identifier], EndedLink::stored)?;
            rows.collect::<Result<Vec<_>, _>>()?
        };
        let ended = !links.is_empty();
        for link in &links {
            self.end(link.link)?;
        }
        left.extend(links);
        Ok(ended)
    }

    /// Keeps the copies each source reports nested after `feed`'s link to `transaction` ended: when [`Self::fewer_reported_copy`] finds a copy, the feed's link to it moves to `transaction`, so the purchase is counted once (ADR-0006 decision 11). The move is added to `moved` as (copy, transaction kept) for its category to carry.
    fn nest(
        &mut self,
        feed: Feed<'_>,
        transaction: TransactionId,
        moved: &mut Vec<(TransactionId, TransactionId)>,
    ) -> Result<(), StorageError> {
        if let Some(copy) = self.fewer_reported_copy(feed, transaction)? {
            self.end(copy.link)?;
            self.link(feed, transaction, &copy.identifier)?;
            moved.push((copy.transaction, transaction));
        }
        Ok(())
    }

    /// Nests again the copies of each purchase that `import` reports, once the owner's undo of the exclusion `exclusion` made it live again (ADR-0006 decision 13). For each transaction the import links that a feed no longer links live, the feed's link to a copy of the same purchase moves to it when fewer of the live sources that still report the transaction report that copy too, as a removal moves it (decision 11), and the copy's category carries. A purchase the import reports that is still counted more often than the live source that reports the most of its copies, as [`Journal::counted_beyond_reported`] counts them, refuses the undo with [`StorageError::UndoWouldCountTwice`], naming its counted copies, and the caller's error rolls the whole batch back.
    pub(super) fn nest_again(
        &mut self,
        exclusion: BatchId,
        import: super::ImportId,
    ) -> Result<(), StorageError> {
        let ended: Vec<(TransactionId, ConnectionId, String)> = {
            let mut statement = self.tx.prepare(
                "SELECT DISTINCT imported.transaction_id, ended.provider_connection_id, ended.provider_account
                 FROM transaction_links AS imported
                 JOIN transaction_links AS ended ON ended.transaction_id = imported.transaction_id
                     AND ended.provider_connection_id IS NOT NULL AND ended.removed_at IS NOT NULL
                 WHERE imported.file_import_id = ?1
                 ORDER BY imported.transaction_id, ended.provider_connection_id, ended.provider_account",
            )?;
            let rows = statement.query_map(params![import.0], |row| {
                Ok((
                    TransactionId(row.get(0)?),
                    ConnectionId(row.get(1)?),
                    row.get(2)?,
                ))
            })?;
            rows.collect::<Result<_, _>>()?
        };
        let mut moved = Vec::new();
        for (transaction, connection, account) in ended {
            let feed = Feed {
                connection,
                account: &account,
            };
            if self.has_live_link(feed, transaction)? {
                continue;
            }
            self.nest(feed, transaction, &mut moved)?;
        }
        for (copy, kept) in moved {
            self.carry_category(copy, kept)?;
        }
        let reported: Vec<TransactionId> = {
            let mut statement = self.tx.prepare(
                "SELECT transaction_id FROM transaction_links WHERE file_import_id = ?1",
            )?;
            let rows =
                statement.query_map(params![import.0], |row| row.get(0).map(TransactionId))?;
            rows.collect::<Result<_, _>>()?
        };
        let twice = self.counted_beyond_reported(&reported)?;
        if twice.is_empty() {
            Ok(())
        } else {
            Err(StorageError::UndoWouldCountTwice {
                batch: exclusion,
                transactions: twice,
                cause: super::CountedTwice::Copies,
            })
        }
    }

    /// Marks `link` removed at this update's time, and journals it.
    fn end(&mut self, link: LinkId) -> Result<(), StorageError> {
        self.tx.execute(
            "UPDATE transaction_links SET removed_at = ?1 WHERE id = ?2",
            params![self.now, link.0],
        )?;
        self.record(
            Record::TransactionLink(link),
            Some("removed_at"),
            None,
            Some(&json!(self.now)),
        )
    }

    /// The live link of `feed` to the copy of the same purchase as `removed` that the fewest live sources report, when `removed` is posted and not marked as a duplicate, and fewer of the live sources that still report `removed` report that copy too. A copy is a posted transaction of the same account, amount and posted date, not marked as a duplicate.
    fn fewer_reported_copy(
        &self,
        feed: Feed<'_>,
        removed: TransactionId,
    ) -> Result<Option<OtherCopy>, StorageError> {
        Ok(self
            .tx
            .query_row(
                "SELECT copy_links.id, copy_links.source_identifier, copies.id
                 FROM transactions AS removed
                 JOIN transactions AS copies ON copies.account_id = removed.account_id
                     AND copies.amount = removed.amount AND copies.posted_date = removed.posted_date
                     AND copies.state = 'posted' AND copies.duplicate_of_id IS NULL AND copies.id <> removed.id
                 JOIN transaction_links AS copy_links ON copy_links.transaction_id = copies.id
                     AND copy_links.provider_connection_id = ?2 AND copy_links.provider_account = ?3
                     AND copy_links.removed_at IS NULL
                 WHERE removed.id = ?1 AND removed.state = 'posted' AND removed.duplicate_of_id IS NULL
                     AND EXISTS (
                         SELECT 1 FROM live_transaction_links AS still
                         WHERE still.transaction_id = removed.id AND NOT EXISTS (
                             SELECT 1 FROM live_transaction_links AS other
                             WHERE other.transaction_id = copies.id
                                 AND other.provider_connection_id IS still.provider_connection_id
                                 AND other.provider_account IS still.provider_account
                                 AND other.file_import_id IS still.file_import_id
                         )
                     )
                 ORDER BY (SELECT count(*) FROM live_transaction_links WHERE transaction_id = copies.id), copies.id DESC
                 LIMIT 1",
                params![removed.0, feed.connection.0, feed.account],
                |row| {
                    Ok(OtherCopy {
                        link: LinkId(row.get(0)?),
                        identifier: row.get(1)?,
                        transaction: TransactionId(row.get(2)?),
                    })
                },
            )
            .optional()?)
    }

    /// Gives `to`, when it has no category and `from` is no longer counted, the category `from` holds now, as [`Self::carry`] does. A copy another live source still reports stays a purchase of its own and keeps its category to itself (ADR-0006 decision 11).
    fn carry_category(
        &mut self,
        from: TransactionId,
        to: TransactionId,
    ) -> Result<(), StorageError> {
        let live: bool = self.tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM live_transaction_links WHERE transaction_id = ?1)",
            params![from.0],
            |row| row.get(0),
        )?;
        if live {
            return Ok(());
        }
        let category = self.category_of(from)?;
        self.carry(from, category, to)
    }

    /// Gives `to`, when it has no category, `category`, which `from` held, with the batch or the rule that set it, journaled as carried from `from` so that undoing that batch or rule also reaches `to` (ADR-0023 decision 28).
    fn carry(
        &mut self,
        from: TransactionId,
        category: Category,
        to: TransactionId,
    ) -> Result<(), StorageError> {
        let Some((category, set_by)) = category else {
            return Ok(());
        };
        let held: Option<i64> = self.tx.query_row(
            "SELECT category_id FROM transactions WHERE id = ?1",
            params![to.0],
            |row| row.get(0),
        )?;
        if held.is_none() {
            self.set_category(to, category, set_by, Some(from))?;
        }
        Ok(())
    }

    /// Links the posted transaction `posted` to the pending one this connection supplied under `pending_id`, whatever the state of that link, and carries the pending category to it when it has none, with the batch or the rule that set it (ADR-0023 decision 28). A pending transaction the engine does not hold, or one already replaced, links nothing. Returns whether a link was made.
    fn replace_pending(
        &mut self,
        connection: ConnectionId,
        posted: TransactionId,
        pending_id: &str,
    ) -> Result<bool, StorageError> {
        let pending = self
            .tx
            .query_row(
                "SELECT transactions.id, category_id, category_set_by_batch_id, category_set_by_rule_id
                 FROM transaction_links JOIN transactions ON transactions.id = transaction_links.transaction_id
                 WHERE provider_connection_id = ?1 AND source_identifier = ?2 AND state = 'pending'
                     AND transactions.id <> ?3
                     AND NOT EXISTS (SELECT 1 FROM transactions AS replacing WHERE replacing.replaced_pending_id = transactions.id)
                 ORDER BY removed_at IS NOT NULL, transaction_links.id DESC
                 LIMIT 1",
                params![connection.0, pending_id, posted.0],
                |row| {
                    Ok((
                        TransactionId(row.get(0)?),
                        row.get::<_, Option<i64>>(1)?,
                        Setter::stored(row.get(2)?, row.get(3)?),
                    ))
                },
            )
            .optional()?;
        let Some((pending, category, set_by)) = pending else {
            return Ok(false);
        };
        let (replaced, held_category): (Option<i64>, Option<i64>) = self.tx.query_row(
            "SELECT replaced_pending_id, category_id FROM transactions WHERE id = ?1",
            params![posted.0],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        if replaced.is_some() {
            return Ok(false);
        }
        self.tx.execute(
            "UPDATE transactions SET replaced_pending_id = ?1 WHERE id = ?2",
            params![pending.0, posted.0],
        )?;
        self.record(
            Record::Transaction(posted),
            Some("replaced_pending"),
            None,
            Some(&json!(pending.0)),
        )?;
        if let (None, Some(category), Some(set_by)) = (held_category, category, set_by) {
            self.set_category(posted, CategoryId(category), set_by, Some(pending))?;
        }
        Ok(true)
    }

    /// Marks the connection removed, ends its links to pending transactions, and closes its open accounts, each with its journal entry, and cancels a waiting repair sign-in of it. A connection already removed changes nothing.
    fn remove_connection(&mut self, connection: ConnectionId) -> Result<(), StorageError> {
        let removed_at: Option<i64> = self.tx.query_row(
            "SELECT removed_at FROM provider_connections WHERE id = ?1",
            params![connection.0],
            |row| row.get(0),
        )?;
        if removed_at.is_some() {
            return Ok(());
        }
        self.tx.execute(
            "UPDATE provider_connections SET removed_at = ?1 WHERE id = ?2",
            params![self.now, connection.0],
        )?;
        self.record(
            Record::ProviderConnection(connection),
            Some("removed_at"),
            None,
            Some(&json!(self.now)),
        )?;
        // A pending transaction is the provider's promise of a posting, which a removed connection can never keep, so its link ends (ADR-0013 decision 13).
        let pending = {
            let mut statement = self.tx.prepare(
                "SELECT transaction_links.id
                 FROM transaction_links JOIN transactions ON transactions.id = transaction_links.transaction_id
                 WHERE transaction_links.provider_connection_id = ?1 AND transaction_links.removed_at IS NULL
                     AND transactions.state = 'pending'
                 ORDER BY transaction_links.id",
            )?;
            let rows = statement.query_map(params![connection.0], |row| row.get(0).map(LinkId))?;
            rows.collect::<Result<Vec<_>, _>>()?
        };
        for link in pending {
            self.end(link)?;
        }
        // A waiting repair of the connection ends with it, as bookkeeping, so it blocks no later sign-in.
        self.tx.execute(
            "UPDATE sign_in_sessions SET state = 'cancelled', ended_at = ?1
             WHERE kind = 'repair' AND state = 'waiting' AND provider_connection_id = ?2",
            params![self.now, connection.0],
        )?;
        let accounts = {
            let mut statement = self.tx.prepare(
                "SELECT id FROM accounts WHERE provider_connection_id = ?1 AND closed = 0 ORDER BY id",
            )?;
            let rows =
                statement.query_map(params![connection.0], |row| row.get(0).map(AccountId))?;
            rows.collect::<Result<Vec<_>, _>>()?
        };
        for account in accounts {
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
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
