//! The change journal (ADR-0003): every change is written with its journal entry, in one transaction, inside a batch.

use super::{AccountId, CategoryRequestId, KeyId, StorageError};
use rusqlite::{Connection, Transaction, TransactionBehavior, params};

/// A batch identifier. It only grows, and is never reused (ADR-0003 decision 4).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize)]
#[serde(transparent)]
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
    EditCategories,
    /// The engine's batch in a restore, which carries forward the keys a restore must never make active again (ADR-0017 decision 15).
    Restore,
    CreateAccount,
    CloseAccount,
}

impl Operation {
    /// The name stored in the batch.
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::CreateKey => "create_key",
            Self::RemoveKey => "remove_key",
            Self::EditCategories => "edit_categories",
            Self::Restore => "restore",
            Self::CreateAccount => "create_account",
            Self::CloseAccount => "close_account",
        }
    }
}

/// Whether a change is saved, or run and rolled back as a preview (ADR-0025 decision 14).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    Save,
    Preview,
}

/// A batch about to be written. `now` is passed in by the caller, which read the clock (ADR-0023 decision 30).
#[derive(Clone, Copy, Debug)]
pub(crate) struct NewBatch {
    pub(crate) actor: Actor,
    pub(crate) operation: Operation,
    pub(crate) now: jiff::Timestamp,
}

/// The record a journal entry names. Each kind of record has its own column, a foreign key. History shows it as `{"key": 3}`, `{"category_request": 1}`, or `{"account": 2}`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Record {
    Key(KeyId),
    CategoryRequest(CategoryRequestId),
    Account(AccountId),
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
    #[expect(dead_code, reason = "called from #13")]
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
        let old = old.map(serde_json::Value::to_string);
        let new = new.map(serde_json::Value::to_string);
        match record {
            Record::Key(key) => self.tx.execute(
                "INSERT INTO journal_entries (batch_id, key_id, field, old_value, new_value)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![self.batch.0, key.0, field, old, new],
            )?,
            Record::CategoryRequest(request) => self.tx.execute(
                "INSERT INTO journal_entries (batch_id, category_request_id, field, old_value, new_value)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![self.batch.0, request.0, field, old, new],
            )?,
            Record::Account(account) => self.tx.execute(
                "INSERT INTO journal_entries (batch_id, account_id, field, old_value, new_value)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![self.batch.0, account.0, field, old, new],
            )?,
        };
        self.entries += 1;
        Ok(())
    }
}

/// Writes one batch on the write connection, in one immediate transaction. See [`super::Database::write`].
pub(super) fn write_batch<T, E: From<StorageError>>(
    conn: &mut Connection,
    batch: &NewBatch,
    mode: Mode,
    change: impl FnOnce(&mut Journal<'_>) -> Result<T, E>,
) -> Result<(Option<BatchId>, T), E> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(StorageError::from)?;
    let (actor, agent_key) = match batch.actor {
        Actor::Agent(key) => ("agent", Some(key.0)),
        Actor::Owner => ("owner", None),
        Actor::Engine => ("engine", None),
    };
    let now = batch.now.as_millisecond();
    tx.execute(
        "INSERT INTO batches (created_at, actor, agent_key_id, operation) VALUES (?1, ?2, ?3, ?4)",
        params![now, actor, agent_key, batch.operation.name()],
    )
    .map_err(StorageError::from)?;
    let id = BatchId(tx.last_insert_rowid());
    let mut journal = Journal {
        tx: &tx,
        batch: id,
        now,
        entries: 0,
    };
    let value = change(&mut journal)?;
    if journal.entries == 0 || mode == Mode::Preview {
        // Dropping the transaction rolls it back.
        return Ok((None, value));
    }
    tx.commit().map_err(StorageError::from)?;
    Ok((Some(id), value))
}

#[cfg(test)]
mod tests;
