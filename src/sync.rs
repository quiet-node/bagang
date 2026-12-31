//! The bank poll: fetches each connection's update from Plaid and applies it whole (ADR-0013 decisions 3, 8 to 11, and 13).

use crate::plaid::{ConnectionState, History, PlaidClient, PlaidError, Skipped};
use crate::scheduler::sources;
use crate::secret::Secret;
use crate::storage::{
    Applied, ConnectionId, Database, Job, PolledConnection, RETRY, StorageError, SyncFailure,
};
use jiff::{SignedDuration, Timestamp};

/// How long after its last success a connection whose history is still loading is synced again (ADR-0013 decision 8). Plaid imports the history in about a minute and says it may take 2 minutes or more.
const LOADING: SignedDuration = SignedDuration::from_mins(2);

/// What one connection's sync did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Report {
    pub(crate) connection: ConnectionId,
    /// When the owner last repaired the connection, as the sync read it.
    repaired_at: Option<i64>,
    /// Whether Plaid reported the connection gone, whether or not recording its removal succeeded.
    gone: bool,
    pub(crate) outcome: Outcome,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    /// The update was applied.
    Synced {
        applied: Applied,
        /// Transactions the client refused: not in US dollars, or unreadable.
        skipped: Skipped,
        history: History,
    },
    /// The provider no longer knows the connection, so it is marked removed (ADR-0013 decision 13).
    Removed,
    /// The owner removed the connection while its update was fetched, so nothing was saved.
    RemovedMeanwhile,
    /// The sync failed. It is tried again 15 minutes after the failure, or 4 hours after it while the connection needs the owner's repair. The reason names no secret.
    Failed { reason: String },
}

impl Report {
    /// Whether this sync failed.
    pub(crate) fn failed(&self) -> bool {
        matches!(self.outcome, Outcome::Failed { .. })
    }

    /// The report in words, holding numbers and the connection's identifier only. Until the history is complete it says "initial import still running" instead of counts (ADR-0013 decision 9).
    pub(crate) fn summary(&self) -> String {
        match &self.outcome {
            Outcome::Synced {
                history: History::Loading,
                ..
            } => "initial import still running".to_owned(),
            Outcome::Synced {
                applied, skipped, ..
            } => format!(
                "added {}, linked {}, updated {}, removed {}, pending replaced {}; skipped {} not in US dollars; kept {} refused",
                applied.added,
                applied.linked,
                applied.updated,
                applied.removed,
                applied.replaced_pending,
                skipped.not_usd,
                applied.refused
            ),
            Outcome::Removed => format!(
                "the provider no longer knows bank connection {}; it is marked removed",
                self.connection.0
            ),
            Outcome::RemovedMeanwhile => format!(
                "bank connection {} was removed while its update was fetched; nothing was saved",
                self.connection.0
            ),
            Outcome::Failed { reason } => format!(
                "bank connection {} failed to sync: {reason}",
                self.connection.0
            ),
        }
    }
}

/// Syncs `connection` at `now`: fetches every page after its stored bookmark and applies them together. A failure partway drops the pages fetched, records the error on the connection, and the connection's next sync starts again from the stored bookmark. A fetch that Plaid refuses because the owner must sign in again also records that the connection needs repair (ADR-0013 decision 6).
pub(crate) async fn sync(
    database: &Database,
    client: &PlaidClient,
    connection: PolledConnection,
    now: Timestamp,
) -> Report {
    let PolledConnection {
        id,
        provider_item,
        access_token,
        cursor,
        repaired_at,
        ..
    } = connection;
    let failure = |reason, needs_repair| SyncFailure {
        reason,
        needs_repair,
        now,
    };
    let mut gone = false;
    let outcome = match client.fetch_update(&access_token, &cursor).await {
        Ok(update) => {
            let (skipped, history) = (update.changes.skipped, update.changes.history);
            let applied = database
                .apply_update(id, provider_item.clone(), cursor, update, now)
                .await;
            match applied {
                Ok(Err(StorageError::ConnectionRemoved)) => Outcome::RemovedMeanwhile,
                reply => match stored(reply) {
                    Ok(applied) => Outcome::Synced {
                        applied,
                        skipped,
                        history,
                    },
                    Err(reason) => {
                        failed(
                            database,
                            id,
                            provider_item,
                            repaired_at,
                            failure(reason, false),
                        )
                        .await
                    }
                },
            }
        }
        Err(PlaidError::ConnectionGone) => {
            gone = true;
            let removed = database
                .remove_gone_item(id, provider_item.clone(), now)
                .await;
            match stored(removed) {
                Ok(_) => Outcome::Removed,
                Err(reason) => {
                    failed(
                        database,
                        id,
                        provider_item,
                        repaired_at,
                        failure(reason, false),
                    )
                    .await
                }
            }
        }
        Err(error @ PlaidError::LoginRequired) => {
            failed(
                database,
                id,
                provider_item,
                repaired_at,
                failure(error.to_string(), true),
            )
            .await
        }
        Err(error) => {
            failed(
                database,
                id,
                provider_item,
                repaired_at,
                failure(owner_reason(&error), false),
            )
            .await
        }
    };
    Report {
        connection: id,
        repaired_at,
        gone,
        outcome,
    }
}

/// Syncs `connection`, then reads its state and its account list once each; neither read depends on the other. A connection is not read when Plaid reported it gone, even if its removal could not be saved, nor when [`live_token`] finds none: that is judged on the stored connection, whatever its sync returned.
async fn sync_and_note_consent(
    database: &Database,
    client: &PlaidClient,
    connection: PolledConnection,
    now: Timestamp,
) -> Report {
    let (id, provider_item) = (connection.id, connection.provider_item.clone());
    let report = sync(database, client, connection, now).await;
    if !report.gone
        && let Some(token) = live_token(database, id, &provider_item).await
    {
        let item = provider_item.clone();
        note_consent(database, client, id, item, &token, report.repaired_at, now).await;
        let item = provider_item.clone();
        note_listed(database, client, id, item, &token, now).await;
        // Last, so that the accounts are judged only once the list's answer is stored.
        let tried = database.record_list_tried(id, provider_item, now).await;
        if let Err(reason) = stored(tried) {
            tracing::warn!(op = "bank_sync", reason = %reason, "the time of an account list read could not be recorded");
        }
    }
    report
}

/// The access token of `connection` as stored now, or `None` when the connection is removed, no longer has the `provider_item` that was synced, as after a restore, or cannot be read, which is logged.
async fn live_token(
    database: &Database,
    connection: ConnectionId,
    provider_item: &str,
) -> Option<Secret> {
    let read = database
        .read(|reader| reader.connections_to_poll())
        .await
        .map_err(|error| error.to_string())
        .and_then(|read| read.map_err(|error| sources(&error)));
    match read {
        Ok(live) => live
            .into_iter()
            .find(|read| read.id == connection && read.provider_item == provider_item)
            .map(|read| read.access_token),
        Err(reason) => {
            tracing::error!(%reason, op = "bank_sync", "a connection's token could not be read");
            None
        }
    }
}

/// Reads the connection's account list once and stores that the bank lists each account it names at `now`, so the status can warn about an account the bank no longer shares; a closed account it names is opened again (ADR-0013 decision 8). The poll makes this one call after each sync of the connection. A failed read or write, or a list of another connection, is logged and changes nothing else.
async fn note_listed(
    database: &Database,
    client: &PlaidClient,
    connection: ConnectionId,
    provider_item: String,
    token: &Secret,
    now: Timestamp,
) {
    let listed = match client.accounts(token).await {
        Ok(listed) if listed.item_id == provider_item => listed,
        Ok(_) => {
            tracing::warn!(
                op = "bank_sync",
                "the account list read is of another connection"
            );
            return;
        }
        Err(error) => {
            tracing::warn!(op = "bank_sync", reason = %error, "a connection's account list could not be read");
            return;
        }
    };
    let accounts = listed
        .accounts
        .into_iter()
        .map(|account| account.account_id)
        .collect();
    let reply = database
        .record_listed(connection, provider_item, accounts, now)
        .await;
    if let Err(reason) = stored(reply) {
        tracing::warn!(op = "bank_sync", reason = %reason, "the accounts a bank lists could not be recorded");
    }
}

/// Reads the connection's state once and records that it needs a repair when the state says so, also after a sync that succeeded, unless the owner finished a repair after the sync read `repaired_at` (ADR-0013 decision 6). Stores when its consent ends, or clears it when Plaid reports none, so the status can warn the owner before the connection stops. Stores when Plaid last reached the bank too, so old data at Plaid is noticed even when the syncs succeed; without such a time the stored one stays (ADR-0004 decision 8). Stores Plaid's identifier for its bank too, when the connection has none, so a second sign-in there is refused (ADR-0013 decision 5), and the name Plaid gives the bank, when it gives one, for the question before a removal. The poll makes this one call after each sync of the connection, so a connection that is not due is not read; a sync run on its own reads nothing. A failed read or write, or a time that cannot be read, is logged and changes nothing else: the sync's own result stands.
async fn note_consent(
    database: &Database,
    client: &PlaidClient,
    connection: ConnectionId,
    provider_item: String,
    token: &Secret,
    repaired_at: Option<i64>,
    now: Timestamp,
) {
    let state = client.connection_state(token).await;
    if matches!(
        state.as_ref().map(|item| &item.state),
        Ok(ConnectionState::NeedsRepair) | Err(PlaidError::LoginRequired)
    ) {
        mark_for_repair(
            database,
            connection,
            provider_item.clone(),
            repaired_at,
            now,
        )
        .await;
    }
    let item = match state {
        Ok(item) => item,
        Err(error) => {
            tracing::warn!(op = "bank_sync", reason = %error, "a connection's state could not be read");
            return;
        }
    };
    if let Some(institution) = item.institution_id {
        let reply = database
            .name_institution(connection, provider_item.clone(), institution, now)
            .await;
        if let Err(reason) = stored(reply) {
            tracing::warn!(op = "bank_sync", reason = %reason, "the bank of a connection could not be recorded");
        }
    }
    if let Some(name) = item.institution_name {
        let reply = database
            .record_bank_name(connection, provider_item.clone(), name)
            .await;
        if let Err(reason) = stored(reply) {
            tracing::warn!(op = "bank_sync", reason = %reason, "the name of a connection's bank could not be recorded");
        }
    }
    match item.provider_reached_at {
        Ok(None) => {}
        Ok(Some(reached)) => {
            let reply = database
                .record_provider_reached(connection, provider_item.clone(), reached)
                .await;
            if let Err(reason) = stored(reply) {
                tracing::warn!(op = "bank_sync", reason = %reason, "the time Plaid last reached a bank could not be recorded");
            }
        }
        Err(_) => {
            tracing::warn!(
                op = "bank_sync",
                "the time Plaid last reached a bank could not be read"
            );
        }
    }
    let Ok(ends) = item.consent_expires_at else {
        tracing::warn!(op = "bank_sync", "a consent time could not be read");
        return;
    };
    let reply = database
        .record_consent_expiry(connection, provider_item, ends)
        .await;
    if let Err(reason) = stored(reply) {
        tracing::warn!(op = "bank_sync", reason = %reason, "a consent time could not be recorded");
    }
}

/// Asks Plaid for the bank of each live connection that has no identifier for it, and stores it at `now`, so a sign-in that finished there is found to be a second one before its exchange (ADR-0013 decision 5). A connection Plaid no longer knows is recorded as removed, and one Plaid names no bank for stays as it is. Returns false when the bank of one could not be read or stored: whether a sign-in is a second one is then not known.
pub(crate) async fn name_banks(database: &Database, client: &PlaidClient, now: Timestamp) -> bool {
    let environment = client.environment();
    let unnamed = stored(
        database
            .read(move |reader| reader.unnamed_connections(environment))
            .await,
    );
    let Ok(unnamed) = unnamed else { return false };
    for (connection, provider_item, access_token) in unnamed {
        match client.connection_state(&access_token).await {
            Ok(item) => {
                let Some(institution) = item.institution_id else {
                    continue;
                };
                let reply = database
                    .name_institution(connection, provider_item, institution, now)
                    .await;
                if let Err(error) = flattened(reply) {
                    tracing::error!(reason = %sources(error.as_ref()), op = "connect_bank", "the bank of a connection could not be recorded, so a finished bank sign-in waits; it is tried again");
                    return false;
                }
            }
            Err(PlaidError::ConnectionGone) => {
                let removed = database
                    .remove_gone_item(connection, provider_item, now)
                    .await;
                if let Err(error) = flattened(removed) {
                    tracing::error!(reason = %sources(error.as_ref()), op = "connect_bank", "a connection gone at Plaid could not be removed here, so a finished bank sign-in waits; it is tried again");
                    return false;
                }
            }
            Err(error) => {
                tracing::warn!(op = "connect_bank", reason = %error, "the bank of a connection could not be read, so a finished bank sign-in is not exchanged yet; it is tried again");
                return false;
            }
        }
    }
    true
}

/// Reads the state of `connection` at Plaid at `now`, as a second sign-in at its bank can have ended it, and records as [`sync`] does that it needs a repair or that Plaid no longer knows it. Any other answer changes nothing: the connection's next sync reads its state again.
pub(crate) async fn check(
    database: &Database,
    client: &PlaidClient,
    connection: ConnectionId,
    now: Timestamp,
) {
    let read = database
        .read(|reader| reader.connections_to_poll())
        .await
        .map_err(|error| error.to_string())
        .and_then(|read| read.map_err(|error| sources(&error)));
    let connections = match read {
        Ok(connections) => connections,
        Err(reason) => {
            tracing::error!(%reason, op = "connect_bank", "the first connection of a bank could not be read");
            return;
        }
    };
    let Some(first) = connections.into_iter().find(|read| read.id == connection) else {
        return;
    };
    let state = client.connection_state(&first.access_token).await;
    let unread = match state.map(|item| item.state) {
        Ok(ConnectionState::Healthy) => return,
        Ok(ConnectionState::NeedsRepair) | Err(PlaidError::LoginRequired) => {
            mark_for_repair(
                database,
                connection,
                first.provider_item,
                first.repaired_at,
                now,
            )
            .await;
            return;
        }
        Err(PlaidError::ConnectionGone) => {
            // A failure is logged there, and the next sync finds the connection gone again.
            let removed = database
                .remove_gone_item(connection, first.provider_item, now)
                .await;
            let _ = stored(removed);
            return;
        }
        Ok(ConnectionState::Failing { code }) => {
            code.map_or_else(|| "no code".to_owned(), |code| code.as_str().to_owned())
        }
        Err(error) => sources(&error),
    };
    tracing::warn!(reason = %unread, op = "connect_bank", "the first connection of a bank was not found healthy; its next sync reads its state again");
}

/// The words the owner reads as a connection's error. Two Plaid codes name a step at the bank that update mode is not documented to do, so they get an instruction and set no repair. Any other failure keeps its own text, which names no bank text.
fn owner_reason(error: &PlaidError) -> String {
    match error {
        PlaidError::Refused {
            code: Some(code), ..
        } => match code.as_str() {
            "ITEM_LOCKED" => "the bank locked the connection: unlock it at your bank".to_owned(),
            "INSUFFICIENT_CREDENTIALS" => {
                "the bank asks for more sign-in details: run bagang bank repair <connection>; if the repair does not help, leave the bank connected: its posted purchases stay counted, and bagang sync-status --owner shows its state; one more account of that bank cannot be shared in this version".to_owned()
            }
            _ => error.to_string(),
        },
        _ => error.to_string(),
    }
}

/// The result of a storage call, with either failure of it as one error.
fn flattened<T>(
    reply: Result<Result<T, StorageError>, tokio::sync::oneshot::error::RecvError>,
) -> Result<T, Box<dyn std::error::Error>> {
    Ok(reply??)
}

/// The result of a storage call, with a failure in words that name no secret and its sources logged.
fn stored<T>(
    reply: Result<Result<T, StorageError>, tokio::sync::oneshot::error::RecvError>,
) -> Result<T, String> {
    flattened(reply).map_err(|error| {
        tracing::error!(reason = %sources(error.as_ref()), op = "bank_sync", "a sync could not be saved");
        error.to_string()
    })
}

/// Records `failure` on the connection as [`Database::record_sync_failure`] does, and returns the failed outcome.
async fn failed(
    database: &Database,
    connection: ConnectionId,
    provider_item: String,
    repaired_at: Option<i64>,
    failure: SyncFailure,
) -> Outcome {
    let reason = failure.reason.clone();
    if let Err(error) = stored(
        database
            .record_sync_failure(connection, provider_item, repaired_at, failure)
            .await,
    ) {
        tracing::error!(reason = %error, op = "bank_sync", "a sync error could not be recorded");
    }
    Outcome::Failed { reason }
}

/// Records that `connection` needs the owner's repair, as [`sync`] does when Plaid refuses its fetch for that reason.
async fn mark_for_repair(
    database: &Database,
    connection: ConnectionId,
    provider_item: String,
    repaired_at: Option<i64>,
    now: Timestamp,
) {
    let failure = SyncFailure {
        reason: PlaidError::LoginRequired.to_string(),
        needs_repair: true,
        now,
    };
    failed(database, connection, provider_item, repaired_at, failure).await;
}

/// `duration` in milliseconds.
fn millis(duration: SignedDuration) -> i64 {
    i64::try_from(duration.as_millis()).unwrap_or(i64::MAX)
}

/// When `connection` is next synced, in milliseconds (ADR-0013 decision 8). A connection that waits for the owner's repair is due the poll's period after its last failed sync, because its sign-in can heal without a repair, and any other whose last sync failed is due 15 minutes after that failure. Either is due at once when that failure lies in the future because the clock was set back or was stored before its time was kept. Otherwise it is due at once when it never synced, when the owner repaired it after its last sync, or when its last success lies in the future because the clock was set back; and else 2 minutes after its last success while its history is still loading, or the poll's period after it once the history is complete. A repair later than `now` was finished while the poll ran, or before the clock was set back: it makes the connection due when its time comes, if that is before the wait after its last success ends.
fn due_at(connection: &PolledConnection, now: i64) -> i64 {
    if connection.repair_needed || connection.failing {
        let wait = if connection.repair_needed {
            Job::BankPoll.every()
        } else {
            RETRY
        };
        return match connection.poll_failed_at {
            Some(failed) if failed <= now => failed.saturating_add(millis(wait)),
            _ => i64::MIN,
        };
    }
    let Some(ok) = connection.last_ok_at else {
        return i64::MIN;
    };
    if ok > now {
        return i64::MIN;
    }
    let wait = if connection.history_complete {
        Job::BankPoll.every()
    } else {
        LOADING
    };
    let wait_ends = ok.saturating_add(millis(wait));
    match connection.repaired_at {
        Some(repaired) if repaired > ok => repaired.min(wait_ends),
        _ => wait_ends,
    }
}

/// Whether `connection` is synced at `now`: [`due_at`] has come.
fn due(connection: &PolledConnection, now: Timestamp) -> bool {
    let now = now.as_millisecond();
    due_at(connection, now) <= now
}

/// How long after a poll at `now` that returned `reports` the bank poll runs again, with `connections` as stored after it: when the first connection is due, no later than the poll's period and no sooner than at once. A connection still due after its sync failed is one whose failure could not be saved, and waits 15 minutes, unless the owner repaired it since.
pub(crate) fn next_poll_in(
    connections: &[PolledConnection],
    now: Timestamp,
    reports: &[Report],
) -> SignedDuration {
    let period = Job::BankPoll.every();
    let now = now.as_millisecond();
    let next = connections
        .iter()
        .map(|connection| {
            let failed = reports.iter().any(|report| {
                report.connection == connection.id
                    && report.failed()
                    && report.repaired_at == connection.repaired_at
            });
            let at = due_at(connection, now);
            if failed && at <= now {
                now.saturating_add(millis(RETRY))
            } else {
                at
            }
        })
        .min();
    next.map_or(period, |next| {
        SignedDuration::from_millis(next.saturating_sub(now).max(0)).min(period)
    })
}

/// Syncs every connection not removed that is due, one after another, and returns a report for each. One connection's failure never stops the others. Fails only when the connections cannot be read.
pub(crate) async fn poll(
    database: &Database,
    client: &PlaidClient,
    now: Timestamp,
) -> Result<Vec<Report>, String> {
    let connections = stored(database.read(|reader| reader.connections_to_poll()).await)?;
    let mut reports = Vec::with_capacity(connections.len());
    for connection in connections.into_iter().filter(|c| due(c, now)) {
        let report = sync_and_note_consent(database, client, connection, now).await;
        match &report.outcome {
            Outcome::Synced { applied, .. } => {
                let count = applied.added + applied.linked + applied.updated + applied.removed;
                tracing::info!(op = "bank_sync", count, "{}", report.summary());
            }
            Outcome::Removed => tracing::warn!(op = "bank_sync", "{}", report.summary()),
            Outcome::RemovedMeanwhile => tracing::info!(op = "bank_sync", "{}", report.summary()),
            Outcome::Failed { reason } => {
                tracing::warn!(op = "bank_sync", reason = %reason, "a bank connection failed to sync");
            }
        }
        reports.push(report);
    }
    Ok(reports)
}

#[cfg(test)]
mod tests;
