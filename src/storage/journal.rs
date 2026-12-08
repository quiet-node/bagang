//! The change journal (ADR-0003): every change is written with its journal entry, in one transaction, inside a batch.

use super::{KeyId, StorageError};
use rusqlite::{Connection, Transaction};

/// A batch identifier. It only grows, and is never reused (ADR-0003 decision 4).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct BatchId(pub(super) i64);

/// Who made a batch (ADR-0023 decision 8).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Actor {
    Agent(KeyId),
    Owner,
    Engine,
}

/// The operation that created a batch. Its name is stored, so a name is never changed once released.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Operation {
    CreateKey,
    RemoveKey,
}

impl Operation {
    /// The name stored in the batch.
    pub(crate) fn name(self) -> &'static str {
        todo!("{self:?}")
    }
}

/// Whether a change is saved, or run and rolled back as a preview (ADR-0025 decision 14).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    Save,
    #[cfg_attr(not(test), expect(dead_code, reason = "called from #13"))]
    Preview,
}

/// A batch about to be written. `now` is passed in by the caller, which read the clock (ADR-0023 decision 30).
#[derive(Clone, Copy, Debug)]
pub(crate) struct NewBatch {
    pub(crate) actor: Actor,
    pub(crate) operation: Operation,
    pub(crate) now: jiff::Timestamp,
}

/// The record a journal entry names. Each kind of record has its own column, a foreign key.
#[derive(Clone, Copy, Debug)]
pub(super) enum Record {
    Key(KeyId),
}

/// The open batch, handed to a change. Its methods make each change together with its journal entry.
pub(crate) struct Journal<'t> {
    pub(super) tx: &'t Transaction<'t>,
    pub(super) batch: BatchId,
    pub(super) now: i64,
    entries: usize,
}

impl Journal<'_> {
    /// The batch being written.
    #[cfg_attr(not(test), expect(dead_code, reason = "called from #29"))]
    pub(crate) fn batch(&self) -> BatchId {
        self.batch
    }

    /// Writes one journal entry. `field` is `None` when the entry holds a whole new record in `new`. A value is JSON, and `None` is no value.
    pub(super) fn record(
        &mut self,
        record: Record,
        field: Option<&str>,
        old: Option<&serde_json::Value>,
        new: Option<&serde_json::Value>,
    ) -> Result<(), StorageError> {
        let _ = (record, field, old, new, &mut self.entries);
        todo!()
    }
}

/// Writes one batch on the write connection, in one immediate transaction. See [`super::Database::write`].
pub(super) fn write_batch<T, E: From<StorageError>>(
    conn: &mut Connection,
    batch: &NewBatch,
    mode: Mode,
    change: impl FnOnce(&mut Journal<'_>) -> Result<T, E>,
) -> Result<(Option<BatchId>, T), E> {
    let _ = (conn, batch, mode, change);
    todo!()
}

#[cfg(test)]
mod tests;
