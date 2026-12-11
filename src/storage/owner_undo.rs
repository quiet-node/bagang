//! The owner's undo of one named owner batch, where the batch's record allows it (ADR-0003 decisions 5 and 8, ADR-0006 decision 9, ADR-0024 decisions 13 and 14, ADR-0025 decision 20).

use super::journal::{BatchId, Journal, Operation, Record};
use super::sync::TransactionId;
use super::undo::Undone;
use super::{AccountId, ImportId, StorageError};
use rusqlite::{OptionalExtension, params};
use serde_json::json;

/// The operations whose owner batches the owner's undo accepts: their records say the owner can undo them (ADR-0006 decision 9, ADR-0024 decisions 13 and 14). Every other batch is refused: a provider sync is never undone, and key creation and removal, restore, account creation, an import, and connecting, repairing, or removing a connection cannot be undone (ADR-0003 decision 8).
const OWNER_UNDOABLE: [Operation; 3] = [
    Operation::ExcludeImport,
    Operation::CloseAccount,
    Operation::MarkDuplicate,
];

/// Why the owner's undo refuses a batch that no record lets the owner undo.
pub(crate) const NOT_AN_OWNER_UNDO: &str = "the owner undoes only a batch that excluded an import, closed an account, or marked a duplicate";

/// Why the owner's undo refuses the batch that applied an approved creation of a category: a category is never removed, and one made by mistake is merged into another (ADR-0003 decision 5, ADR-0009 decision 5).
pub(crate) const CATEGORY_CREATED: &str =
    "a category the owner approved is never removed; merge a category made by mistake into another";

/// One journal entry of a batch the owner's undo accepts: the value it set on one record.
enum Flag {
    /// The batch excluded this import.
    Excluded(ImportId),
    /// The batch closed this account.
    Closed(AccountId),
    /// The batch marked this transaction as a duplicate of `of`.
    Duplicate {
        transaction: TransactionId,
        of: TransactionId,
    },
}

impl Flag {
    /// The record and the field the entry names.
    fn record(&self) -> (Record, &'static str) {
        match self {
            Self::Excluded(import) => (Record::FileImport(*import), "excluded"),
            Self::Closed(account) => (Record::Account(*account), "closed"),
            Self::Duplicate { transaction, .. } => {
                (Record::Transaction(*transaction), "duplicate_of")
            }
        }
    }
}

impl Journal<'_> {
    /// Undoes `target`, an owner batch that excluded an import, closed an account, or marked a duplicate, in this batch (ADR-0003 decision 5). Each record whose newest entry on that field is still the batch's gets its old value back with its journal entry; a record changed since is left as it is and reported. None of these batches removes anything a later record can depend on. An import included again nests the copies of each purchase it reports again, and is refused when a purchase would be counted twice (ADR-0006 decision 13). Any refusal rolls the whole batch back.
    pub(crate) fn owner_undo(&mut self, target: BatchId) -> Result<Undone, StorageError> {
        let found: Option<(String, String, Option<i64>)> = self
            .tx
            .query_row(
                "SELECT actor, operation, undone_by_batch_id FROM batches WHERE id = ?1",
                params![target.0],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        let Some((actor, operation, undone_by)) = found else {
            return Err(StorageError::BatchNotFound(target));
        };
        if actor != "owner" || !OWNER_UNDOABLE.iter().any(|made| made.name() == operation) {
            return Err(StorageError::BatchNotUndoable {
                batch: target,
                reason: NOT_AN_OWNER_UNDO,
            });
        }
        if let Some(by) = undone_by {
            return Err(StorageError::AlreadyUndone {
                batch: target,
                by: BatchId(by),
            });
        }
        let mut undone = Undone::default();
        for flag in self.flags(target)? {
            if self.changed_since(target, &flag)? {
                undone.left.push(flag.record().0);
                continue;
            }
            self.clear(&flag)?;
            if let Flag::Excluded(import) = flag {
                self.nest_again(target, import)?;
            }
            undone.restored = undone
                .restored
                .checked_add(1)
                .ok_or_else(|| StorageError::Internal("a count overflowed".into()))?;
        }
        self.tx.execute(
            "UPDATE batches SET undone_by_batch_id = ?1 WHERE id = ?2",
            params![self.batch.0, target.0],
        )?;
        Ok(undone)
    }

    /// Every journal entry of `batch`, in the order written. Each must set an import's `excluded` or an account's `closed` from false to true, or mark a transaction that was marked as no duplicate.
    fn flags(&self, batch: BatchId) -> Result<Vec<Flag>, StorageError> {
        let mut statement = self.tx.prepare(
            "SELECT file_import_id, account_id, transaction_id, field, old_value, new_value
             FROM journal_entries WHERE batch_id = ?1 ORDER BY id",
        )?;
        let rows = statement.query_map(params![batch.0], |row| {
            Ok((
                row.get::<_, Option<i64>>(0)?,
                row.get::<_, Option<i64>>(1)?,
                row.get::<_, Option<i64>>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, Option<String>>(4)?,
                row.get::<_, Option<String>>(5)?,
            ))
        })?;
        rows.map(|row| {
            let (import, account, transaction, field, old, new) = row?;
            let set = old.as_deref() == Some("false") && new.as_deref() == Some("true");
            let marked = old.is_none().then(|| new.as_deref().and_then(|of| of.parse().ok())).flatten();
            match (import, account, transaction, field.as_deref(), marked) {
                (Some(import), None, None, Some("excluded"), _) if set => {
                    Ok(Flag::Excluded(ImportId(import)))
                }
                (None, Some(account), None, Some("closed"), _) if set => {
                    Ok(Flag::Closed(AccountId(account)))
                }
                (None, None, Some(transaction), Some("duplicate_of"), Some(of)) => {
                    Ok(Flag::Duplicate {
                        transaction: TransactionId(transaction),
                        of: TransactionId(of),
                    })
                }
                _ => Err(StorageError::Internal(
                    "the batch holds a journal entry that excluding an import, closing an account, or marking a duplicate never writes".into(),
                )),
            }
        })
        .collect()
    }

    /// Whether a batch after `target` wrote an entry on the record and field of `flag`. A value changed and changed back since still counts as changed, so a record closed again by a removed connection is never reopened.
    fn changed_since(&self, target: BatchId, flag: &Flag) -> Result<bool, StorageError> {
        let (statement, id) = match flag {
            Flag::Excluded(import) => (
                "SELECT EXISTS (SELECT 1 FROM journal_entries
                     WHERE file_import_id = ?1 AND field = 'excluded' AND batch_id > ?2)",
                import.0,
            ),
            Flag::Closed(account) => (
                "SELECT EXISTS (SELECT 1 FROM journal_entries
                     WHERE account_id = ?1 AND field = 'closed' AND batch_id > ?2)",
                account.0,
            ),
            Flag::Duplicate { transaction, .. } => (
                "SELECT EXISTS (SELECT 1 FROM journal_entries
                     WHERE transaction_id = ?1 AND field = 'duplicate_of' AND batch_id > ?2)",
                transaction.0,
            ),
        };
        Ok(self
            .tx
            .query_row(statement, params![id, target.0], |row| row.get(0))?)
    }

    /// Sets the value back to the one before the batch, false or no duplicate mark, with its journal entry.
    fn clear(&mut self, flag: &Flag) -> Result<(), StorageError> {
        let (record, field) = flag.record();
        match flag {
            Flag::Excluded(import) => {
                self.tx.execute(
                    "UPDATE file_imports SET excluded = 0 WHERE id = ?1",
                    params![import.0],
                )?;
                self.record(record, Some(field), Some(&json!(true)), Some(&json!(false)))
            }
            Flag::Closed(account) => {
                self.tx.execute(
                    "UPDATE accounts SET closed = 0 WHERE id = ?1",
                    params![account.0],
                )?;
                self.record(record, Some(field), Some(&json!(true)), Some(&json!(false)))
            }
            Flag::Duplicate { transaction, of } => {
                self.tx.execute(
                    "UPDATE transactions SET duplicate_of_id = NULL WHERE id = ?1",
                    params![transaction.0],
                )?;
                self.record(record, Some(field), Some(&json!(of.0)), None)
            }
        }
    }
}

#[cfg(test)]
mod tests;
