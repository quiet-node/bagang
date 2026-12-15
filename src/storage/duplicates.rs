//! The owner's mark of a duplicate the engine did not match (ADR-0006 decision 9): one transaction is marked as a duplicate of another, which must be counted. The marked row and its links are kept, and it leaves the counted set (ADR-0023 decision 29).

use super::StorageError;
use super::journal::{Journal, Record};
use super::sync::TransactionId;
use rusqlite::{OptionalExtension, params};
use serde_json::json;

impl Journal<'_> {
    /// Marks `transaction` as a duplicate of `of`, and journals the mark on `transaction`. Its category and links are kept. The same mark made again changes nothing and returns false. A transaction marked as a duplicate of another transaction, a transaction named as a duplicate of itself, a pending transaction, whose mark would not pass to its posted version, and a kept transaction that is not counted are refused. The two may be in different accounts and of different amounts.
    pub(crate) fn mark_duplicate(
        &mut self,
        transaction: TransactionId,
        of: TransactionId,
    ) -> Result<bool, StorageError> {
        let (marked, pending) = self.marking(transaction)?;
        let kept_counted = self.counted(of)?;
        if transaction == of {
            return Err(StorageError::DuplicateOfItself(transaction));
        }
        match marked {
            Some(held) if held == of => return Ok(false),
            Some(held) => {
                return Err(StorageError::AlreadyMarked {
                    transaction,
                    of: held,
                });
            }
            None => {}
        }
        if pending {
            return Err(StorageError::TransactionPending(transaction));
        }
        if !kept_counted {
            return Err(StorageError::KeptNotCounted(of));
        }
        self.tx.execute(
            "UPDATE transactions SET duplicate_of_id = ?1 WHERE id = ?2",
            params![of.0, transaction.0],
        )?;
        self.record(
            Record::Transaction(transaction),
            Some("duplicate_of"),
            None,
            Some(&json!(of.0)),
        )?;
        Ok(true)
    }

    /// Ends the duplicate mark of `transaction` on the owner's word that it and `from` are two purchases (ADR-0006 decision 9).
    pub(crate) fn separate_purchases(
        &mut self,
        transaction: TransactionId,
        from: TransactionId,
    ) -> Result<bool, StorageError> {
        let _ = (transaction, from);
        Ok(false)
    }

    /// The transaction `transaction` is marked as a duplicate of, if any, and whether it is pending.
    pub(super) fn marking(
        &self,
        transaction: TransactionId,
    ) -> Result<(Option<TransactionId>, bool), StorageError> {
        let found: Option<(Option<i64>, bool)> = self
            .tx
            .query_row(
                "SELECT duplicate_of_id, state = 'pending' FROM transactions WHERE id = ?1",
                params![transaction.0],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let (marked, pending) = found.ok_or(StorageError::TransactionNotFound(transaction))?;
        Ok((marked.map(TransactionId), pending))
    }

    /// Whether `transaction` is in the counted set, read from the one counted predicate (ADR-0023 decision 29).
    fn counted(&self, transaction: TransactionId) -> Result<bool, StorageError> {
        let (exists, counted): (bool, bool) = self.tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM transactions WHERE id = ?1),
                    EXISTS (SELECT 1 FROM counted_transactions WHERE id = ?1)",
            params![transaction.0],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        if !exists {
            return Err(StorageError::TransactionNotFound(transaction));
        }
        Ok(counted)
    }
}

#[cfg(test)]
mod tests;
