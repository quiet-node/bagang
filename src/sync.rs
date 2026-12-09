//! The bank poll: fetches each connection's update from Plaid and applies it whole (ADR-0013 decisions 3, 8 to 11, and 13).

use crate::plaid::{History, PlaidClient, Skipped};
use crate::storage::{Applied, ConnectionId, Database, PolledConnection};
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
    /// The sync failed and is tried again at the next poll. The reason names no secret.
    Failed { reason: String },
}

impl Report {
    /// Whether this sync failed.
    pub(crate) fn failed(&self) -> bool {
        matches!(self.outcome, Outcome::Failed { .. })
    }

    /// The report in words, holding numbers and the connection's identifier only.
    pub(crate) fn summary(&self) -> String {
        todo!()
    }
}

/// Syncs `connection` at `now`: fetches every page after its stored bookmark and applies them together. A failure partway drops the pages fetched, records the error on the connection, and the next poll starts again from the stored bookmark.
pub(crate) async fn sync(
    database: &Database,
    client: &PlaidClient,
    connection: PolledConnection,
    now: Timestamp,
) -> Report {
    let _ = (database, client, connection, now);
    todo!()
}

/// Syncs every connection not removed, one after another, and returns a report for each. One connection's failure never stops the others.
pub(crate) async fn poll(database: &Database, client: &PlaidClient, now: Timestamp) -> Vec<Report> {
    let _ = (database, client, now);
    todo!()
}

#[cfg(test)]
mod tests;
