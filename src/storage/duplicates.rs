//! The owner's mark of a duplicate the engine did not match (ADR-0006 decision 9): one transaction is marked as a duplicate of another, which must be counted. The marked row and its links are kept, and it leaves the counted set (ADR-0023 decision 29). The owner's separation ends a mark that bank link moves made after it lead to another transaction, on the owner's word that the two are separate purchases.

use super::StorageError;
use super::journal::{BatchId, Journal, Operation, Record};
use super::sync::TransactionId;
use rusqlite::{OptionalExtension, params};
use serde_json::json;

impl Journal<'_> {
    /// Marks `transaction` as a duplicate of `of`, and journals the mark on `transaction`. Its category and links are kept. The same mark made again changes nothing and returns false. A transaction marked as a duplicate of another transaction, a transaction named as a duplicate of itself, a pending transaction, whose mark would not pass to its posted version, and a kept transaction that is not counted are refused. The two may be in different accounts and of different amounts.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "called by tests only until #371 removes the duplicate mark from storage"
        )
    )]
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

    /// Ends the duplicate mark of `transaction`, and journals it on `transaction`, on the owner's word that it and `from` are two purchases (ADR-0006 decision 9). `from` is the transaction that bank link moves made after the mark lead to from the kept transaction, which the refusal of the owner's undo of the mark names with [`super::CountedTwice::Moved`], or the kept transaction itself while no link moved, as after the owner's undo of a separation, when the mark's own batch has changed since and only a separation ends the mark again. Any other `from`, or a later mark on the path, is refused: the owner undoes that mark first. It is refused with [`StorageError::SeparationWouldCountTwice`] while `transaction`, counted again, would count its purchase, or the purchase of the kept transaction, more often than the live source that reports the most of its copies. A transaction marked as a duplicate of none changes nothing and returns false. No command calls this since the upgrade step that ends every mark, and the owner undo command refuses a separation made before it. The undo that the tests of this code still reach marks `transaction` again as a duplicate of the kept transaction, and is refused while that transaction is not counted, as a new mark is, as it is after the link moves the separation answers until a live source links it again: the owner's way back is then a new mark of `transaction` onto `from`.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "called by tests only until #371 removes the duplicate mark from storage"
        )
    )]
    pub(crate) fn separate_purchases(
        &mut self,
        transaction: TransactionId,
        from: TransactionId,
    ) -> Result<bool, StorageError> {
        let (marked, _) = self.marking(transaction)?;
        self.marking(from)?;
        let Some(of) = marked else {
            return Ok(false);
        };
        let mark = self.mark_batch(transaction)?;
        let (kept, moves_only) = self.leads_to_now(mark, transaction, of)?;
        if !moves_only || kept != from {
            return Err(StorageError::NotSeparable { transaction, from });
        }
        self.tx.execute(
            "UPDATE transactions SET duplicate_of_id = NULL WHERE id = ?1",
            params![transaction.0],
        )?;
        self.record(
            Record::Transaction(transaction),
            Some("duplicate_of"),
            Some(&json!(of.0)),
            None,
        )?;
        if let Some((transactions, cause)) = self.counted_too_often(transaction, of)? {
            return Err(StorageError::SeparationWouldCountTwice {
                transaction,
                from,
                transactions,
                cause,
            });
        }
        Ok(true)
    }

    /// The owner batch that marked `transaction`, which is marked now: its newest mark. The owner's undo of a separation marks it again onto the transaction that mark kept, so the bank link moves made after that mark still lead the way.
    fn mark_batch(&self, transaction: TransactionId) -> Result<BatchId, StorageError> {
        self.tx
            .query_row(
                "SELECT journal_entries.batch_id FROM journal_entries
                 JOIN batches ON batches.id = journal_entries.batch_id
                 WHERE journal_entries.transaction_id = ?1 AND journal_entries.field = 'duplicate_of'
                     AND batches.operation = ?2
                 ORDER BY journal_entries.id DESC
                 LIMIT 1",
                params![transaction.0, Operation::MarkDuplicate.name()],
                |row| row.get(0).map(BatchId),
            )
            .optional()?
            .ok_or_else(|| StorageError::Internal("a marked transaction has no mark".into()))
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
    pub(super) fn counted(&self, transaction: TransactionId) -> Result<bool, StorageError> {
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
