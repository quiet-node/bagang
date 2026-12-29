//! Provider connections, transactions, and their links as stored, and one provider update applied whole (ADR-0013 decisions 3, 10, 11 and 13, ADR-0023 decisions 2, 4, 5 and 28).

mod correct;
pub(crate) use correct::BankAccount;

use super::accounts::BANK_ACCOUNT;
use super::journal::{self, Actor, Journal, Mode, NewBatch, Operation, Record};
use super::refusals::{self, NewRefusal, Resolution};
use super::rules::Setter;
use super::undo::{Category, parse_category};
use super::{AccountId, BatchId, CategoryId, Database, Reader, Reply, StorageError};
use crate::plaid::{Environment, History, Update};
use crate::secret::Secret;
use jiff::Timestamp;
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use serde_json::json;
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// Each posted transaction of account `?1`, with amount `?2` on posted date `?3`, that is not marked as a duplicate, with its category and each live link to it, or one row without a link when no source links it live.
pub(super) const MATCH: &str = "SELECT links.id, links.provider_connection_id, links.provider_account, links.source_identifier,
         transactions.id, transactions.category_id
     FROM transactions LEFT JOIN transaction_links AS links
         ON links.transaction_id = transactions.id
             AND EXISTS (SELECT 1 FROM live_transaction_links AS live WHERE live.id = links.id)
     WHERE transactions.account_id = ?1 AND transactions.amount = ?2 AND transactions.posted_date = ?3
         AND transactions.state = 'posted' AND transactions.duplicate_of_id IS NULL
     ORDER BY transactions.id, links.id";

/// A provider connection's identifier.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
#[serde(transparent)]
pub(crate) struct ConnectionId(pub(crate) i64);

/// One provider account of one connection, the source a provider link names (ADR-0023 decision 5). An account row names its live feed; a feed whose identifier the provider replaced has ended.
#[derive(Clone, Copy, PartialEq, Eq)]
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

/// A connection's access token, read for an owner command, the provider's identifier of the connection, and whether it was removed. Its `Debug` prints the token as `[redacted]`.
#[derive(Debug)]
pub(crate) struct ConnectionToken {
    pub(crate) provider_item: String,
    pub(crate) access_token: Secret,
    pub(crate) removed: bool,
}

/// What applying one update changed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Applied {
    /// The batch of the update, or `None` when it changed nothing.
    pub(crate) batch: Option<BatchId>,
    /// Transactions stored for the first time, without those that the same update withdrew.
    pub(crate) added: usize,
    /// Posted transactions linked to a transaction already held that they match (ADR-0006 decisions 2 and 5), and earlier names that went back to one (decision 14).
    pub(crate) linked: usize,
    /// Transactions held from this connection whose bank facts changed, or that the connection reported again after removing them.
    pub(crate) updated: usize,
    /// Withdrawals that ended a report, and changed purchases that moved to another transaction. A name that ended along with another one in the same update is not counted again.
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
                "SELECT provider_item, access_token, removed_at IS NOT NULL FROM provider_connections WHERE id = ?1",
                [id.0],
                |row| {
                    Ok(ConnectionToken {
                        provider_item: row.get(0)?,
                        access_token: Secret::new(row.get(1)?),
                        removed: row.get(2)?,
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
    pub(crate) fn apply_update(
        &self,
        connection: ConnectionId,
        provider_item: String,
        from: String,
        update: Update,
        now: Timestamp,
    ) -> Reply<Result<Applied, StorageError>> {
        let batch = NewBatch {
            actor: Actor::Engine,
            operation: Operation::ProviderSync,
            now,
        };
        let (cursor, history) = (update.changes.cursor.clone(), update.changes.history);
        let (reply, receiver) = tokio::sync::oneshot::channel();
        self.writer.submit(Box::new(move |conn| {
            let written = journal::write_batch_keeping(
                conn,
                &batch,
                |journal| journal.apply(connection, update),
                |tx| keep(tx, connection, &provider_item, &from, &cursor, history, now),
            );
            let _ = reply.send(written.map(|(batch, applied)| Applied { batch, ..applied }));
        }));
        receiver
    }

    /// [`Self::apply_update`] for an update of one page.
    #[cfg(test)]
    pub(crate) fn apply_changes(
        &self,
        connection: ConnectionId,
        provider_item: String,
        from: String,
        changes: crate::plaid::Changes,
        now: Timestamp,
    ) -> Reply<Result<Applied, StorageError>> {
        self.apply_update(connection, provider_item, from, changes.into(), now)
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
        self.record_reported(
            "UPDATE provider_connections SET consent_expires_at = ?1 WHERE id = ?2 AND provider_item = ?3 AND removed_at IS NULL",
            connection,
            provider_item,
            ends.map(Timestamp::as_millisecond),
        )
    }

    /// Stores the name Plaid gives the bank of a connection now, for the question before a removal (ADR-0013 decision 6). It is bookkeeping, and is refused to the same connections, as in [`Self::record_consent_expiry`].
    pub(crate) fn record_bank_name(
        &self,
        connection: ConnectionId,
        provider_item: String,
        name: crate::bank_text::BankText,
    ) -> Reply<Result<(), StorageError>> {
        self.record_reported(
            "UPDATE provider_connections SET bank_name = ?1 WHERE id = ?2 AND provider_item = ?3 AND removed_at IS NULL",
            connection,
            provider_item,
            name.as_received().to_owned(),
        )
    }

    /// Stores when Plaid last reached the bank of a connection, as Plaid reports it (ADR-0013 decision 6). It is bookkeeping, and is refused to the same connections, as in [`Self::record_consent_expiry`].
    pub(crate) fn record_provider_reached(
        &self,
        connection: ConnectionId,
        provider_item: String,
        reached: Timestamp,
    ) -> Reply<Result<(), StorageError>> {
        self.record_reported(
            "UPDATE provider_connections SET provider_reached_at = ?1 WHERE id = ?2 AND provider_item = ?3 AND removed_at IS NULL",
            connection,
            provider_item,
            Some(reached.as_millisecond()),
        )
    }

    /// Runs `update`, which stores the reported value ?1 on the connection ?2 that holds the item ?3, in its own transaction.
    fn record_reported(
        &self,
        update: &'static str,
        connection: ConnectionId,
        provider_item: String,
        value: impl rusqlite::ToSql + Send + 'static,
    ) -> Reply<Result<(), StorageError>> {
        let (reply, receiver) = tokio::sync::oneshot::channel();
        self.writer.submit(Box::new(move |conn| {
            let recorded = (|| {
                let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
                tx.execute(update, params![value, connection.0, provider_item])?;
                tx.commit()?;
                Ok(())
            })();
            let _ = reply.send(recorded);
        }));
        receiver
    }

    /// Removes a connection at the owner's command, in one owner batch that cannot be undone: marks it removed at `now`, so polling it stops, ends its links to pending transactions, which it can never post, and closes its accounts. Its links to posted transactions stay live, so its transactions stay counted (ADR-0013 decision 13). A waiting repair sign-in of the connection is cancelled, as bookkeeping in the same transaction. Returns false, and writes no batch, when it was already removed. The connection must still be `provider_item`: a restore can put another one, or none, under its identifier while the provider is asked to remove it.
    pub(crate) fn remove_item(
        &self,
        connection: ConnectionId,
        provider_item: String,
        now: Timestamp,
    ) -> Reply<Result<bool, StorageError>> {
        // Only the identity counts here: the provider has ended the connection, so an account added meanwhile must not keep it live.
        self.remove_as_owner(connection, now, move |stored| stored == provider_item)
    }

    /// [`Database::remove_item`] for a test that names the connection by its identifier.
    #[cfg(test)]
    pub(crate) fn remove_connection(
        &self,
        connection: ConnectionId,
        now: Timestamp,
    ) -> Reply<Result<bool, StorageError>> {
        self.remove_as_owner(connection, now, |_| true)
    }

    fn remove_as_owner(
        &self,
        connection: ConnectionId,
        now: Timestamp,
        still: impl FnOnce(String) -> bool + Send + 'static,
    ) -> Reply<Result<bool, StorageError>> {
        let batch = NewBatch {
            actor: Actor::Owner,
            operation: Operation::RemoveConnection,
            now,
        };
        let (reply, receiver) = tokio::sync::oneshot::channel();
        self.writer.submit(Box::new(move |conn| {
            let written = journal::write_batch(conn, &batch, Mode::Save, |journal| {
                let stored = journal
                    .tx
                    .query_row(
                        "SELECT provider_item FROM provider_connections WHERE id = ?1",
                        [connection.0],
                        |row| row.get(0),
                    )
                    .optional()?;
                if !stored.is_some_and(still) {
                    return Err(StorageError::ConnectionReplaced);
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
    cursor: &str,
    history: History,
    now: Timestamp,
) -> Result<(), StorageError> {
    let changed = tx.execute(
        "UPDATE provider_connections
         SET cursor = ?1, history_complete = max(history_complete, ?2), last_ok_at = ?3, last_error = NULL, last_failed_at = NULL, repair_needed_at = NULL
         WHERE id = ?4 AND provider_item = ?5 AND cursor = ?6 AND removed_at IS NULL",
        params![
            cursor,
            history == History::Complete,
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

/// One purchase as its copies are matched and counted: an account, an amount and a posted date (ADR-0006 decision 2).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Purchase {
    account: i64,
    amount: i64,
    posted_date: String,
}

/// A transaction's bank facts, as stored and as journaled.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Facts {
    account: i64,
    amount: i64,
    posted_date: String,
    authorized_date: Option<String>,
    description: String,
    state: &'static str,
}

impl Facts {
    fn purchase(&self) -> Purchase {
        Purchase {
            account: self.account,
            amount: self.amount,
            posted_date: self.posted_date.clone(),
        }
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

/// A transaction this connection already supplied: its link, whether that link is the arriving feed's own, when that link ended and the withdrawn link that ended it, and its stored facts.
struct Held {
    link: LinkId,
    own: bool,
    transaction: TransactionId,
    removed_at: Option<i64>,
    ended_by: Option<LinkId>,
    facts: Facts,
}

/// A purchase the bank withdrew, as it was before, and whether a live feed reported it.
struct Withdrawn {
    held: Held,
    live_feed: bool,
}

/// The transaction a name was on before the link `later`, the first one of a later name, and its facts as they are now.
struct OwnPlace {
    later: LinkId,
    transaction: TransactionId,
    provider_account: String,
    facts: Facts,
}

/// What the bank said last of the purchases that one update can leave behind when it withdraws `withdrawn`: for each name its facts, or `None` when the bank withdrew it. It is read from the journal once for all of them, when the first one needs it, as it stood in the batch `until`.
struct Words<'a> {
    withdrawn: &'a [&'a str],
    until: i64,
    read: Option<BTreeMap<String, Option<Facts>>>,
}

impl<'a> Words<'a> {
    fn of(withdrawn: &'a [&'a str], until: i64) -> Self {
        Self {
            withdrawn,
            until,
            read: None,
        }
    }
}

/// Each journal entry that set the category of a transaction, with its batch, in the order written, and the batch that made each link, both before the open batch.
#[derive(Default)]
pub(super) struct Categorized {
    set: HashMap<i64, Vec<(i64, i64)>>,
    linked: HashMap<i64, i64>,
}

/// A provider link: the feed it names and the identifier it holds.
#[derive(Clone)]
struct ProviderLink {
    link: LinkId,
    connection: ConnectionId,
    account: String,
    identifier: String,
}

impl ProviderLink {
    /// Reads a link's id, connection, feed account and identifier, in that order.
    fn stored(row: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            link: LinkId(row.get(0)?),
            connection: ConnectionId(row.get(1)?),
            account: row.get(2)?,
            identifier: row.get(3)?,
        })
    }

    fn feed(&self) -> Feed<'_> {
        Feed {
            connection: self.connection,
            account: &self.account,
        }
    }
}

/// One stored copy of a purchase: its category, how many live file imports report it, and the live link of each feed that does.
struct StoredCopy {
    transaction: TransactionId,
    category: Option<i64>,
    files: usize,
    feeds: Vec<ProviderLink>,
}

impl StoredCopy {
    /// How many live sources report the copy. One that none reports is not counted.
    fn live(&self) -> usize {
        self.files + self.feeds.len()
    }

    fn reported_by(&self, feed: Feed<'_>) -> bool {
        self.feeds.iter().any(|link| link.feed() == feed)
    }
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
    /// Applies one update (ADR-0006 decision 6). First its removals, so a purchase the update removes and sends again under a new identifier is matched once its old report has ended, as in two separate updates. Then each transaction it sends, those the connection still links before the others: one it links, or linked before, is applied to the transaction that holds it, as [`Self::report`] does; any other is linked to the copy it matches, which keeps its category, or stored as a new transaction (ADR-0006 decisions 2 to 7 and 10). [`Update::join`] has settled which removal or copy of an identifier decides, so at most one of each identifier is applied, and a later copy for an unknown account is refused beside it. Then it stores each purchase the update sent and withdrew, as [`Self::keep_withdrawn`] does, links each posted transaction to the pending one it replaced (ADR-0023 decision 28), and applies the rules to each transaction this update supplied anew that still has no category (ADR-0004 decision 1): no rule runs for a purchase the connection still reported before the update.
    ///
    /// Last, each purchase the update changed, as it was before and as it is after, is settled, so as many copies are counted as the live source that reports the most of them reports, as [`Self::settle_copies`] does. The category of a copy no longer counted is read only then, once the pending categories have carried over and the rules have run, so after the update the counted copy of a purchase holds the category its other copy ends the update with.
    fn apply(&mut self, connection: ConnectionId, update: Update) -> Result<Applied, StorageError> {
        // Read once, so the pages are joined and the copies are refused by the same answer.
        let accounts = self.accounts_of(connection)?;
        let (changes, sent_and_withdrawn) = update.join(|account| accounts.contains_key(account));
        let mut applied = Applied::default();
        let mut replacing = Vec::new();
        let mut supplied = Vec::new();
        // Each purchase the update changed, as it was before and as it is after.
        let mut changed = BTreeSet::new();
        // The bank's latest word on an identifier resolves its open refusal: a removal here, a readable copy in the matches (ADR-0023 decision 36).
        for removed in &changes.removed {
            self.resolve_refusal(connection, &removed.transaction_id, Resolution::Removed)?;
        }
        let withdrawn = changes.removed.iter();
        let withdrawn = withdrawn.map(|removed| removed.transaction_id.as_str());
        let withdrawn = self.later_names_first(connection, withdrawn)?;
        let mut words = Words::of(&withdrawn, self.batch.0);
        for identifier in &withdrawn {
            if let Some(ended) = self.withdraw(connection, identifier)? {
                applied.removed += 1;
                changed.insert(ended.held.facts.purchase());
                self.restate_names(
                    connection,
                    identifier,
                    &ended,
                    &mut words,
                    &mut changed,
                    &mut applied,
                )?;
            } else {
                self.note_withdrawal(connection, identifier)?;
            }
        }
        let mut unknown = Vec::new();
        // A purchase the connection still reports goes first, so no new identifier takes its transaction and category (ADR-0006 decision 14).
        let mut held = Vec::new();
        let mut others = Vec::new();
        for transaction in changes.added.iter().chain(&changes.modified) {
            let known = self.held(connection, None, &transaction.transaction_id)?;
            if known.is_some_and(|known| known.removed_at.is_none()) {
                held.push(transaction);
            } else {
                others.push(transaction);
            }
        }
        for transaction in held.into_iter().chain(others) {
            let Some(&account) = accounts.get(&transaction.account_id) else {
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
            let (id, anew) = self.receive(
                feed,
                &transaction.transaction_id,
                &reported,
                &mut changed,
                &mut applied,
            )?;
            if anew {
                supplied.push(id);
            }
            let pending_id = transaction
                .pending_transaction_id
                .as_deref()
                .filter(|id| !id.is_empty());
            if let (false, Some(pending_id)) = (transaction.pending, pending_id) {
                replacing.push((id, pending_id));
            }
        }
        let sent_and_withdrawn = sent_and_withdrawn
            .iter()
            .filter_map(|transaction| Some((transaction, *accounts.get(&transaction.account_id)?)));
        for (transaction, account) in sent_and_withdrawn {
            let feed = Feed {
                connection,
                account: &transaction.account_id,
            };
            let identifier = transaction.transaction_id.as_str();
            let reported = Facts::reported(account, transaction);
            self.keep_withdrawn(feed, identifier, &reported, 0, &mut changed)?;
        }
        // Each refusal is later than every readable copy and every removal of its identifier in the update, so refusals are stored once those have resolved what they resolve.
        for refusal in &changes.refused {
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
            // A refused copy of the same identifier is later, so it is the bank's latest word.
            if changes
                .refused
                .iter()
                .any(|refusal| refusal.transaction_id.as_ref() == Some(&transaction.transaction_id))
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
        for purchase in &changed {
            self.settle_copies(purchase)?;
        }
        Ok(applied)
    }

    /// The engine's account for each provider's account identifier of this connection.
    fn accounts_of(
        &self,
        connection: ConnectionId,
    ) -> Result<HashMap<String, AccountId>, StorageError> {
        let mut statement = self.tx.prepare(
            "SELECT provider_account, id FROM accounts WHERE provider_connection_id = ?1",
        )?;
        let accounts = statement.query_map([connection.0], |row| {
            Ok((row.get(0)?, AccountId(row.get(1)?)))
        })?;
        Ok(accounts.collect::<Result<_, _>>()?)
    }

    /// Applies one report: `feed` sends the purchase `reported` under `identifier`. The purchases it touches join `changed`, for [`Self::settle_copies`] once the whole update is applied. Returns the transaction that holds the report, and whether the connection did not report it before.
    fn receive(
        &mut self,
        feed: Feed<'_>,
        identifier: &str,
        reported: &Facts,
        changed: &mut BTreeSet<Purchase>,
        applied: &mut Applied,
    ) -> Result<(TransactionId, bool), StorageError> {
        let held = self.held(feed.connection, Some(feed.account), identifier)?;
        self.place(feed, identifier, held, reported, changed, applied)
    }

    /// Applies one report as [`Self::receive`] does, to the purchase `held` that the connection already supplied under `identifier`, or as a newly reported one when it supplied none.
    fn place(
        &mut self,
        feed: Feed<'_>,
        identifier: &str,
        held: Option<Held>,
        reported: &Facts,
        changed: &mut BTreeSet<Purchase>,
        applied: &mut Applied,
    ) -> Result<(TransactionId, bool), StorageError> {
        changed.insert(reported.purchase());
        let Some(held) = held else {
            return Ok((self.put(feed, identifier, &[], reported, applied)?, true));
        };
        let left = held.transaction;
        let returned = held.removed_at.is_some();
        let same =
            held.facts.purchase() == reported.purchase() && held.facts.state == reported.state;
        changed.insert(held.facts.purchase());
        let restated = if returned {
            self.restated_with(feed.connection, identifier, &held)?
        } else {
            Vec::new()
        };
        for (link, _, purchase) in &restated {
            self.end(link.link)?;
            changed.insert(purchase.clone());
        }
        let newest = self.newest_link()?;
        let along = restated.iter().map(|(link, ..)| link.clone()).collect();
        let transaction = self.report(feed, identifier, held, along, reported, applied)?;
        for (link, left, _) in &restated {
            self.carry_along(link.link, *left, transaction, newest)?;
        }
        // A purchase that leaves an equal one is a second purchase, so the rules see it as new.
        let anew = returned || (same && transaction != left);
        Ok((transaction, anew))
    }

    /// The transaction the connection supplied under `identifier`, whichever of its feeds sent it: the provider's identifier names one purchase, also after the account has a new feed or the bank moved the purchase to another account (ADR-0006 decision 1). It is the one a live link joins, the link of `feed` before that of another live feed and that before an ended feed's, or else the one the latest removed link joins.
    fn held(
        &self,
        connection: ConnectionId,
        feed: Option<&str>,
        identifier: &str,
    ) -> Result<Option<Held>, StorageError> {
        Ok(self
            .tx
            .query_row(
                "SELECT links.id, transaction_id, removed_at, account_id, amount, posted_date, authorized_date,
                        description, state, links.provider_account IS ?2, ended_by_link_id
                 FROM transaction_links AS links JOIN transactions ON transactions.id = links.transaction_id
                 WHERE links.provider_connection_id = ?1 AND source_identifier = ?3
                 ORDER BY removed_at IS NOT NULL,
                     removed_at IS NULL AND links.provider_account IS ?2 DESC,
                     removed_at IS NULL AND CASE
                         WHEN ?4 IS NULL THEN EXISTS (
                             SELECT 1 FROM accounts
                             WHERE accounts.provider_connection_id = ?1 AND accounts.provider_account = links.provider_account
                         )
                         ELSE links.provider_account IN (SELECT value FROM json_each(?4))
                     END DESC,
                     links.id DESC
                 LIMIT 1",
                params![connection.0, feed, identifier, self.live_then],
                |row| {
                    Ok(Held {
                        link: LinkId(row.get(0)?),
                        own: row.get(9)?,
                        transaction: TransactionId(row.get(1)?),
                        removed_at: row.get(2)?,
                        ended_by: row.get::<_, Option<i64>>(10)?.map(LinkId),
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

    /// Ends the bank's report of the purchase the connection links live under `identifier`, which the update removed, and, when a live feed reported it, every older report that goes along with it (ADR-0006 decision 11, ADR-0013 decision 13). A withdrawal by an ended feed ends only that feed's report. Returns the purchase as it was, or `None` when no link was live.
    fn withdraw(
        &mut self,
        connection: ConnectionId,
        identifier: &str,
    ) -> Result<Option<Withdrawn>, StorageError> {
        let Some(held) = self
            .held(connection, None, identifier)?
            .filter(|held| held.removed_at.is_none())
        else {
            return Ok(None);
        };
        let live_feed: bool = self.tx.query_row(
            "SELECT CASE
                 WHEN ?2 IS NULL THEN EXISTS (
                     SELECT 1 FROM accounts
                     WHERE accounts.provider_connection_id = links.provider_connection_id AND accounts.provider_account = links.provider_account
                 )
                 ELSE links.provider_account IN (SELECT value FROM json_each(?2))
             END
             FROM transaction_links AS links WHERE links.id = ?1",
            params![held.link.0, self.live_then],
            |row| row.get(0),
        )?;
        let decided = live_feed.then_some(held.transaction);
        self.end_reports(connection, identifier, held.link, decided)?;
        Ok(Some(Withdrawn { held, live_feed }))
    }

    /// Gives each earlier name of `identifier` that the withdrawal by an ended feed left on the transaction of `withdrawn` what the bank said of that name last: it went along with `identifier`, also to facts that the bank never reported for it (ADR-0006 decision 14). It is matched like a new report, or ends when the bank withdrew it too. An earlier name of a name that stays there goes along with that one.
    fn restate_names(
        &mut self,
        connection: ConnectionId,
        identifier: &str,
        withdrawn: &Withdrawn,
        words: &mut Words<'_>,
        changed: &mut BTreeSet<Purchase>,
        applied: &mut Applied,
    ) -> Result<(), StorageError> {
        if withdrawn.live_feed {
            return Ok(());
        }
        let held = &withdrawn.held;
        let mut along = BTreeSet::new();
        for (link, name) in self.names_on(connection, held.transaction)? {
            if along.contains(&link) {
                continue;
            }
            let reports = self.reports_of(connection, &name, Some(held.transaction))?;
            along.extend(reports.iter().map(|report| report.link));
            if !self.earlier_name(connection, &name, identifier)?
                || !self.was_elsewhere(connection, &name, held.transaction)?
            {
                continue;
            }
            if words.read.is_none() {
                words.read = Some(self.last_words(connection, words)?);
            }
            let Some(word) = words.read.as_ref().and_then(|read| read.get(&name)) else {
                continue;
            };
            if word.as_ref().is_some_and(|word| {
                word.purchase() == held.facts.purchase() && word.state == held.facts.state
            }) {
                continue;
            }
            for report in &reports {
                self.end_with(report.link, held.link)?;
            }
            if let (Some(word), Some((first, older))) = (word, reports.split_first()) {
                let newest = self.newest_link()?;
                let transaction = self.put(first.feed(), &name, older, word, applied)?;
                changed.insert(word.purchase());
                self.carry_along(first.link, held.transaction, transaction, newest)?;
            }
        }
        Ok(())
    }

    /// Whether `connection` ever linked `name` to another transaction than `transaction`, or a withdrawal ever ended it, so that it can be on other facts than the bank's last word. Any other name needs no look into the journal.
    fn was_elsewhere(
        &self,
        connection: ConnectionId,
        name: &str,
        transaction: TransactionId,
    ) -> Result<bool, StorageError> {
        Ok(self.tx.query_row(
            "SELECT EXISTS (
                 SELECT 1 FROM transaction_links
                 WHERE provider_connection_id = ?1 AND source_identifier = ?2
                     AND (transaction_id <> ?3 OR ended_by_link_id IS NOT NULL)
             )",
            params![connection.0, name, transaction.0],
            |row| row.get(0),
        )?)
    }

    /// Reads what the bank said last of each name on the transactions of `words.withdrawn`. The bank says nothing more of a name once a later one is there, except that it is gone. So its last word is what the transaction it was on held just before the first link of a later name that ever shared a transaction with it, in the account that its feed belongs to now. The journal tells what changed on that transaction since, and is read once for all names, because no index finds the entries of one transaction.
    fn last_words(
        &self,
        connection: ConnectionId,
        words: &Words<'_>,
    ) -> Result<BTreeMap<String, Option<Facts>>, StorageError> {
        let mut own = BTreeMap::new();
        for identifier in words.withdrawn {
            let Some(held) = self.held(connection, None, identifier)? else {
                continue;
            };
            for (_, name) in self.names_on(connection, held.transaction)? {
                if !own.contains_key(&name)
                    && let Some(place) = self.own_place(connection, &name)?
                {
                    own.insert(name, place);
                }
            }
        }
        let list = |values: Vec<i64>| json!(values).to_string();
        let mut statement = self.tx.prepare(
            "SELECT id, field, old_value, account_id, transaction_id, transaction_link_id,
                 (SELECT source_identifier FROM transaction_links WHERE id = transaction_link_id),
                 field = 'withdrawn' OR (SELECT source_identifier FROM transaction_links WHERE id = new_value)
                     = (SELECT source_identifier FROM transaction_links WHERE id = transaction_link_id),
                 json_extract(new_value, '$.provider_account')
             FROM journal_entries
             WHERE (field IS NULL AND transaction_link_id IN (SELECT value FROM json_each(?1)))
                 OR (field IN ('account', 'amount', 'posted_date', 'authorized_date', 'description', 'state')
                     AND transaction_id IN (SELECT value FROM json_each(?2)))
                 OR (field IN ('ended_by', 'withdrawn') AND batch_id <= ?3 AND transaction_link_id IN (
                     SELECT id FROM transaction_links
                     WHERE provider_connection_id = ?4 AND source_identifier IN (SELECT value FROM json_each(?5))
                 ))
                 OR (field = ?6 AND json_extract(new_value, '$.provider_connection') = ?4)
             ORDER BY id",
        )?;
        let mut rows = statement.query(params![
            list(own.values().map(|place| place.later.0).collect()),
            list(own.values().map(|place| place.transaction.0).collect()),
            words.until,
            connection.0,
            json!(own.keys().collect::<Vec<_>>()).to_string(),
            BANK_ACCOUNT,
        ])?;
        let mut linked: HashMap<i64, i64> = HashMap::new();
        let mut changes: HashMap<i64, Vec<(i64, String, serde_json::Value)>> = HashMap::new();
        let mut withdrawn: HashMap<String, i64> = HashMap::new();
        let mut accounts: HashMap<String, i64> = HashMap::new();
        while let Some(row) = rows.next()? {
            let entry: i64 = row.get(0)?;
            match row.get::<_, Option<String>>(1)?.as_deref() {
                None => {
                    linked.insert(row.get(5)?, entry);
                }
                Some(BANK_ACCOUNT) => {
                    accounts.insert(row.get(8)?, row.get(3)?);
                }
                Some("ended_by" | "withdrawn") => {
                    if row.get::<_, Option<bool>>(7)? == Some(true) {
                        withdrawn.insert(row.get(6)?, entry);
                    }
                }
                Some(field) => {
                    let old: Option<String> = row.get(2)?;
                    let old = serde_json::from_str(old.as_deref().unwrap_or("null"))
                        .map_err(|error| StorageError::Internal(Box::new(error)))?;
                    let changed = changes.entry(row.get(4)?).or_default();
                    changed.push((entry, field.to_owned(), old));
                }
            }
        }
        let mut read = BTreeMap::new();
        for (name, place) in own {
            let since = linked.get(&place.later.0).copied().unwrap_or_default();
            if withdrawn.get(&name).is_some_and(|entry| *entry > since) {
                read.insert(name, None);
                continue;
            }
            let mut row = place.facts.row();
            let changes = changes.get(&place.transaction.0).into_iter().flatten();
            for (_, field, old) in changes.rev().take_while(|(entry, ..)| *entry > since) {
                row[field] = old.clone();
            }
            let account = accounts.get(&place.provider_account).copied();
            let account = account
                .or(row["account"].as_i64())
                .unwrap_or(place.facts.account);
            let facts = correct::facts(&row)?;
            read.insert(name, Some(Facts { account, ..facts }));
        }
        Ok(read)
    }

    /// Where `connection` had `name` before a later name of it came to a transaction it was on, or `None` when none did. `CROSS JOIN` makes SQLite start from the reports of `name`, not from every report of the connection.
    fn own_place(
        &self,
        connection: ConnectionId,
        name: &str,
    ) -> Result<Option<OwnPlace>, StorageError> {
        let mut statement = self.tx.prepare(
            "SELECT other.source_identifier, (
                 SELECT min(first.id) FROM transaction_links AS first
                 WHERE first.provider_connection_id = ?1 AND first.source_identifier = other.source_identifier
             ) AS first
             FROM transaction_links AS named CROSS JOIN transaction_links AS other
                 ON other.transaction_id = named.transaction_id AND other.provider_connection_id = ?1
             WHERE named.provider_connection_id = ?1 AND named.source_identifier = ?2 AND other.source_identifier <> ?2
             GROUP BY other.source_identifier ORDER BY first",
        )?;
        let mut others = statement.query(params![connection.0, name])?;
        while let Some(other) = others.next()? {
            if !self.earlier_name(connection, name, &other.get::<_, String>(0)?)? {
                continue;
            }
            let later = LinkId(other.get(1)?);
            return Ok(self
                .tx
                .query_row(
                    "SELECT transaction_id, provider_account, account_id, amount, posted_date, authorized_date, description, state
                     FROM transaction_links JOIN transactions ON transactions.id = transaction_id
                     WHERE provider_connection_id = ?1 AND source_identifier = ?2 AND transaction_links.id < ?3
                     ORDER BY transaction_links.id DESC LIMIT 1",
                    params![connection.0, name, later.0],
                    |row| {
                        Ok(OwnPlace {
                            later,
                            transaction: TransactionId(row.get(0)?),
                            provider_account: row.get(1)?,
                            facts: Facts {
                                account: row.get(2)?,
                                amount: row.get(3)?,
                                posted_date: row.get(4)?,
                                authorized_date: row.get(5)?,
                                description: row.get(6)?,
                                state: state(&row.get::<_, String>(7)?)?,
                            },
                        })
                    },
                )
                .optional()?);
        }
        Ok(None)
    }

    /// The live links of `connection` to `transaction`, each with its identifier, the latest name first.
    fn names_on(
        &self,
        connection: ConnectionId,
        transaction: TransactionId,
    ) -> Result<Vec<(LinkId, String)>, StorageError> {
        let mut statement = self.tx.prepare(
            "SELECT links.id, links.source_identifier FROM transaction_links AS links
             WHERE links.transaction_id = ?1 AND links.provider_connection_id = ?2 AND links.removed_at IS NULL
             ORDER BY (
                 SELECT min(first.id) FROM transaction_links AS first
                 WHERE first.provider_connection_id = ?2 AND first.source_identifier = links.source_identifier
             ) DESC, links.id",
        )?;
        let rows = statement.query_map(params![transaction.0, connection.0], |row| {
            Ok((LinkId(row.get(0)?), row.get(1)?))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The live links of the names that the withdrawal of `held`, the report under `identifier`, gave back what the bank had said of them, each with its transaction. Each comes once, however often it ended with `held`. They go along with `identifier` again when the bank sends it again (ADR-0006 decision 14), except a name that the bank sent since and that is another purchase then.
    fn restated_with(
        &self,
        connection: ConnectionId,
        identifier: &str,
        held: &Held,
    ) -> Result<Vec<(ProviderLink, TransactionId, Purchase)>, StorageError> {
        let mut statement = self.tx.prepare(
            "SELECT links.id, links.provider_connection_id, links.provider_account, links.source_identifier,
                 transactions.id, account_id, amount, posted_date
             FROM transaction_links AS links JOIN transactions ON transactions.id = links.transaction_id
             WHERE links.removed_at IS NULL AND links.id IN (
                 SELECT same.id
                 FROM transaction_links AS ended JOIN transaction_links AS same
                     ON same.provider_connection_id = ended.provider_connection_id
                     AND same.source_identifier = ended.source_identifier AND same.provider_account = ended.provider_account
                 WHERE ended.ended_by_link_id = ?1
             )
             ORDER BY links.id",
        )?;
        let rows = statement.query_map([held.link.0], |row| {
            let purchase = Purchase {
                account: row.get(5)?,
                amount: row.get(6)?,
                posted_date: row.get(7)?,
            };
            Ok((
                ProviderLink::stored(row)?,
                TransactionId(row.get(4)?),
                purchase,
            ))
        })?;
        let mut along = Vec::new();
        for row in rows {
            let (link, transaction, purchase) = row?;
            if link.connection != connection
                || self.earlier_name(connection, &link.identifier, identifier)?
            {
                along.push((link, transaction, purchase));
            }
        }
        Ok(along)
    }

    /// Journals that the bank withdrew `identifier` itself, when the withdrawal of another name had ended its report: nothing changes, and a correction repeats only what the bank said (ADR-0006 decision 14).
    fn note_withdrawal(
        &mut self,
        connection: ConnectionId,
        identifier: &str,
    ) -> Result<(), StorageError> {
        let Some(held) = self.held(connection, None, identifier)? else {
            return Ok(());
        };
        let along: bool = self.tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM transaction_links WHERE id = ?1 AND source_identifier <> ?2)",
            params![held.ended_by.map(|link| link.0), identifier],
            |row| row.get(0),
        )?;
        if along {
            let link = Record::TransactionLink(held.link);
            self.record(link, Some("withdrawn"), None, Some(&json!(true)))?;
        }
        Ok(())
    }

    /// The identifiers that one update withdrew, a later name of a purchase before its earlier ones, by the first link of each: the withdrawal of a later name ends the earlier ones too, so what ends together does not depend on the order in the bank's list (ADR-0006 decision 14).
    fn later_names_first<'a>(
        &self,
        connection: ConnectionId,
        withdrawn: impl Iterator<Item = &'a str>,
    ) -> Result<Vec<&'a str>, StorageError> {
        let mut statement = self.tx.prepare(
            "SELECT min(id) FROM transaction_links WHERE provider_connection_id = ?1 AND source_identifier = ?2",
        )?;
        let mut names = Vec::new();
        for identifier in withdrawn {
            let first: Option<i64> =
                statement.query_row(params![connection.0, identifier], |row| row.get(0))?;
            names.push((first, identifier));
        }
        names.sort_by_key(|(first, _)| std::cmp::Reverse(*first));
        Ok(names
            .into_iter()
            .map(|(_, identifier)| identifier)
            .collect())
    }

    /// Ends the reports that [`Self::reports_of`] names, and stores on each that the withdrawal of `withdrawn` ended it, so that they come back together (ADR-0006 decision 14).
    fn end_reports(
        &mut self,
        connection: ConnectionId,
        identifier: &str,
        withdrawn: LinkId,
        decided: Option<TransactionId>,
    ) -> Result<(), StorageError> {
        for report in self.reports_of(connection, identifier, decided)? {
            self.end_with(report.link, withdrawn)?;
        }
        Ok(())
    }

    /// Ends `link`, and stores on it that the withdrawal of `withdrawn` ended it.
    fn end_with(&mut self, link: LinkId, withdrawn: LinkId) -> Result<(), StorageError> {
        self.end(link)?;
        self.tx.execute(
            "UPDATE transaction_links SET ended_by_link_id = ?1 WHERE id = ?2",
            params![withdrawn.0, link.0],
        )?;
        self.record(
            Record::TransactionLink(link),
            Some("ended_by"),
            None,
            Some(&json!(withdrawn.0)),
        )
    }

    /// Applies `reported`, which `feed` sends under `identifier`, to a purchase the connection already supplied, as `held` found it, and returns the transaction that holds the purchase after it.
    ///
    /// The transaction itself takes the new facts when no other source ever linked it, or when they name the same purchase and `feed` does not report it under another identifier. A purchase the bank removed and sends again first goes to another counted copy it matches (ADR-0006 decision 6). Otherwise it is never rewritten: this purchase leaves it, together with its older reports, and arrives as a newly reported one would (ADR-0006 decision 14), with the category of the transaction it left unless an equal purchase stays counted there. A purchase the bank removed and sends again brings back the older reports that ended with it, and those of `along`.
    fn report(
        &mut self,
        feed: Feed<'_>,
        identifier: &str,
        held: Held,
        along: Vec<ProviderLink>,
        reported: &Facts,
        applied: &mut Applied,
    ) -> Result<TransactionId, StorageError> {
        let left = held.transaction;
        let same =
            held.facts.purchase() == reported.purchase() && held.facts.state == reported.state;
        let alone = !self.linked_otherwise(feed.connection, identifier, left)?;
        let (mut older, stays) = if held.removed_at.is_some() {
            let mut older = self.ended_with(feed, identifier, &held)?;
            older.extend(along);
            let mut taken = self.has_live_link(feed, left)?;
            for link in &older {
                taken |= self.has_live_link(link.feed(), left)?;
            }
            let reported_elsewhere = match self.matching(feed, &older, reported)? {
                Some(copy) => copy != left && self.counted(copy)?,
                None => false,
            };
            (older, !reported_elsewhere && (alone || (same && !taken)))
        } else {
            let older = self.reports_of(feed.connection, identifier, Some(left))?;
            let free = held.own || !self.has_live_link(feed, left)?;
            (older, if same { free } else { alone })
        };
        if stays {
            let returned = held.removed_at.is_some();
            self.take(feed, identifier, held, reported, applied)?;
            if returned {
                self.link_again(&older, left)?;
            }
            return Ok(left);
        }
        if held.removed_at.is_none() {
            for link in &older {
                self.end(link.link)?;
            }
            older.retain(|link| link.feed() != feed);
            applied.removed += 1;
        }
        let transaction = self.put(feed, identifier, &older, reported, applied)?;
        if !same || !self.counted(left)? {
            let category = self.category_of(left)?;
            self.carry(left, category, transaction)?;
        }
        Ok(transaction)
    }

    /// Applies `reported`, which `feed` sends under `identifier`, to the transaction `held` joins. When another feed of the connection linked it, `feed` links it first, under the same identifier.
    fn take(
        &mut self,
        feed: Feed<'_>,
        identifier: &str,
        held: Held,
        reported: &Facts,
        applied: &mut Applied,
    ) -> Result<(), StorageError> {
        if held.own {
            applied.updated += usize::from(self.update(&held, reported)?);
        } else {
            self.link(feed, held.transaction, identifier)?;
            let held = Held {
                removed_at: None,
                ..held
            };
            self.update(&held, reported)?;
            applied.linked += 1;
        }
        Ok(())
    }

    /// Stores the purchase `reported`, which `feed` sent and withdrew under `identifier` in one update, as withdrawn, so that the engine knows that the feed sent it beside its others (ADR-0006 decision 6). It is on no transaction that anything reports, so its end takes no other purchase away: on one that held it before, where that one is free and can take it, or on a new one. The reports of it by other feeds come along and end with it. When `feed` linked it before, everything is known already and nothing changes. A correction that says the syncs again counts only the links it made itself, those after the link `start`.
    fn keep_withdrawn(
        &mut self,
        feed: Feed<'_>,
        identifier: &str,
        reported: &Facts,
        start: i64,
        changed: &mut BTreeSet<Purchase>,
    ) -> Result<(), StorageError> {
        if self.linked_after(start, feed, identifier)? {
            return Ok(());
        }
        let held = self
            .held(feed.connection, Some(feed.account), identifier)?
            .filter(|held| held.removed_at.is_none() || held.link.0 > start);
        let earlier = self.earlier(feed, identifier, reported)?;
        let older = match &held {
            None => Vec::new(),
            Some(held) if held.removed_at.is_some() => self.ended_with(feed, identifier, held)?,
            // Its report came back in this update, along with another name of its purchase.
            Some(held) => {
                let older = self.reports_of(feed.connection, identifier, None)?;
                for link in &older {
                    self.end(link.link)?;
                }
                changed.insert(held.facts.purchase());
                older
            }
        };
        let left = held.as_ref().map(|held| held.transaction);
        let mut free = None;
        for known in earlier.into_iter().chain(held) {
            let takes = known.facts.purchase() == reported.purchase()
                || !self.linked_otherwise(feed.connection, identifier, known.transaction)?;
            if free.is_none() && takes && !self.is_reported(known.transaction)? {
                free = Some(known);
            }
        }
        let transaction = if let Some(free) = free {
            let transaction = free.transaction;
            self.link(feed, transaction, identifier)?;
            let free = Held {
                removed_at: None,
                ..free
            };
            self.update(&free, reported)?;
            transaction
        } else {
            self.add(feed, identifier, reported)?
        };
        if let Some(left) = left
            && !self.counted(left)?
        {
            let category = self.category_of(left)?;
            self.carry(left, category, transaction)?;
        }
        self.link_again(&older, transaction)?;
        self.withdraw(feed.connection, identifier)?;
        Ok(())
    }

    /// Links a report of `feed` that no transaction holds, and the `older` reports of the same purchase, to the copy they match, or stores it as a new transaction (ADR-0006 decisions 2 to 7 and 10).
    fn put(
        &mut self,
        feed: Feed<'_>,
        identifier: &str,
        older: &[ProviderLink],
        reported: &Facts,
        applied: &mut Applied,
    ) -> Result<TransactionId, StorageError> {
        let transaction = if let Some(matched) = self.matching(feed, older, reported)? {
            applied.linked += 1;
            self.link(feed, matched, identifier)?;
            matched
        } else {
            applied.added += 1;
            self.add(feed, identifier, reported)?
        };
        self.link_again(older, transaction)?;
        Ok(transaction)
    }

    /// Links `transaction` to the feed of each of `ended`, under the identifier it held.
    fn link_again(
        &mut self,
        ended: &[ProviderLink],
        transaction: TransactionId,
    ) -> Result<(), StorageError> {
        for link in ended {
            self.link(link.feed(), transaction, &link.identifier)?;
        }
        Ok(())
    }

    /// The live links that report the purchase the connection links under `identifier`: each of the connection's links under that identifier, the first ones returned, and, when a live feed decides on it, those under each name that a removed connection or an earlier feed gave it on `decided`, the transaction that holds it (ADR-0006 decision 14). A name goes along with its links to every transaction. Of two names of one connection that name two purchases, the one with the oldest live link goes along.
    fn reports_of(
        &self,
        connection: ConnectionId,
        identifier: &str,
        decided: Option<TransactionId>,
    ) -> Result<Vec<ProviderLink>, StorageError> {
        let mut statement = self.tx.prepare(
            "SELECT links.id, links.provider_connection_id, links.provider_account, links.source_identifier
             FROM transaction_links AS links
             WHERE links.removed_at IS NULL AND (
                 (links.provider_connection_id = ?1 AND links.source_identifier = ?2)
                 OR links.id IN (
                     SELECT same.id
                     FROM transaction_links AS named JOIN transaction_links AS same
                         ON same.provider_connection_id = named.provider_connection_id AND same.source_identifier = named.source_identifier
                     WHERE named.transaction_id = ?3 AND named.removed_at IS NULL AND (
                         named.provider_connection_id = ?1
                         OR EXISTS (
                             SELECT 1 FROM provider_connections
                             WHERE provider_connections.id = named.provider_connection_id AND provider_connections.removed_at IS NOT NULL
                         )
                     )
                 )
             )
             ORDER BY links.provider_connection_id = ?1 AND links.source_identifier = ?2 DESC, links.id",
        )?;
        let rows = statement.query_map(
            params![
                connection.0,
                identifier,
                decided.map(|transaction| transaction.0)
            ],
            ProviderLink::stored,
        )?;
        let mut reports: Vec<ProviderLink> = Vec::new();
        for link in self.of_one_purchase(connection, identifier, rows)? {
            let mut apart = false;
            for kept in &reports {
                apart |= self.two_purchases(kept, &link)?;
            }
            if !apart {
                reports.push(link);
            }
        }
        Ok(reports)
    }

    /// Whether `one` and `other` report two purchases for certain: one connection links them under two identifiers, and neither is an earlier name of the other.
    fn two_purchases(
        &self,
        one: &ProviderLink,
        other: &ProviderLink,
    ) -> Result<bool, StorageError> {
        let (name, second) = (&one.identifier, &other.identifier);
        Ok(one.connection == other.connection
            && name != second
            && !self.earlier_name(one.connection, name, second)?
            && !self.earlier_name(one.connection, second, name)?)
    }

    /// Those of `links` that report the purchase `connection` reports under `identifier`: each link of another connection, and each link of this one under that identifier or an earlier name of it. While a correction says a sync again, a link of a connection that was not removed by then is not one: that connection could still withdraw its purchase itself.
    fn of_one_purchase(
        &self,
        connection: ConnectionId,
        identifier: &str,
        links: impl Iterator<Item = rusqlite::Result<ProviderLink>>,
    ) -> Result<Vec<ProviderLink>, StorageError> {
        let mut reports = Vec::new();
        for link in links {
            let link = link?;
            let same = if link.connection == connection {
                link.identifier == identifier
                    || self.earlier_name(connection, &link.identifier, identifier)?
            } else {
                let then = self.removed_then.as_ref();
                then.is_none_or(|removed| removed.contains(&link.connection))
            };
            if same {
                reports.push(link);
            }
        }
        Ok(reports)
    }

    /// Whether `name` can be what an older feed of `connection` called the purchase it now reports under `identifier`: every feed that ever sent `name` is older than every feed that sent `identifier`. A feed is as old as its first link under the identifier. Any other two identifiers name two purchases.
    fn earlier_name(
        &self,
        connection: ConnectionId,
        name: &str,
        identifier: &str,
    ) -> Result<bool, StorageError> {
        Ok(self.tx.query_row(
            "SELECT NOT EXISTS (
                 SELECT 1 FROM transaction_links AS named
                 WHERE named.provider_connection_id = ?1 AND named.source_identifier = ?2
                     AND (
                         EXISTS (
                             SELECT 1 FROM transaction_links AS own
                             WHERE own.provider_connection_id = ?1 AND own.source_identifier = ?3
                                 AND own.provider_account = named.provider_account
                         )
                         OR (
                             SELECT min(first.id) FROM transaction_links AS first
                             WHERE first.provider_connection_id = ?1 AND first.source_identifier = ?2
                                 AND first.provider_account = named.provider_account
                         ) > (
                             SELECT min(own.id) FROM transaction_links AS own
                             WHERE own.provider_connection_id = ?1 AND own.source_identifier = ?3
                         )
                     )
             )",
            params![connection.0, name, identifier],
            |row| row.get(0),
        )?)
    }

    /// The links of feeds other than `feed` that ended together with `held`, the report under `identifier`, on whichever transaction, report the same purchase, and have no later link under their identifier: at most one of each feed, that of `identifier` before the newest. The withdrawal that ended `held` is stored on each. A link that ended before the engine stored it (upgrade step 24) counts when it ended at the same time, on the same transaction or under `identifier` of the same connection.
    fn ended_with(
        &self,
        feed: Feed<'_>,
        identifier: &str,
        held: &Held,
    ) -> Result<Vec<ProviderLink>, StorageError> {
        let mut statement = self.tx.prepare(
            "SELECT links.id, links.provider_connection_id, links.provider_account, links.source_identifier
             FROM transaction_links AS links
             WHERE (
                     links.ended_by_link_id = ?6
                     OR (
                         ?6 IS NULL AND links.ended_by_link_id IS NULL AND links.removed_at = ?2 AND (
                             links.transaction_id = ?1
                             OR (links.provider_connection_id = ?3 AND links.source_identifier = ?5)
                         )
                     )
                 )
                 AND NOT (links.provider_connection_id = ?3 AND links.provider_account = ?4)
                 AND NOT EXISTS (
                     SELECT 1 FROM transaction_links AS later
                     WHERE later.provider_connection_id = links.provider_connection_id
                         AND later.provider_account = links.provider_account
                         AND later.source_identifier = links.source_identifier
                         AND later.id > links.id
                 )
             ORDER BY links.source_identifier = ?5 DESC, links.id DESC",
        )?;
        let rows = statement.query_map(
            params![
                held.transaction.0,
                held.removed_at,
                feed.connection.0,
                feed.account,
                identifier,
                held.ended_by.map(|link| link.0)
            ],
            ProviderLink::stored,
        )?;
        let mut links: Vec<ProviderLink> = Vec::new();
        for link in self.of_one_purchase(feed.connection, identifier, rows)? {
            if links.iter().all(|kept| kept.feed() != link.feed()) {
                links.push(link);
            }
        }
        Ok(links)
    }

    /// The stored copies of `purchase`, oldest first: [`MATCH`].
    fn copies(&self, purchase: &Purchase) -> Result<Vec<StoredCopy>, StorageError> {
        let mut statement = self.tx.prepare(MATCH)?;
        let mut rows = statement.query(params![
            purchase.account,
            purchase.amount,
            purchase.posted_date
        ])?;
        let mut copies: Vec<StoredCopy> = Vec::new();
        while let Some(row) = rows.next()? {
            let transaction = TransactionId(row.get(4)?);
            if copies
                .last()
                .is_none_or(|copy| copy.transaction != transaction)
            {
                copies.push(StoredCopy {
                    transaction,
                    category: row.get(5)?,
                    files: 0,
                    feeds: Vec::new(),
                });
            }
            let live = row.get::<_, Option<i64>>(0)?.is_some();
            if let (Some(copy), true) = (copies.last_mut(), live) {
                if row.get::<_, Option<i64>>(1)?.is_some() {
                    copy.feeds.push(ProviderLink::stored(row)?);
                } else {
                    copy.files += 1;
                }
            }
        }
        Ok(copies)
    }

    /// The copy already held that a report of `feed` matches, together with the `older` reports of the same purchase (ADR-0006 decisions 2, 6 and 10), or `None`. A copy one of these feeds already reports is another purchase. A copy a feed reports is taken before one only a file does, and one that no other identifier of the same connections reports before one that has such a report; then the one the most live sources report; among those no live source reports, one that holds a category; then the oldest. A pending transaction matches none.
    fn matching(
        &self,
        feed: Feed<'_>,
        older: &[ProviderLink],
        reported: &Facts,
    ) -> Result<Option<TransactionId>, StorageError> {
        if reported.state != "posted" {
            return Ok(None);
        }
        let feeds: Vec<Feed<'_>> = std::iter::once(feed)
            .chain(older.iter().map(ProviderLink::feed))
            .collect();
        Ok(self
            .copies(&reported.purchase())?
            .into_iter()
            .filter(|copy| !feeds.iter().any(|feed| copy.reported_by(*feed)))
            .min_by_key(|copy| {
                let related = copy
                    .feeds
                    .iter()
                    .any(|link| feeds.iter().any(|feed| feed.connection == link.connection));
                (
                    copy.feeds.is_empty(),
                    related,
                    Reverse(copy.live()),
                    copy.live() == 0 && copy.category.is_none(),
                    copy.transaction,
                )
            })
            .map(|copy| copy.transaction))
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
                "UPDATE transaction_links SET removed_at = NULL, ended_by_link_id = NULL WHERE id = ?1",
                params![held.link.0],
            )?;
            self.record(
                Record::TransactionLink(held.link),
                Some("removed_at"),
                Some(&json!(removed_at)),
                None,
            )?;
            if let Some(ended_by) = held.ended_by {
                self.record(
                    Record::TransactionLink(held.link),
                    Some("ended_by"),
                    Some(&json!(ended_by.0)),
                    None,
                )?;
            }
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

    /// Whether `feed` linked a purchase under `identifier` after the link `start`, also when that report ended.
    fn linked_after(
        &self,
        start: i64,
        feed: Feed<'_>,
        identifier: &str,
    ) -> Result<bool, StorageError> {
        Ok(self.tx.query_row(
            "SELECT EXISTS (
                 SELECT 1 FROM transaction_links
                 WHERE provider_connection_id = ?1 AND provider_account = ?2 AND source_identifier = ?3 AND id > ?4
             )",
            params![feed.connection.0, feed.account, identifier, start],
            |row| row.get(0),
        )?)
    }

    /// Whether anything reports `transaction`: a feed, or a file, also an excluded one.
    fn is_reported(&self, transaction: TransactionId) -> Result<bool, StorageError> {
        Ok(self.tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM transaction_links WHERE transaction_id = ?1 AND removed_at IS NULL)",
            params![transaction.0],
            |row| row.get(0),
        )?)
    }

    /// Whether anything but the purchase that `connection` reports under `identifier` links `transaction`: a file import or another connection, whatever the state of its link, or a live link of `connection` under another identifier. Also true when `connection` links the purchase live on another transaction too, because a rewrite would leave that report behind.
    fn linked_otherwise(
        &self,
        connection: ConnectionId,
        identifier: &str,
        transaction: TransactionId,
    ) -> Result<bool, StorageError> {
        Ok(self.tx.query_row(
            "SELECT EXISTS (
                 SELECT 1 FROM transaction_links
                 WHERE transaction_id = ?1
                     AND (provider_connection_id IS NOT ?2 OR (removed_at IS NULL AND source_identifier <> ?3))
             ) OR EXISTS (
                 SELECT 1 FROM transaction_links
                 WHERE provider_connection_id = ?2 AND source_identifier = ?3 AND removed_at IS NULL AND transaction_id <> ?1
             )",
            params![transaction.0, connection.0, identifier],
            |row| row.get(0),
        )?)
    }

    /// Settles each purchase that `import` reports, as [`Self::settle_copies`] does, one copy of each purchase in every round. A round looks for the purchases counted too often once for all of them, because that search can pass over every transaction, so the work grows with the number of different purchases in the import and not with its square. Equal purchases share the rounds: the work grows with the cube of how often one purchase repeats, because each round compares every pair of its copies.
    pub(super) fn settle_import(&mut self, import: super::ImportId) -> Result<(), StorageError> {
        let reached = self.reached_by(import)?;
        self.settle_reached(reached)
    }

    /// Settles each purchase that one of the transactions `beyond` holds, as [`Self::settle_import`] does.
    pub(super) fn settle_reached(
        &mut self,
        mut beyond: Vec<TransactionId>,
    ) -> Result<(), StorageError> {
        loop {
            beyond = self.counted_beyond_reported(&beyond)?;
            let mut settled = false;
            for purchase in &self.purchases_of(&beyond)? {
                settled |= self.settle_copy(purchase)?;
            }
            if !settled {
                return Ok(());
            }
        }
    }

    /// The purchases of `transactions`, each once.
    fn purchases_of(&self, transactions: &[TransactionId]) -> Result<Vec<Purchase>, StorageError> {
        let identifiers =
            serde_json::Value::from_iter(transactions.iter().map(|transaction| transaction.0));
        let mut statement = self.tx.prepare(
            "SELECT DISTINCT account_id, amount, posted_date
             FROM transactions WHERE id IN (SELECT value FROM json_each(?1))
             ORDER BY account_id, amount, posted_date",
        )?;
        let rows = statement.query_map(params![identifiers.to_string()], |row| {
            Ok(Purchase {
                account: row.get(0)?,
                amount: row.get(1)?,
                posted_date: row.get(2)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Settles `purchase` after a change of what its sources report: while more of its copies are counted than the live source that reports the most of them reports (ADR-0006 decision 6), the feeds' links to one copy move to others that those feeds do not report, so that copy is no longer counted. Two copies that no feed reports both are joined, into one that a feed reports before one that only files do, so that the reports of one purchase stay together and a later correction or withdrawal reaches each of them; when there are none, the links of the least reported copy are shared out. A file's link never moves, so a copy that a file reports stays, and its feeds' links move away from it only while a copy without a file is left to remove.
    ///
    /// The category of a copy no longer counted goes to the copy that took its links or, when that one holds another category, to an equal copy that holds none (ADR-0006 decision 11).
    fn settle_copies(&mut self, purchase: &Purchase) -> Result<(), StorageError> {
        loop {
            let copies = self.copies(purchase)?;
            let Some(removable) = copies
                .iter()
                .find(|copy| copy.files == 0 && copy.live() > 0)
            else {
                return Ok(());
            };
            if self
                .counted_beyond_reported(&[removable.transaction])?
                .is_empty()
                || !self.settle_copy(purchase)?
            {
                return Ok(());
            }
        }
    }

    /// Moves the feeds' links of one copy of `purchase`, which is counted too often, as [`Self::settle_copies`] describes. Returns false, with nothing changed, when a file reports every copy.
    fn settle_copy(&mut self, purchase: &Purchase) -> Result<bool, StorageError> {
        let mut copies = self.copies(purchase)?;
        copies.retain(|copy| copy.live() > 0);
        let removable = copies.iter().filter(|copy| copy.files == 0).count();
        let Some(least) = copies
            .iter()
            .filter(|copy| copy.files == 0)
            .min_by_key(|copy| (copy.live(), Reverse(copy.transaction)))
        else {
            return Ok(false);
        };
        let joined = copies
            .iter()
            .flat_map(|from| copies.iter().map(move |to| (from, to)))
            .filter(|(from, to)| {
                from.transaction != to.transaction
                    && !from.feeds.is_empty()
                    && !from.feeds.iter().any(|link| to.reported_by(link.feed()))
                    && (from.files == 0 || to.files > 0 || removable > 1)
            })
            .min_by_key(|(from, to)| {
                (
                    from.files > 0,
                    from.live(),
                    Reverse(from.transaction),
                    to.feeds.is_empty(),
                    Reverse(to.live()),
                    to.transaction,
                )
            });
        let from = joined.map_or(least, |(from, _)| from);
        let mut last = joined.map(|(_, to)| to);
        for link in from.feeds.iter().rev() {
            let to = copies
                .iter()
                .filter(|to| to.transaction != from.transaction && !to.reported_by(link.feed()))
                .min_by_key(|to| {
                    (
                        last.is_none_or(|last| last.transaction != to.transaction),
                        Reverse(to.feeds.len()),
                        Reverse(to.live()),
                        to.transaction,
                    )
                })
                .ok_or_else(|| {
                    StorageError::Internal("no copy can take a link that has to move".into())
                })?;
            self.end(link.link)?;
            self.link(link.feed(), to.transaction, &link.identifier)?;
            last = Some(to);
        }
        let kept = copies
            .iter()
            .find(|copy| copy.transaction != from.transaction && copy.category.is_none());
        if let (0, Some(last)) = (from.files, last)
            && last.category != from.category
            && let Some(to) = Some(last).filter(|last| last.category.is_none()).or(kept)
        {
            let category = self.category_of(from.transaction)?;
            self.carry(from.transaction, category, to.transaction)?;
        }
        Ok(true)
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

    /// Gives `to`, when it has no category, `category`, which `from` held, with the batch or the rule that set it, journaled as carried from `from` so that undoing that batch or rule also reaches `to` (ADR-0023 decision 28). A correction that says the syncs again carries nothing: it gives each category at its end.
    fn carry(
        &mut self,
        from: TransactionId,
        category: Category,
        to: TransactionId,
    ) -> Result<(), StorageError> {
        let Some((category, set_by)) = category.filter(|_| self.removed_then.is_none()) else {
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

    /// Gives `to`, where the purchase that `link` reported on `from` is now, the category of that purchase, once nothing reports `from`: the one [`Self::set_on_the_way`] finds, or else the one of `from` when `to` has none. The category that `to` holds from before stays when a report not newer than the link `newest` counts `to` already.
    fn carry_along(
        &mut self,
        link: LinkId,
        from: TransactionId,
        to: TransactionId,
        newest: i64,
    ) -> Result<(), StorageError> {
        if self.removed_then.is_some() || from == to || self.counted(from)? {
            return Ok(());
        }
        let category = self.category_of(from)?;
        let held = self.category_of(to)?;
        if category.is_none() && held.is_none() {
            return Ok(());
        }
        let counted_before: bool = self.tx.query_row(
            "SELECT EXISTS (
                 SELECT 1 FROM transaction_links WHERE transaction_id = ?1 AND removed_at IS NULL AND id <= ?2
             )",
            params![to.0, newest],
            |row| row.get(0),
        )?;
        if held.is_some() && counted_before {
            return Ok(());
        }
        let read = match self.categorized.take() {
            Some(read) => read,
            None => self.categorized()?,
        };
        let set = self.set_on_the_way(&read, link, to)?;
        self.categorized = Some(read);
        let Some((last, place)) = set else {
            return self.carry(from, category, to);
        };
        if held != last {
            self.put_category(to, held, last, Some(place))?;
        }
        Ok(())
    }

    /// The category that was set last while the purchase that `link` reports was on another transaction, since it left `to`, as it is now, and the transaction it was set on. The bank can change a purchase several times, and each transaction it was on can hold a category from before, so every one is looked at, the latest first. A transaction that something still reports keeps its category for itself.
    fn set_on_the_way(
        &self,
        read: &Categorized,
        link: LinkId,
        to: TransactionId,
    ) -> Result<Option<(Category, TransactionId)>, StorageError> {
        let mut statement = self.tx.prepare(
            "SELECT earlier.id, earlier.transaction_id
             FROM transaction_links AS links JOIN transaction_links AS earlier
                 ON earlier.provider_connection_id = links.provider_connection_id
                 AND earlier.source_identifier = links.source_identifier AND earlier.provider_account = links.provider_account
             WHERE links.id = ?1 AND earlier.id <= ?1
             ORDER BY earlier.id DESC",
        )?;
        let mut places = statement.query([link.0])?;
        let mut left = i64::MAX;
        while let Some(place) = places.next()? {
            let transaction = TransactionId(place.get(1)?);
            let Some(arrived) = read.linked.get(&place.get(0)?) else {
                return Ok(None);
            };
            if transaction == to {
                return Ok(None);
            }
            if !self.counted(transaction)? {
                let entries = read.set.get(&transaction.0).into_iter().flatten().rev();
                for (_, entry) in entries.filter(|(batch, _)| *batch > *arrived && *batch < left) {
                    let value: Option<String> = self.tx.query_row(
                        "SELECT new_value FROM journal_entries WHERE id = ?1",
                        [entry],
                        |row| row.get(0),
                    )?;
                    if let Some((category, setter)) = parse_category(value.as_deref())?
                        && let Some(category) = self.set_by(category, setter)?
                    {
                        return Ok(Some((Some((category, setter)), transaction)));
                    }
                }
            }
            left = *arrived;
        }
        Ok(None)
    }

    /// Reads [`Categorized`] in one pass, because the journal has no index by transaction or by link.
    fn categorized(&self) -> Result<Categorized, StorageError> {
        let mut statement = self.tx.prepare(
            "SELECT transaction_id, transaction_link_id, batch_id, id FROM journal_entries
             WHERE batch_id < ?1 AND (field = 'category' OR (field IS NULL AND transaction_link_id IS NOT NULL))
             ORDER BY id",
        )?;
        let mut rows = statement.query([self.batch.0])?;
        let mut read = Categorized::default();
        while let Some(row) = rows.next()? {
            let batch = row.get(2)?;
            if let Some(link) = row.get(1)? {
                read.linked.insert(link, batch);
            } else {
                let set = read.set.entry(row.get(0)?).or_default();
                set.push((batch, row.get(3)?));
            }
        }
        Ok(read)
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

    /// Ends the links of `connection` made after the link `after` to pending transactions. A pending transaction is the provider's promise of a posting, which a removed connection can never keep (ADR-0013 decision 13).
    fn end_pending(&mut self, connection: ConnectionId, after: i64) -> Result<(), StorageError> {
        let pending = {
            let mut statement = self.tx.prepare(
                "SELECT transaction_links.id
                 FROM transaction_links JOIN transactions ON transactions.id = transaction_links.transaction_id
                 WHERE transaction_links.provider_connection_id = ?1 AND transaction_links.removed_at IS NULL
                     AND transactions.state = 'pending' AND transaction_links.id > ?2
                 ORDER BY transaction_links.id",
            )?;
            let rows =
                statement.query_map(params![connection.0, after], |row| row.get(0).map(LinkId))?;
            rows.collect::<Result<Vec<_>, _>>()?
        };
        for link in pending {
            self.end(link)?;
        }
        Ok(())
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
        self.end_pending(connection, 0)?;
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

mod give_back;
pub(super) use give_back::Settled;
#[cfg(test)]
mod tests;
