//! The change journal (ADR-0003): every change is written with its journal entry, in one transaction, inside a batch.

use super::rules::RuleId;
use super::sync::{ConnectionId, LinkId, RefusalId, TransactionId};
use super::{AccountId, CategoryId, CategoryRequestId, ImportId, KeyId, StorageError};
use rusqlite::{Connection, Transaction, TransactionBehavior, params};
use std::collections::BTreeSet;

/// A batch identifier. It only grows, and is never reused (ADR-0003 decision 4).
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
pub(crate) struct BatchId(pub(crate) i64);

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
    /// The engine's batch that applies one update from the provider (ADR-0013 decision 3). It is never undone (ADR-0003 decision 8).
    ProviderSync,
    /// An agent's classify (ADR-0004 decisions 3 and 10).
    Classify,
    /// The owner's batch that stores one file import (ADR-0024 decision 6).
    ImportFile,
    /// The owner's batch that stores a new bank connection and its accounts (ADR-0013 decision 5). It is never undone (ADR-0013 decision 13).
    ConnectBank,
    /// The owner's batch that excludes one file import (ADR-0024 decision 14). The owner undo command undoes it (#35).
    ExcludeImport,
    /// The owner's batch that records a finished repair of a connection in Plaid's update mode (ADR-0013 decision 6). It is never undone (ADR-0013 decision 13).
    RepairConnection,
    /// The owner's batch that marks a connection removed and closes its accounts (ADR-0013 decision 13). It is never undone.
    RemoveConnection,
    /// An agent's undo of one named batch (ADR-0003 decisions 5 and 8).
    Undo,
    /// The owner's batch that applies an approved category request (ADR-0009 decision 5). Only an owner command undoes it.
    ApproveCategoryRequest,
    /// The owner's batch that declines a category request (ADR-0009 decision 5).
    DeclineCategoryRequest,
    /// An agent's correction of a category already set (ADR-0004 decisions 4 and 11).
    Correct,
    /// The owner's batch that marks one transaction as a duplicate of another. No command makes one since the upgrade step that ends every mark, and the owner undo command refuses it (ADR-0006 decision 9).
    MarkDuplicate,
    /// The owner's batch that ends a duplicate mark on the owner's word that the marked transaction and the transaction the mark leads to through bank link moves are two purchases. No command makes one since the upgrade step that ends every mark, and the owner undo command refuses it (ADR-0006 decision 9).
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "called by tests only until #371 removes the duplicate mark from storage"
        )
    )]
    SeparatePurchases,
    /// The owner's batch that says which stored account a bank's account belongs to (issue #329). The same command with the earlier account changes it back; no undo does.
    CorrectAccount,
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
            Self::ProviderSync => "provider_sync",
            Self::Classify => "classify",
            Self::ImportFile => "import_file",
            Self::ConnectBank => "connect_bank",
            Self::ExcludeImport => "exclude_import",
            Self::RepairConnection => "repair_connection",
            Self::RemoveConnection => "remove_connection",
            Self::Undo => "undo",
            Self::ApproveCategoryRequest => "approve_category_request",
            Self::DeclineCategoryRequest => "decline_category_request",
            Self::Correct => "correct",
            Self::MarkDuplicate => "mark_duplicate",
            Self::SeparatePurchases => "separate_purchases",
            Self::CorrectAccount => "correct_account",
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

/// The record a journal entry names. Each kind of record has its own column, a foreign key. History shows it as `{"key": 3}`, `{"category_request": 1}`, `{"account": 2}`, `{"rule": 4}`, `{"category": 5}`, or `{"refused_transaction": 6}`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Record {
    Key(KeyId),
    CategoryRequest(CategoryRequestId),
    Account(AccountId),
    ProviderConnection(ConnectionId),
    Transaction(TransactionId),
    TransactionLink(LinkId),
    Rule(RuleId),
    FileImport(ImportId),
    Category(CategoryId),
    RefusedTransaction(RefusalId),
}

impl Record {
    /// The statement that writes an entry naming this kind of record, and the record's identifier.
    fn insert(self) -> (&'static str, i64) {
        match self {
            Self::Key(key) => (
                "INSERT INTO journal_entries (batch_id, key_id, field, old_value, new_value)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                key.0,
            ),
            Self::CategoryRequest(request) => (
                "INSERT INTO journal_entries (batch_id, category_request_id, field, old_value, new_value)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                request.0,
            ),
            Self::Account(account) => (
                "INSERT INTO journal_entries (batch_id, account_id, field, old_value, new_value)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                account.0,
            ),
            Self::ProviderConnection(connection) => (
                "INSERT INTO journal_entries (batch_id, provider_connection_id, field, old_value, new_value)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                connection.0,
            ),
            Self::Transaction(transaction) => (
                "INSERT INTO journal_entries (batch_id, transaction_id, field, old_value, new_value)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                transaction.0,
            ),
            Self::TransactionLink(link) => (
                "INSERT INTO journal_entries (batch_id, transaction_link_id, field, old_value, new_value)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                link.0,
            ),
            Self::Rule(rule) => (
                "INSERT INTO journal_entries (batch_id, rule_id, field, old_value, new_value)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                rule.0,
            ),
            Self::FileImport(import) => (
                "INSERT INTO journal_entries (batch_id, file_import_id, field, old_value, new_value)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                import.0,
            ),
            Self::Category(category) => (
                "INSERT INTO journal_entries (batch_id, category_id, field, old_value, new_value)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                category.0,
            ),
            Self::RefusedTransaction(refusal) => (
                "INSERT INTO journal_entries (batch_id, refused_transaction_id, field, old_value, new_value)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                refusal.0,
            ),
        }
    }
}

/// The open batch, handed to a change. Its methods make each change together with its journal entry.
pub(crate) struct Journal<'t> {
    pub(super) tx: &'t Transaction<'t>,
    pub(super) batch: BatchId,
    pub(super) now: i64,
    entries: usize,
    settled: bool,
    /// While a correction says the syncs again, the connections that were removed by then; `None` in every other batch, where the stored records tell. No category is carried while it is set: a correction gives each one at its end.
    pub(super) removed_then: Option<BTreeSet<ConnectionId>>,
    /// While a correction says a sync again, the provider accounts that the accounts of its connection named then, as a JSON list; `None` in every other batch, where the accounts tell. A feed is live when it is one of them.
    pub(super) live_then: Option<String>,
    /// The identifiers that the update being applied, or said again by a correction, withdraws; empty in every other batch.
    pub(super) withdrawn: BTreeSet<String>,
}

impl Journal<'_> {
    /// The batch being written.
    pub(crate) fn batch(&self) -> BatchId {
        self.batch
    }

    /// Saves this batch even when it writes no journal entry: an undo that found nothing left to change has still undone its target (ADR-0003 decision 5).
    pub(super) fn settle(&mut self) {
        self.settled = true;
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
        let (statement, id) = record.insert();
        self.tx
            .execute(statement, params![self.batch.0, id, field, old, new])?;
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
    let mut journal = open_batch(&tx, batch)?;
    let value = change(&mut journal)?;
    if (journal.entries == 0 && !journal.settled) || mode == Mode::Preview {
        // Dropping the transaction rolls it back.
        return Ok((None, value));
    }
    let id = journal.batch;
    #[cfg(test)]
    assert_counted_once(&tx)?;
    tx.commit().map_err(StorageError::from)?;
    Ok((Some(id), value))
}

/// Writes one batch as [`write_batch`] does, then `keep`, the engine's own bookkeeping, which is no change to the owner's records and has no journal entry, in the same transaction.
///
/// A change that writes no journal entry leaves no batch, but `keep` is still saved. An error from either rolls back both.
pub(super) fn write_batch_keeping<T, E: From<StorageError>>(
    conn: &mut Connection,
    batch: &NewBatch,
    change: impl FnOnce(&mut Journal<'_>) -> Result<T, E>,
    keep: impl FnOnce(&Transaction<'_>) -> Result<(), E>,
) -> Result<(Option<BatchId>, T), E> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(StorageError::from)?;
    tx.execute_batch("SAVEPOINT batch")
        .map_err(StorageError::from)?;
    let mut journal = open_batch(&tx, batch)?;
    let value = change(&mut journal)?;
    let id = if journal.entries == 0 {
        tx.execute_batch("ROLLBACK TO batch; RELEASE batch")
            .map_err(StorageError::from)?;
        None
    } else {
        tx.execute_batch("RELEASE batch")
            .map_err(StorageError::from)?;
        Some(journal.batch)
    };
    keep(&tx)?;
    #[cfg(test)]
    assert_counted_once(&tx)?;
    tx.commit().map_err(StorageError::from)?;
    Ok((id, value))
}

/// In test builds, before a write commits, a debug assertion that no purchase is counted more often than the live source that reports the most of its copies reports it (ADR-0006 decisions 6 and 11), by [`super::owner_undo::COUNTED_BEYOND_REPORTED`] over every counted transaction. A schema of an older release, written by an upgrade test before the counted view exists, has nothing to check.
#[cfg(test)]
fn assert_counted_once(tx: &Transaction<'_>) -> Result<(), StorageError> {
    let current: bool = tx.query_row(
        "SELECT count(*) = 2 FROM sqlite_schema
         WHERE type = 'view' AND name IN ('counted_transactions', 'live_transaction_links')",
        [],
        |row| row.get(0),
    )?;
    if !current {
        return Ok(());
    }
    let counted: String = tx.query_row(
        "SELECT json_group_array(id) FROM counted_transactions",
        [],
        |row| row.get(0),
    )?;
    let mut statement = tx.prepare(super::owner_undo::COUNTED_BEYOND_REPORTED)?;
    let beyond: Vec<i64> = statement
        .query_map([counted], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    debug_assert!(
        beyond.is_empty(),
        "the write counts {beyond:?} more often than a live source reports them"
    );
    Ok(())
}

/// Writes the batch row in `tx` and returns the open batch.
fn open_batch<'t>(tx: &'t Transaction<'t>, batch: &NewBatch) -> Result<Journal<'t>, StorageError> {
    let (actor, agent_key) = match batch.actor {
        Actor::Agent(key) => ("agent", Some(key.0)),
        Actor::Owner => ("owner", None),
        Actor::Engine => ("engine", None),
    };
    let now = batch.now.as_millisecond();
    tx.execute(
        "INSERT INTO batches (created_at, actor, agent_key_id, operation) VALUES (?1, ?2, ?3, ?4)",
        params![now, actor, agent_key, batch.operation.name()],
    )?;
    Ok(Journal {
        tx,
        batch: BatchId(tx.last_insert_rowid()),
        now,
        entries: 0,
        settled: false,
        removed_then: None,
        live_then: None,
        withdrawn: BTreeSet::new(),
    })
}

#[cfg(test)]
mod tests;
