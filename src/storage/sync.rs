//! Provider connections, transactions, and their links as stored, and one provider update applied whole (ADR-0013 decisions 3, 10, 11 and 13, ADR-0023 decisions 2, 4, 5 and 28).

use super::{BatchId, Database, Reader, Reply, StorageError};
use crate::plaid::Changes;
use crate::secret::Secret;
use jiff::Timestamp;

/// An account's identifier.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize)]
#[serde(transparent)]
pub(crate) struct AccountId(pub(crate) i64);

/// A provider connection's identifier.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize)]
#[serde(transparent)]
pub(crate) struct ConnectionId(pub(crate) i64);

/// A transaction's identifier.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize)]
#[serde(transparent)]
pub(crate) struct TransactionId(pub(crate) i64);

/// A link's identifier.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize)]
#[serde(transparent)]
pub(crate) struct LinkId(pub(crate) i64);

/// A connection the poll fetches: one that is not removed. Its `Debug` prints the token as `[redacted]`.
#[derive(Debug)]
pub(crate) struct PolledConnection {
    pub(crate) id: ConnectionId,
    pub(crate) access_token: Secret,
    /// The stored bookmark, empty before the first fetch.
    pub(crate) cursor: String,
}

/// What applying one update changed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Applied {
    /// The batch of the update, or `None` when it changed nothing.
    pub(crate) batch: Option<BatchId>,
    /// Transactions stored for the first time.
    pub(crate) added: usize,
    /// Transactions held from this connection whose bank facts changed, or that the connection reported again after removing them.
    pub(crate) updated: usize,
    /// Links this connection ended.
    pub(crate) removed: usize,
    /// Posted transactions linked to the pending transaction they replaced.
    pub(crate) replaced_pending: usize,
    /// Transactions not stored because their account is not one of this connection's accounts.
    pub(crate) unknown_account: usize,
}

impl Reader<'_> {
    /// Every connection that is not removed, oldest first.
    pub(crate) fn connections_to_poll(&self) -> Result<Vec<PolledConnection>, StorageError> {
        todo!()
    }
}

impl Database {
    /// Applies one whole update from `connection` in one write transaction: the added, modified and removed transactions, then the links from posted to pending transactions, then the new bookmark and the history status (ADR-0013 decision 3). An update that changes nothing writes no batch, but its bookmark is still saved. Any failure saves nothing, the bookmark included.
    pub(crate) fn apply_changes(
        &self,
        connection: ConnectionId,
        changes: Changes,
        now: Timestamp,
    ) -> Reply<Result<Applied, StorageError>> {
        let _ = (connection, changes, now);
        todo!()
    }

    /// Records `reason` as the connection's current error. It is the engine's own bookkeeping and writes no batch.
    pub(crate) fn record_sync_error(
        &self,
        connection: ConnectionId,
        reason: String,
    ) -> Reply<Result<(), StorageError>> {
        let _ = (connection, reason);
        todo!()
    }

    /// Marks a connection the provider no longer knows as removed and closes its accounts, in one batch with the engine as actor. Its links stay live (ADR-0013 decision 13). A connection already removed changes nothing.
    pub(crate) fn remove_gone_connection(
        &self,
        connection: ConnectionId,
        now: Timestamp,
    ) -> Reply<Result<Option<BatchId>, StorageError>> {
        let _ = (connection, now);
        todo!()
    }
}

#[cfg(test)]
mod tests;
