//! Provider connections, transactions, and their links as stored, and one provider update applied whole (ADR-0013 decisions 3, 10, 11 and 13, ADR-0023 decisions 2, 4, 5 and 28).

use super::journal::{self, Actor, Journal, Mode, NewBatch, Operation, Record};
use super::refusals::{self, NewRefusal, Resolution};
use super::rules::Setter;
use super::undo::Category;
use super::{AccountId, BatchId, CategoryId, Database, Reader, Reply, StorageError};
use crate::plaid::{Changes, Environment, History, List};
use crate::secret::Secret;
use jiff::Timestamp;
use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};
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

/// A connection the poll fetches: one that is not removed. Its `Debug` prints the token as `[redacted]`.
#[derive(Debug)]
pub(crate) struct PolledConnection {
    pub(crate) id: ConnectionId,
    /// The provider's identifier for the connection.
    pub(crate) provider_item: String,
    pub(crate) access_token: Secret,
    /// The stored bookmark, empty before the first fetch.
    pub(crate) cursor: String,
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
    /// Every connection that is not removed, oldest first.
    pub(crate) fn connections_to_poll(&self) -> Result<Vec<PolledConnection>, StorageError> {
        let mut statement = self.conn.prepare(
            "SELECT id, provider_item, access_token, cursor FROM provider_connections WHERE removed_at IS NULL ORDER BY id",
        )?;
        let rows = statement.query_map([], |row| {
            Ok(PolledConnection {
                id: ConnectionId(row.get(0)?),
                provider_item: row.get(1)?,
                access_token: Secret::new(row.get(2)?),
                cursor: row.get(3)?,
            })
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

    /// The Plaid environment of each stored provider connection, removed ones included, each named once. An environment the schema does not allow is an error.
    pub(crate) fn connection_environments(&self) -> Result<Vec<Environment>, StorageError> {
        let mut statement = self.conn.prepare(
            "SELECT DISTINCT environment FROM provider_connections ORDER BY environment",
        )?;
        let rows = statement.query_map([], |row| row.get::<_, String>(0))?;
        rows.map(|name| {
            let name = name?;
            Environment::parse(&name).ok_or_else(|| {
                StorageError::Internal("a provider connection names an unknown environment".into())
            })
        })
        .collect()
    }
}

impl Database {
    /// Applies one whole update from `connection` in one write transaction: the bank facts of the transactions the connection still links, then the removed transactions, then the added and modified ones matched or stored, then the links from posted to pending transactions, then the new bookmark and the history status (ADR-0013 decision 3). An update that changes nothing writes no batch, but its bookmark is still saved. Any failure saves nothing, the bookmark included.
    ///
    /// `provider_item` is the provider's identifier of the connection the update was fetched for, and `from` the bookmark the fetch began from. When the connection stored under `connection` is no longer that one, or its bookmark is no longer `from`, such as after a restore replaced the database while the update was fetched, nothing is saved, so no change is applied to another connection and no change between the two bookmarks is skipped; the next poll fetches again from the stored one. When the connection was removed while the update was fetched, nothing is saved and the answer is [`StorageError::ConnectionRemoved`].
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

    /// Records `reason` as the connection's current error. It is the engine's own bookkeeping and writes no batch.
    pub(crate) fn record_sync_error(
        &self,
        connection: ConnectionId,
        reason: String,
    ) -> Reply<Result<(), StorageError>> {
        let (reply, receiver) = tokio::sync::oneshot::channel();
        self.writer.submit(Box::new(move |conn| {
            let recorded = (|| {
                let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
                let changed = tx.execute(
                    "UPDATE provider_connections SET last_error = ?1 WHERE id = ?2",
                    params![reason, connection.0],
                )?;
                one_row(changed)?;
                tx.commit()?;
                Ok(())
            })();
            let _ = reply.send(recorded);
        }));
        receiver
    }

    /// Records `reason` as the connection's current error, and that it needs the owner to sign in again (ADR-0013 decision 6). The time it was first learned, `now`, is kept until a finished repair or a successful update clears it. It is the engine's own bookkeeping and writes no batch.
    pub(crate) fn record_repair_needed(
        &self,
        connection: ConnectionId,
        reason: String,
        now: Timestamp,
    ) -> Reply<Result<(), StorageError>> {
        let (reply, receiver) = tokio::sync::oneshot::channel();
        self.writer.submit(Box::new(move |conn| {
            let recorded = (|| {
                let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
                let changed = tx.execute(
                    "UPDATE provider_connections SET last_error = ?1, repair_needed_at = coalesce(repair_needed_at, ?2) WHERE id = ?3",
                    params![reason, now.as_millisecond(), connection.0],
                )?;
                one_row(changed)?;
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

    /// Marks a connection the provider no longer knows as removed, ends its links to pending transactions, and closes its accounts, in one batch with the engine as actor. Its links to posted transactions stay live (ADR-0013 decision 13). A waiting repair sign-in of the connection is cancelled, as bookkeeping in the same transaction. A connection already removed changes nothing.
    pub(crate) fn remove_gone_connection(
        &self,
        connection: ConnectionId,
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
                journal.remove_connection(connection)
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
         SET cursor = ?1, history_complete = max(history_complete, ?2), last_ok_at = ?3, last_error = NULL, repair_needed_at = NULL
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

/// Fails unless a statement changed exactly one row.
fn one_row(changed: usize) -> Result<(), StorageError> {
    if changed == 1 {
        Ok(())
    } else {
        Err(StorageError::Internal(
            "no provider connection has this identifier".into(),
        ))
    }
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

/// A transaction this connection already supplied: its link and its stored facts.
struct Held {
    link: LinkId,
    transaction: TransactionId,
    removed_at: Option<i64>,
    facts: Facts,
    /// The provider's identifier for the account of the link's feed.
    provider_account: String,
}

/// Another copy of a purchase that a connection reports: its live link, the identifier it holds, and the transaction it joins.
struct OtherCopy {
    link: LinkId,
    identifier: String,
    transaction: TransactionId,
}

/// How the first pass of an update treated a transaction the connection still links under an identifier the update sends.
#[derive(Clone, Copy)]
enum Refresh {
    /// Its facts were applied; true when its amount or posted date changed, so it is matched again.
    Applied(bool),
    /// Its amount or posted date changes and another source also links the transaction, which is never rewritten: the connection's link leaves it with the removals, and the corrected purchase arrives as a new report (ADR-0006 decision 14). With the category the transaction held before the update, and what set it.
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
    /// Applies one update in three passes (ADR-0006 decision 6). First the bank facts of each added or modified transaction the connection still links, so a link a removal moves is decided on the facts as they are after the update, and a link that moves onto a transaction another live source reports never rewrites it. A change of the amount or posted date of a transaction another source also links never rewrites it (ADR-0006 decision 14): the connection's link leaves it with the removals, and no other removal moves the connection's link off it. Then the removals, so a purchase the update removes and sends again under a new identifier is matched once its old link has ended, as in two separate updates. Then the matches: each transaction sent that the connection does not link live is matched or stored, each one whose amount or posted date the first pass changed is matched again as a newly reported one would be, and each corrected purchase whose link left a transaction another source links is matched or stored as a new report. A removal wins over an addition or a modification of the same identifier in the update: that transaction is not stored or changed, and its removal ends only a link held before the update. An identifier the update sends twice, in its added and its modified transactions or twice in one of them, is applied once, from its later copy, its added transactions taken before its modified ones (ADR-0006 decision 14). Then it links each posted transaction to the pending one it replaced (ADR-0023 decision 28), then applies the rules to each transaction first supplied by this update that still has no category (ADR-0004 decision 1), except a corrected purchase whose link left a transaction another source links: no rule runs for it, and the transaction it lands on keeps its own category if it has one; otherwise it takes the category the transaction the link left held before the update, whether or not that transaction stays counted (ADR-0006 decision 14). A posted transaction the connection never sent before that matches a transaction already held is linked to it, which keeps its category; any other is stored as a new transaction (ADR-0006 decisions 2 to 7 and 10).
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
        // Each identifier the connection still links, and how the first pass treated it.
        let mut refreshed = std::collections::HashMap::new();
        for transaction in &sent {
            let Some(account) = self.account_of(connection, &transaction.account_id)? else {
                continue;
            };
            let Some(held) = self
                .held(connection, &transaction.transaction_id)?
                .filter(|held| held.removed_at.is_none())
            else {
                continue;
            };
            let feed = Feed {
                connection,
                account: &transaction.account_id,
            };
            let reported = Facts::reported(account, transaction);
            // The transaction already has the live feed's link under another identifier, so this report is another purchase.
            let another = held.provider_account != feed.account
                && self.has_live_link(feed, held.transaction)?;
            if !another {
                self.name_feed(&held, feed)?;
            }
            // A pending transaction takes no part in matching, so one that posts is matched for the first time.
            let rematch = held.facts.amount != reported.amount
                || held.facts.posted_date != reported.posted_date
                || held.facts.state != reported.state;
            let refresh = if another || self.corrects_shared(feed, &held, &reported)? {
                Refresh::Shared(held.transaction, self.category_of(held.transaction)?)
            } else {
                if self.update(&held, &reported)? {
                    applied.updated += 1;
                }
                Refresh::Applied(rematch)
            };
            refreshed.insert(transaction.transaction_id.as_str(), refresh);
        }
        // The identifiers whose link leaves a transaction another source also links, in the order sent: no other removal moves their link.
        let shared: Vec<&str> = sent
            .iter()
            .map(|transaction| transaction.transaction_id.as_str())
            .filter(|identifier| matches!(refreshed.get(identifier), Some(Refresh::Shared(..))))
            .collect();
        let ended = changes
            .removed
            .iter()
            .map(|removed| removed.transaction_id.as_str())
            .chain(shared.iter().copied());
        for identifier in ended {
            if self.end_link(connection, identifier, &shared, &mut moved)? {
                applied.removed += 1;
            }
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
                let held = self.held(connection, &transaction.transaction_id)?;
                let matched = match &held {
                    Some(held) if held.removed_at.is_none() => None,
                    _ => self.matching(connection, &reported)?,
                };
                match (held, matched) {
                    (Some(held), Some(matched)) if matched != held.transaction => {
                        applied.linked += 1;
                        self.link(feed, matched, &transaction.transaction_id)?;
                        supplied.push(matched);
                        matched
                    }
                    (Some(held), _)
                        if held.removed_at.is_none()
                            || (!self.has_live_link(feed, held.transaction)?
                                && !self.corrects_shared(feed, &held, &reported)?) =>
                    {
                        self.name_feed(&held, feed)?;
                        if self.update(&held, &reported)? {
                            applied.updated += 1;
                        }
                        held.transaction
                    }
                    (_, Some(matched)) => {
                        applied.linked += 1;
                        self.link(feed, matched, &transaction.transaction_id)?;
                        supplied.push(matched);
                        matched
                    }
                    (_, None) => {
                        applied.added += 1;
                        let id = self.add(feed, &transaction.transaction_id, &reported)?;
                        supplied.push(id);
                        id
                    }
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

    /// The transaction this connection supplied under `identifier`: the one its live link joins, or else the one its latest removed link joins.
    fn held(
        &self,
        connection: ConnectionId,
        identifier: &str,
    ) -> Result<Option<Held>, StorageError> {
        Ok(self
            .tx
            .query_row(
                "SELECT transaction_links.id, transaction_id, removed_at, account_id, amount, posted_date, authorized_date,
                        description, state, provider_account
                 FROM transaction_links JOIN transactions ON transactions.id = transaction_links.transaction_id
                 WHERE provider_connection_id = ?1 AND source_identifier = ?2
                 ORDER BY removed_at IS NOT NULL, transaction_links.id DESC
                 LIMIT 1",
                params![connection.0, identifier],
                |row| {
                    Ok(Held {
                        link: LinkId(row.get(0)?),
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
                        provider_account: row.get(9)?,
                    })
                },
            )
            .optional()?)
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

    /// Makes the held link name `feed`, which now reports its identifier, and journals the change. A link that already names it changes nothing.
    fn name_feed(&mut self, held: &Held, feed: Feed<'_>) -> Result<(), StorageError> {
        if held.provider_account == feed.account {
            return Ok(());
        }
        self.tx.execute(
            "UPDATE transaction_links SET provider_account = ?1 WHERE id = ?2",
            params![feed.account, held.link.0],
        )?;
        self.record(
            Record::TransactionLink(held.link),
            Some("provider_account"),
            Some(&json!(held.provider_account)),
            Some(&json!(feed.account)),
        )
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
            .held(feed.connection, identifier)?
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

    /// Whether `reported` changes the amount or posted date of the transaction `held` joins while a source other than `feed` links it, whatever the state of that link: a file import, excluded or not, or another feed, of this connection or another, whether or not it removed the transaction. Such a correction never rewrites the transaction (ADR-0006 decision 14).
    fn corrects_shared(
        &self,
        feed: Feed<'_>,
        held: &Held,
        reported: &Facts,
    ) -> Result<bool, StorageError> {
        if held.facts.amount == reported.amount && held.facts.posted_date == reported.posted_date {
            return Ok(false);
        }
        Ok(self.tx.query_row(
            "SELECT EXISTS (
                 SELECT 1 FROM transaction_links
                 WHERE transaction_id = ?1 AND id <> ?2
                     AND (provider_connection_id IS NOT ?3 OR provider_account IS NOT ?4)
             )",
            params![
                held.transaction.0,
                held.link.0,
                feed.connection.0,
                feed.account
            ],
            |row| row.get(0),
        )?)
    }

    /// Ends this connection's link to the transaction it removed or corrected (ADR-0006 decisions 11 and 14), and, when the link's feed is the live feed of the transaction's account, every live link to that transaction from a removed connection (ADR-0013 decision 13) or from an ended feed of this connection. A withdrawal for an ended feed ends that feed's link only. When another live source still reports that transaction, and the link's feed reports another copy of the same purchase that fewer other live sources report, under an identifier not in `shared`, the feed's link to that copy moves to the transaction it removed, so the copies each source reports stay nested and the purchase is counted once, and the move is added to `moved` as (copy, transaction kept) for its category to carry. Returns whether a live link ended.
    fn end_link(
        &mut self,
        connection: ConnectionId,
        identifier: &str,
        shared: &[&str],
        moved: &mut Vec<(TransactionId, TransactionId)>,
    ) -> Result<bool, StorageError> {
        let link = self
            .tx
            .query_row(
                "SELECT links.id, links.transaction_id, links.provider_account,
                        accounts.provider_connection_id IS links.provider_connection_id
                            AND accounts.provider_account IS links.provider_account
                 FROM transaction_links AS links
                 JOIN transactions ON transactions.id = links.transaction_id
                 JOIN accounts ON accounts.id = transactions.account_id
                 WHERE links.provider_connection_id = ?1 AND links.source_identifier = ?2 AND links.removed_at IS NULL",
                params![connection.0, identifier],
                |row| {
                    Ok((
                        LinkId(row.get(0)?),
                        TransactionId(row.get(1)?),
                        row.get::<_, String>(2)?,
                        row.get::<_, bool>(3)?,
                    ))
                },
            )
            .optional()?;
        let Some((link, removed, account, live)) = link else {
            return Ok(false);
        };
        self.end(link)?;
        if live {
            self.end_ended_feeds_links(connection, removed)?;
        }
        let feed = Feed {
            connection,
            account: &account,
        };
        if let Some(copy) = self.fewer_reported_copy(feed, removed, shared)? {
            self.end(copy.link)?;
            self.link(feed, removed, &copy.identifier)?;
            moved.push((copy.transaction, removed));
        }
        Ok(true)
    }

    /// Ends every live link to `transaction` from a removed connection or from `connection`, whose live feed's link has ended, each with its journal entry: the live feed alone decides whether a purchase it reported still exists (ADR-0013 decision 13).
    fn end_ended_feeds_links(
        &mut self,
        connection: ConnectionId,
        transaction: TransactionId,
    ) -> Result<(), StorageError> {
        let links = {
            let mut statement = self.tx.prepare(
                "SELECT transaction_links.id FROM transaction_links
                 JOIN provider_connections ON provider_connections.id = transaction_links.provider_connection_id
                 WHERE transaction_links.transaction_id = ?1 AND transaction_links.removed_at IS NULL
                     AND (provider_connections.removed_at IS NOT NULL OR provider_connections.id = ?2)
                 ORDER BY transaction_links.id",
            )?;
            let rows = statement.query_map(params![transaction.0, connection.0], |row| {
                row.get(0).map(LinkId)
            })?;
            rows.collect::<Result<Vec<_>, _>>()?
        };
        for link in links {
            self.end(link)?;
        }
        Ok(())
    }

    /// Nests again the copies of each purchase that `import` reports, once the owner's undo of the exclusion `exclusion` made it live again (ADR-0006 decision 13). For each transaction the import links that a feed no longer links live, the feed's link to a copy of the same purchase that fewer other live sources report moves to it, as a removal moves it (decision 11), and the copy's category carries. A purchase the import reports that is still counted more often than the live source that reports the most of its copies, as [`Journal::counted_beyond_reported`] counts them, refuses the undo with [`StorageError::UndoWouldCountTwice`], naming its counted copies, and the caller's error rolls the whole batch back.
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
            if let Some(copy) = self.fewer_reported_copy(feed, transaction, &[])? {
                self.end(copy.link)?;
                self.link(feed, transaction, &copy.identifier)?;
                moved.push((copy.transaction, transaction));
            }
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

    /// The live link of `feed` to the copy of the same purchase as `removed` that the fewest live sources report, under an identifier not in `shared`, when `removed` is posted and not marked as a duplicate, and fewer other live sources report that copy than still report `removed`. A copy is a posted transaction of the same account, amount and posted date, not marked as a duplicate.
    fn fewer_reported_copy(
        &self,
        feed: Feed<'_>,
        removed: TransactionId,
        shared: &[&str],
    ) -> Result<Option<OtherCopy>, StorageError> {
        let mut statement = self.tx.prepare(
            "SELECT copy_links.id, copy_links.source_identifier, copies.id
                 FROM transactions AS removed
                 JOIN transactions AS copies ON copies.account_id = removed.account_id
                     AND copies.amount = removed.amount AND copies.posted_date = removed.posted_date
                     AND copies.state = 'posted' AND copies.duplicate_of_id IS NULL AND copies.id <> removed.id
                 JOIN transaction_links AS copy_links ON copy_links.transaction_id = copies.id
                     AND copy_links.provider_connection_id = ?2 AND copy_links.provider_account = ?3
                     AND copy_links.removed_at IS NULL
                 WHERE removed.id = ?1 AND removed.state = 'posted' AND removed.duplicate_of_id IS NULL
                     AND (SELECT count(*) FROM live_transaction_links WHERE transaction_id = copies.id) - 1
                         < (SELECT count(*) FROM live_transaction_links WHERE transaction_id = removed.id)
                 ORDER BY (SELECT count(*) FROM live_transaction_links WHERE transaction_id = copies.id), copies.id DESC",
        )?;
        let copies =
            statement.query_map(params![removed.0, feed.connection.0, feed.account], |row| {
                Ok(OtherCopy {
                    link: LinkId(row.get(0)?),
                    identifier: row.get(1)?,
                    transaction: TransactionId(row.get(2)?),
                })
            })?;
        for copy in copies {
            let copy = copy?;
            if !shared.contains(&copy.identifier.as_str()) {
                return Ok(Some(copy));
            }
        }
        Ok(None)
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
                     AND NOT EXISTS (SELECT 1 FROM transactions AS replacing WHERE replacing.replaced_pending_id = transactions.id)",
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
