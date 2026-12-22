//! The bank poll: fetches each connection's update from Plaid and applies it whole (ADR-0013 decisions 3, 8 to 11, and 13).

use crate::plaid::{History, PlaidClient, PlaidError, Skipped};
use crate::scheduler::sources;
use crate::storage::{Applied, ConnectionId, Database, PolledConnection, StorageError};
use jiff::Timestamp;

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
                "added {}, linked {}, updated {}, removed {}, pending replaced {}; skipped {} not in US dollars; kept {} refused and not counted",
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
                    Err(reason) => failed(database, id, reason).await,
                },
            }
        }
        Err(PlaidError::ConnectionGone) => {
            match stored(database.remove_gone_connection(id, now).await) {
                Ok(_) => Outcome::Removed,
                Err(reason) => failed(database, id, reason).await,
            }
        }
        Err(error @ PlaidError::LoginRequired) => {
            let reason = error.to_string();
            match stored(database.record_repair_needed(id, reason.clone(), now).await) {
                Ok(()) => Outcome::Failed { reason },
                Err(reason) => failed(database, id, reason).await,
            }
        }
        Err(error) => failed(database, id, owner_reason(&error)).await,
    };
    Report {
        connection: id,
        outcome,
    }
}

/// Syncs `connection`, then reads its state once unless it is removed by then.
async fn sync_and_note_consent(
    database: &Database,
    client: &PlaidClient,
    connection: PolledConnection,
    now: Timestamp,
) -> Report {
    let (id, provider_item) = (connection.id, connection.provider_item.clone());
    let report = sync(database, client, connection, now).await;
    note_consent(database, client, id, provider_item).await;
    report
}

/// Reads the connection's state once and stores when its consent ends, or clears it when Plaid reports none, so the status can warn the owner before the connection stops (ADR-0013 decision 6). The poll makes this one call per connection, after its sync; a sync run on its own reads nothing. A connection removed by then is not read, whatever its sync returned. A failed read or write, or a time that cannot be read, is logged and changes nothing else: the sync's own result stands.
async fn note_consent(
    database: &Database,
    client: &PlaidClient,
    connection: ConnectionId,
    provider_item: String,
) {
    let token = stored(
        database
            .read(move |reader| reader.connection_token(connection))
            .await,
    );
    let Ok(Some(token)) = token else { return };
    if token.removed {
        return;
    }
    let ends = match client.connection_state(&token.access_token).await {
        Ok(item) => item.consent_expires_at,
        Err(error) => {
            tracing::warn!(op = "bank_sync", reason = %error, "a connection's state could not be read");
            return;
        }
    };
    let Ok(ends) = ends else {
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

/// Records `reason` as the connection's error, and returns the failed outcome.
async fn failed(database: &Database, connection: ConnectionId, reason: String) -> Outcome {
    if let Err(error) = stored(database.record_sync_error(connection, reason.clone()).await) {
        tracing::error!(reason = %error, op = "bank_sync", "a sync error could not be recorded");
    }
    Outcome::Failed { reason }
}

/// Syncs every connection not removed, one after another, and returns a report for each. One connection's failure never stops the others. Fails only when the connections cannot be read.
pub(crate) async fn poll(
    database: &Database,
    client: &PlaidClient,
    now: Timestamp,
) -> Result<Vec<Report>, String> {
    let connections = stored(database.read(|reader| reader.connections_to_poll()).await)?;
    let mut reports = Vec::with_capacity(connections.len());
    for connection in connections {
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
