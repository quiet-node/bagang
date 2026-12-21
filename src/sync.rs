//! The bank poll: fetches each connection's update from Plaid and applies it whole (ADR-0013 decisions 3, 8 to 11, and 13).

use crate::plaid::{History, PlaidClient, PlaidError, Skipped};
use crate::scheduler::sources;
use crate::storage::{Applied, ConnectionId, Database, Job, PolledConnection, RETRY, StorageError};
use jiff::{SignedDuration, Timestamp};

/// What one connection's sync did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Report {
    pub(crate) connection: ConnectionId,
    pub(crate) outcome: Outcome,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    /// The update was applied.
    Synced {
        applied: Applied,
        /// Transactions the client skipped: not in US dollars, or unreadable.
        skipped: Skipped,
        history: History,
    },
    /// The provider no longer knows the connection, so it is marked removed (ADR-0013 decision 13).
    Removed,
    /// The owner removed the connection while its update was fetched, so nothing was saved.
    RemovedMeanwhile,
    /// The sync failed and is tried again at the next poll. The reason names no secret.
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
                "added {}, linked {}, updated {}, removed {}, pending replaced {}; skipped {} not in US dollars, {} for an unknown account, {} unreadable",
                applied.added,
                applied.linked,
                applied.updated,
                applied.removed,
                applied.replaced_pending,
                skipped.not_usd,
                applied.unknown_account,
                skipped.unreadable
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

/// Syncs `connection` at `now`: fetches every page after its stored bookmark and applies them together. A failure partway drops the pages fetched, records the error on the connection, and the next poll starts again from the stored bookmark. A fetch that Plaid refuses because the owner must sign in again also records that the connection needs repair (ADR-0013 decision 6).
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
        ..
    } = connection;
    let outcome = match client.fetch_changes(&access_token, &cursor).await {
        Ok(changes) => {
            let (skipped, history) = (changes.skipped, changes.history);
            let applied = database
                .apply_changes(id, provider_item, cursor, changes, now)
                .await;
            match applied {
                Ok(Err(StorageError::ConnectionRemoved)) => Outcome::RemovedMeanwhile,
                reply => match stored(reply) {
                    Ok(applied) => Outcome::Synced {
                        applied,
                        skipped,
                        history,
                    },
                    Err(reason) => failed(database, id, reason, now).await,
                },
            }
        }
        Err(PlaidError::ConnectionGone) => {
            match stored(database.remove_gone_connection(id, now).await) {
                Ok(_) => Outcome::Removed,
                Err(reason) => failed(database, id, reason, now).await,
            }
        }
        Err(error @ PlaidError::LoginRequired) => {
            let reason = error.to_string();
            match stored(database.record_repair_needed(id, reason.clone(), now).await) {
                Ok(()) => Outcome::Failed { reason },
                Err(reason) => failed(database, id, reason, now).await,
            }
        }
        Err(error) => failed(database, id, owner_reason(&error), now).await,
    };
    Report {
        connection: id,
        outcome,
    }
}

/// The words the owner reads as a connection's error. Two Plaid codes name a step at the bank that update mode does not do, so they get an instruction and set no repair. Any other failure keeps its own text, which names no bank text.
fn owner_reason(error: &PlaidError) -> String {
    match error {
        PlaidError::Refused {
            code: Some(code), ..
        } => match code.as_str() {
            "ITEM_LOCKED" => "the bank locked the connection: unlock it at your bank".to_owned(),
            "INSUFFICIENT_CREDENTIALS" => {
                "the bank asks for more sign-in details: connect the bank again".to_owned()
            }
            _ => error.to_string(),
        },
        _ => error.to_string(),
    }
}

/// The result of a storage call, with a failure in words that name no secret and its sources logged.
fn stored<T>(
    reply: Result<Result<T, StorageError>, tokio::sync::oneshot::error::RecvError>,
) -> Result<T, String> {
    let error: Box<dyn std::error::Error> = match reply {
        Ok(Ok(value)) => return Ok(value),
        Ok(Err(error)) => Box::new(error),
        Err(error) => Box::new(error),
    };
    tracing::error!(reason = %sources(error.as_ref()), op = "bank_sync", "a sync could not be saved");
    Err(error.to_string())
}

/// Records `reason` as the connection's error and `now` as when its sync failed, and returns the failed outcome.
async fn failed(
    database: &Database,
    connection: ConnectionId,
    reason: String,
    now: Timestamp,
) -> Outcome {
    if let Err(error) = stored(
        database
            .record_sync_error(connection, reason.clone(), now)
            .await,
    ) {
        tracing::error!(reason = %error, op = "bank_sync", "a sync error could not be recorded");
    }
    Outcome::Failed { reason }
}

/// `duration` in milliseconds.
fn millis(duration: SignedDuration) -> i64 {
    i64::try_from(duration.as_millis()).unwrap_or(i64::MAX)
}

/// When `connection` is next synced, in milliseconds (ADR-0013 decision 8), or `None` while it waits for the owner's repair. A connection whose last sync failed is due 15 minutes after that failure (a repair clears the failure, so a failure is always later than any repair), or at once when that failure lies in the future because the clock was set back or was stored before its time was kept. Otherwise it is due at once when it never synced, when the owner repaired it after its last sync, or when its last success lies in the future because the clock was set back; and else when its last success is as old as the poll's period.
fn due_at(connection: &PolledConnection, now: i64) -> Option<i64> {
    if connection.repair_needed {
        return None;
    }
    if connection.failing {
        return Some(match connection.poll_failed_at {
            Some(failed) if failed <= now => failed.saturating_add(millis(RETRY)),
            _ => i64::MIN,
        });
    }
    let Some(ok) = connection.last_ok_at else {
        return Some(i64::MIN);
    };
    if connection.repaired_at.is_some_and(|repaired| repaired > ok) || ok > now {
        return Some(i64::MIN);
    }
    Some(ok.saturating_add(millis(Job::BankPoll.every())))
}

/// Whether `connection` is synced at `now`: [`due_at`] has come.
fn due(connection: &PolledConnection, now: Timestamp) -> bool {
    let now = now.as_millisecond();
    due_at(connection, now).is_some_and(|at| at <= now)
}

/// How long after a poll at `now` that returned `reports` the bank poll runs again: when the first connection is due, no later than the poll's period and no sooner than at once. A connection that failed in this poll is due again 15 minutes later. Falls back to the poll's period when the connections cannot be read.
pub(crate) async fn next_poll_in(
    database: &Database,
    now: Timestamp,
    reports: &[Report],
) -> SignedDuration {
    let period = Job::BankPoll.every();
    let Ok(connections) = stored(database.read(|reader| reader.connections_to_poll()).await) else {
        return period;
    };
    let now = now.as_millisecond();
    let next = connections
        .iter()
        .filter_map(|connection| {
            let failed_now = reports
                .iter()
                .any(|report| report.connection == connection.id && report.failed());
            if failed_now {
                Some(now.saturating_add(millis(RETRY)))
            } else {
                due_at(connection, now)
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
        let report = sync(database, client, connection, now).await;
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
