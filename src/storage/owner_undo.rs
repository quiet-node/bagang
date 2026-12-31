//! The owner's undo of one named owner batch, where the batch's record allows it (ADR-0003 decisions 5 and 8, ADR-0006 decision 9, ADR-0009 decision 5, ADR-0024 decisions 13 and 14, ADR-0025 decision 20).

use super::categories::fold;
use super::category_requests::MERGED;
use super::journal::{BatchId, Journal, Operation, Record};
use super::sync::{Settled, TransactionId};
use super::undo::{Change, Undone, change, one_more};
use super::{AccountId, CategoryId, CountedTwice, ImportId, StorageError};
use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};
use std::collections::BTreeSet;

/// The operations whose owner batches the owner's undo accepts: their records say the owner can undo them (ADR-0009 decision 5, ADR-0024 decisions 13 and 14). Every other batch is refused: a provider sync is never undone, and key creation and removal, restore, account creation, an import, and connecting, repairing, or removing a connection cannot be undone (ADR-0003 decision 8).
const OWNER_UNDOABLE: [Operation; 3] = [
    Operation::ExcludeImport,
    Operation::CloseAccount,
    Operation::ApproveCategoryRequest,
];

/// Why the owner's undo refuses a batch that no record lets the owner undo.
pub(crate) const NOT_AN_OWNER_UNDO: &str = "the owner undoes only a batch that excluded an import, closed an account, or applied an approved category change";

/// Why the close of an account is not undone once the bank connection that fed the account is gone.
const FEED_LOST: &str = "it closed an account that gets no purchases now, because its bank was removed or a correction moved the bank's account away from it; its posted purchases stay counted while it is closed, and in this version totals can be wrong after the same bank is connected again";

/// Why the owner's undo refuses a correction of the stored account a bank's account belongs to: the same command gives the earlier account back (issue #329).
pub(crate) const ACCOUNT_CORRECTED: &str = "a correction of a bank account is changed back with the command that made it: run bagang bank accounts <connection> again and choose the earlier account";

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
    /// The batch ended this transaction's mark as a duplicate of `of`, on the owner's word that it is a separate purchase.
    Separated {
        transaction: TransactionId,
        of: TransactionId,
    },
}

/// The counted copies of each purchase of the transactions in the JSON array `?1`, the counted transactions of its account, amount and posted date, when more of them are counted than the live source that reports the most of them reports (ADR-0006 decisions 6 and 11). A source is one feed or one file import, and reports, in that group, the distinct counted copies it reaches: the counted rows it links live, plus the counted transaction a row it links live is marked as a duplicate of, when that transaction is in the group. The marked rows count only where the links of the copies themselves fall short. Since `duplicate_of_id` has no index, they are found in one that SQLite makes for the statement, in one pass over the transactions; every other step reads a stored index, and the copies are found once.
pub(super) const COUNTED_BEYOND_REPORTED: &str = "WITH purchases AS (
         SELECT DISTINCT account_id, amount, posted_date FROM transactions
         WHERE id IN (SELECT value FROM json_each(?1))
     ),
     copies AS MATERIALIZED (
         SELECT copies.id, copies.account_id, copies.amount, copies.posted_date
         FROM purchases JOIN counted_transactions AS copies
             ON copies.account_id = purchases.account_id AND copies.amount = purchases.amount
                 AND copies.posted_date = purchases.posted_date
     ),
     counted AS (
         SELECT account_id, amount, posted_date, count(*) AS copies FROM copies
         GROUP BY account_id, amount, posted_date
     ),
     linked AS MATERIALIZED (
         SELECT DISTINCT links.provider_connection_id AS connection_id, links.provider_account, links.file_import_id AS import_id,
             copies.id, copies.account_id, copies.amount, copies.posted_date
         FROM copies CROSS JOIN live_transaction_links AS links ON links.transaction_id = copies.id
     ),
     linked_most AS (
         SELECT account_id, amount, posted_date, max(copies) AS copies FROM (
             SELECT account_id, amount, posted_date, count(*) AS copies FROM linked
             GROUP BY account_id, amount, posted_date, connection_id, provider_account, import_id
         )
         GROUP BY account_id, amount, posted_date
     ),
     short AS MATERIALIZED (
         SELECT copies.* FROM copies
         JOIN counted USING (account_id, amount, posted_date)
         JOIN linked_most USING (account_id, amount, posted_date)
         WHERE counted.copies > linked_most.copies
     ),
     reached AS (
         SELECT linked.* FROM linked JOIN short USING (id)
         UNION
         SELECT links.provider_connection_id, links.provider_account, links.file_import_id,
             short.id, short.account_id, short.amount, short.posted_date
         FROM short CROSS JOIN transactions AS marked ON marked.duplicate_of_id = short.id
         CROSS JOIN live_transaction_links AS links ON links.transaction_id = marked.id
     ),
     most AS (
         SELECT account_id, amount, posted_date, max(copies) AS copies FROM (
             SELECT account_id, amount, posted_date, count(*) AS copies FROM reached
             GROUP BY account_id, amount, posted_date, connection_id, provider_account, import_id
         )
         GROUP BY account_id, amount, posted_date
     )
     SELECT short.id FROM short
     JOIN counted USING (account_id, amount, posted_date)
     JOIN most USING (account_id, amount, posted_date)
     WHERE counted.copies > most.copies
     ORDER BY short.id";

/// One change to a category that the batch applying an approved request made.
enum Applied {
    /// The category was renamed from `old` to `new`.
    Renamed {
        category: CategoryId,
        old: String,
        new: String,
    },
    /// The category's kind changed from `old` to `new`, as stored.
    Kind {
        category: CategoryId,
        old: String,
        new: String,
    },
    /// The category was merged into `into`.
    Merged {
        category: CategoryId,
        into: CategoryId,
    },
}

impl Applied {
    /// The category and the field the entry names.
    fn record(&self) -> (CategoryId, &'static str) {
        match self {
            Self::Renamed { category, .. } => (*category, "name"),
            Self::Kind { category, .. } => (*category, "kind"),
            Self::Merged { category, .. } => (*category, MERGED),
        }
    }
}

impl Flag {
    /// The record and the field the entry names.
    fn record(&self) -> (Record, &'static str) {
        match self {
            Self::Excluded(import) => (Record::FileImport(*import), "excluded"),
            Self::Closed(account) => (Record::Account(*account), "closed"),
            Self::Duplicate { transaction, .. } | Self::Separated { transaction, .. } => {
                (Record::Transaction(*transaction), "duplicate_of")
            }
        }
    }
}

impl Journal<'_> {
    /// Undoes `target`, an owner batch of one of the operations [`OWNER_UNDOABLE`] names, in this batch, as [`Self::undo_accepted`] says. A batch that marked a duplicate or separated two purchases before the upgrade that ended every mark is refused: its undo would set or end a mark, and no transaction carries one (ADR-0006 decision 9).
    pub(crate) fn owner_undo(&mut self, target: BatchId) -> Result<Undone, StorageError> {
        self.undo_accepted(target, &OWNER_UNDOABLE)
    }

    /// Undoes `target` as [`Self::owner_undo`] does, and a duplicate mark or a separation too, for the tests of the storage code that #371 removes last.
    #[cfg(test)]
    pub(super) fn owner_undo_with_marks(
        &mut self,
        target: BatchId,
    ) -> Result<Undone, StorageError> {
        let marks = [Operation::MarkDuplicate, Operation::SeparatePurchases];
        self.undo_accepted(target, &[&OWNER_UNDOABLE[..], &marks[..]].concat())
    }

    /// Undoes `target`, an owner batch of one of the operations `accepted`, in this batch (ADR-0003 decision 5). Each record whose newest entry on that field is still the batch's gets its old value back with its journal entry; a record changed since is left as it is and reported. None of these batches removes anything a later record can depend on. An import included again nests the copies of each purchase it reports again, and is refused when a purchase would be counted twice (ADR-0006 decision 13); so is a duplicate mark whose kept transaction was marked since, or lost its live link to a provider link that moved to another transaction since, or whose marked transaction, counted again, would count its purchase more often than the live source that reports the most of its copies. A separation undone marks its transaction again, which counts no purchase more often, and is refused while the transaction that mark keeps is not counted, as a new mark is (ADR-0006 decision 9). An approved change is undone as [`Journal::undo_approval`] says. Any refusal rolls the whole batch back.
    fn undo_accepted(
        &mut self,
        target: BatchId,
        accepted: &[Operation],
    ) -> Result<Undone, StorageError> {
        let (actor, operation, undone_by) = self.batch_to_undo(target)?;
        if actor != "owner" || !accepted.iter().any(|made| made.name() == operation) {
            return Err(StorageError::BatchNotUndoable {
                batch: target,
                reason: if operation == Operation::CorrectAccount.name() {
                    ACCOUNT_CORRECTED
                } else {
                    NOT_AN_OWNER_UNDO
                },
            });
        }
        if let Some(by) = undone_by {
            return Err(StorageError::AlreadyUndone {
                batch: target,
                by: BatchId(by),
            });
        }
        let undone = if operation == Operation::ApproveCategoryRequest.name() {
            self.undo_approval(target)?
        } else {
            self.undo_flags(target)?
        };
        self.tx.execute(
            "UPDATE batches SET undone_by_batch_id = ?1 WHERE id = ?2",
            params![self.batch.0, target.0],
        )?;
        Ok(undone)
    }

    /// Undoes `target`, a batch that excluded an import, closed an account, marked a duplicate, or separated two purchases. The undo of a separation is refused while the transaction its mark keeps is not counted: the mark would keep a purchase nothing counts, such as two transactions each marked as a duplicate of the other. The undo of an exclusion also gives back what the exclusion changed on the purchases the import reports: their links first, then, once each purchase is settled, their categories (ADR-0006 decision 17).
    fn undo_flags(&mut self, target: BatchId) -> Result<Undone, StorageError> {
        let mut undone = Undone::default();
        for flag in self.flags(target)? {
            if self.changed_since(target, &flag)? {
                undone.left.push(flag.record().0);
                continue;
            }
            if let Flag::Closed(account) = flag
                && self.feed_lost(target, account)?
            {
                return Err(StorageError::BatchNotUndoable {
                    batch: target,
                    reason: FEED_LOST,
                });
            }
            // Read before the import is live again, because it depends on which transactions count without it.
            let mut settled = match flag {
                Flag::Excluded(_) => self.settled_since(target)?,
                _ => Settled::default(),
            };
            self.clear(&flag)?;
            match flag {
                Flag::Excluded(import) => {
                    let reached = self.move_links_back(import, &mut settled)?;
                    self.counts_again(target, reached)?;
                    self.take_back_carried(target, &settled.carried, &mut undone)?;
                }
                Flag::Duplicate { transaction, of } => {
                    self.counted_once(target, transaction, of)?;
                    if let Some((transactions, cause)) = self.counted_too_often(transaction, of)? {
                        return Err(StorageError::UndoWouldCountTwice {
                            batch: target,
                            transactions,
                            cause,
                        });
                    }
                }
                Flag::Separated { transaction, of } => {
                    if !self.counted(of)? {
                        return Err(StorageError::UndoKeptNotCounted {
                            batch: target,
                            transaction,
                            of,
                        });
                    }
                }
                Flag::Closed(_) => {}
            }
            one_more(&mut undone.restored)?;
        }
        Ok(undone)
    }

    /// Settles each purchase of `reached`, the transactions that the import `target` excluded links, once its undo made the import live again (ADR-0006 decision 13). A purchase covers every equal copy, so also each one whose links that exclusion moved. When one is still counted more often than the live source that reports the most of its copies, as [`Self::counted_beyond_reported`] counts them, the undo is refused with its counted copies, and the caller's error rolls the whole batch back.
    fn counts_again(
        &mut self,
        target: BatchId,
        reached: Vec<TransactionId>,
    ) -> Result<(), StorageError> {
        self.settle_reached(reached.clone())?;
        let transactions = self.counted_beyond_reported(&reached)?;
        if transactions.is_empty() {
            return Ok(());
        }
        Err(StorageError::UndoWouldCountTwice {
            batch: target,
            transactions,
            cause: CountedTwice::Copies,
        })
    }

    /// Refuses the undo of `target`, the mark of `transaction` as a duplicate of `of`, when `of` has been marked as a duplicate since, or has no live link because a provider link it held moved to another transaction since: `transaction` would count again beside the transaction those marks and links lead to, now or once that one is counted again, so the purchase would count twice (ADR-0006 decision 9). The refusal names `transaction` and that transaction. The owner undoes a later mark first; a link move cannot be undone, so it refuses the undo while the kept transaction is not counted, even while the transaction it leads to is not counted either: a source that counts the purchase again there would count it beside `transaction`. A path of link moves alone that leads to a counted copy of `transaction`'s own purchase refuses nothing here: the count decides, as [`Self::counted_beside`] says. Nor does a path of link moves alone that leads to a counted transaction one live source links beside `transaction`: that source reports two purchases, which stay two, so [`Self::counted_too_often`] decides, as [`Self::reported_beside`] says.
    fn counted_once(
        &self,
        target: BatchId,
        transaction: TransactionId,
        of: TransactionId,
    ) -> Result<(), StorageError> {
        let (kept, moves_only) = self.leads_to_now(target, transaction, of)?;
        if kept != of
            && !(moves_only
                && (self.counted_beside(transaction, kept)?
                    || self.reported_beside(transaction, kept)?))
        {
            let cause = if moves_only {
                CountedTwice::Moved
            } else {
                CountedTwice::Kept
            };
            return Err(StorageError::UndoWouldCountTwice {
                batch: target,
                transactions: vec![transaction, kept],
                cause,
            });
        }
        Ok(())
    }

    /// The transaction that holds now the purchase `of` held when `target` marked `transaction` as a duplicate of it, following the later marks and the bank link moves made after `target`, as [`Self::leads_to`] says, and whether link moves alone lead there, with no later mark on the path. The refusal of the undo names that transaction with the cause [`CountedTwice::Kept`] when a later mark is on the path, and [`CountedTwice::Moved`] when link moves alone lead there, which the owner's separation answers (ADR-0006 decision 9).
    pub(super) fn leads_to_now(
        &self,
        target: BatchId,
        transaction: TransactionId,
        of: TransactionId,
    ) -> Result<(TransactionId, bool), StorageError> {
        let mut kept = of;
        let mut moves_only = true;
        let mut seen = BTreeSet::from([transaction, of]);
        while let Some(next) = self.leads_to(target, kept)? {
            if !seen.insert(next) {
                break;
            }
            moves_only &= self.marking(kept)?.0.is_none();
            kept = next;
        }
        Ok((kept, moves_only))
    }

    /// Whether `kept`, which bank link moves made after the mark of `transaction` lead to, is a counted copy of `transaction`'s own purchase, of its account, amount and posted date, and, with `transaction` counted again when it has a live link, no copy of that purchase is counted more often than the live source that reports the most of its copies ([`Journal::counted_beyond_reported`], ADR-0006 decisions 9 and 13). Then `kept` holds another purchase a source reports beside `transaction`'s, such as the other of a file's two purchases, and the undo counts both (decision 6: two purchases one source reports stay two). A copy of another purchase is beyond what the count can compare, so the moves decide.
    fn counted_beside(
        &self,
        transaction: TransactionId,
        kept: TransactionId,
    ) -> Result<bool, StorageError> {
        let copy: bool = self.tx.query_row(
            "SELECT EXISTS (
                 SELECT 1 FROM counted_transactions AS kept
                 JOIN transactions AS marked ON marked.account_id = kept.account_id
                     AND marked.amount = kept.amount AND marked.posted_date = kept.posted_date
                 WHERE kept.id = ?1 AND marked.id = ?2
             )",
            params![kept.0, transaction.0],
            |row| row.get(0),
        )?;
        Ok(copy && self.counted_beyond_reported(&[transaction])?.is_empty())
    }

    /// Whether `kept`, which bank link moves made after the mark of `transaction` lead to, is counted, and one live source, the same feed or the same file import, links both it and `transaction`. That source reports them as two purchases, which stay two, so undoing a mark made by mistake on one of them is accepted (ADR-0006 decisions 6 and 9): for example, the provider's two purchases at 1.00, the first marked as a duplicate of the second, whose link the provider's correction to 1.01 moved onto a file's copy at 1.01. The undo is still refused when `transaction`, counted again, would count its purchase more often than the live source that reports the most of its copies, as [`Self::counted_too_often`] checks after.
    fn reported_beside(
        &self,
        transaction: TransactionId,
        kept: TransactionId,
    ) -> Result<bool, StorageError> {
        Ok(self.tx.query_row(
            "SELECT EXISTS (
                 SELECT 1 FROM live_transaction_links AS marked
                 JOIN live_transaction_links AS beside
                     ON (beside.provider_connection_id = marked.provider_connection_id
                             AND beside.provider_account = marked.provider_account)
                         OR beside.file_import_id = marked.file_import_id
                 WHERE marked.transaction_id = ?1 AND beside.transaction_id = ?2
                     AND EXISTS (SELECT 1 FROM counted_transactions WHERE id = ?2)
             )",
            params![transaction.0, kept.0],
            |row| row.get(0),
        )?)
    }

    /// The counted copies, and the cause, when `transaction`, counted again once its mark as a duplicate of `of` ends, by the owner's undo of the mark or separation, leaves its purchase, or the purchase of `of`, which its source no longer reaches through the mark, counted more often than the live source that reports the most of its copies, as the undo of an exclusion counts them ([`Journal::counted_beyond_reported`], ADR-0006 decisions 9 and 13); each caller refuses with its own error. A source that reported the marked transaction again while it was marked, such as its file imported again, added a new copy, because no match links a marked transaction (decision 2). The cause is [`CountedTwice::Reported`] when `transaction` is among the copies, and [`CountedTwice::KeptCopies`] when only the purchase of `of` is counted too often, as when a mark across amounts kept a transaction a provider's correction then gave the amount of another copy the marked transaction's source reports. Two purchases one source reports stay two, even while the other is marked as a duplicate of a copy.
    pub(super) fn counted_too_often(
        &self,
        transaction: TransactionId,
        of: TransactionId,
    ) -> Result<Option<(Vec<TransactionId>, CountedTwice)>, StorageError> {
        let counted: bool = self.tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM counted_transactions WHERE id = ?1)",
            params![transaction.0],
            |row| row.get(0),
        )?;
        let copies = if counted {
            self.counted_beyond_reported(&[transaction, of])?
        } else {
            Vec::new()
        };
        if copies.is_empty() {
            return Ok(None);
        }
        let cause = if copies.contains(&transaction) {
            CountedTwice::Reported
        } else {
            CountedTwice::KeptCopies
        };
        Ok(Some((copies, cause)))
    }

    /// The counted copies of the purchases of `transactions`, when more of a purchase's copies are counted than the live source that reports the most of them reports (ADR-0006 decisions 6 and 11), in one statement: [`COUNTED_BEYOND_REPORTED`].
    pub(super) fn counted_beyond_reported(
        &self,
        transactions: &[TransactionId],
    ) -> Result<Vec<TransactionId>, StorageError> {
        let identifiers = Value::from_iter(transactions.iter().map(|transaction| transaction.0));
        let mut statement = self.tx.prepare(COUNTED_BEYOND_REPORTED)?;
        let rows = statement.query_map(params![identifiers.to_string()], |row| {
            row.get(0).map(TransactionId)
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The transaction that holds the purchase `kept` held: the one it is marked as a duplicate of, or, when it is not counted, the one that holds the newest link of a connection's identifier, whichever of its feeds made it, whose link to `kept` ended after `target`, as a link move leaves it (ADR-0006 decision 11), whether or not that newest link has ended since. A move made before `target`, the mark, is not followed: the mark was made with it in place. None when `kept` holds it still.
    fn leads_to(
        &self,
        target: BatchId,
        kept: TransactionId,
    ) -> Result<Option<TransactionId>, StorageError> {
        if let (Some(marked), _) = self.marking(kept)? {
            return Ok(Some(marked));
        }
        Ok(self
            .tx
            .query_row(
                "SELECT newest.transaction_id
                 FROM transaction_links AS ended
                 JOIN transaction_links AS newest
                     ON newest.provider_connection_id = ended.provider_connection_id
                     AND newest.source_identifier = ended.source_identifier
                 WHERE ended.transaction_id = ?1 AND ended.provider_connection_id IS NOT NULL
                     AND ended.removed_at IS NOT NULL
                     AND EXISTS (
                         SELECT 1 FROM journal_entries
                         WHERE journal_entries.transaction_link_id = ended.id
                             AND journal_entries.field = 'removed_at' AND journal_entries.batch_id > ?2
                     )
                     AND newest.transaction_id <> ?1
                     AND newest.id = (
                         SELECT max(later.id) FROM transaction_links AS later
                         WHERE later.provider_connection_id = ended.provider_connection_id
                             AND later.source_identifier = ended.source_identifier
                     )
                     AND NOT EXISTS (SELECT 1 FROM counted_transactions WHERE id = ?1)
                 ORDER BY newest.id DESC
                 LIMIT 1",
                params![kept.0, target.0],
                |row| row.get(0).map(TransactionId),
            )
            .optional()?)
    }

    /// Undoes `target`, the batch that applied an approved category request (ADR-0009 decision 5): a rename, a change of kind, or a merge. A category whose name or kind a later batch changed is left as it is and reported. A change of kind is refused while another category is merged into the category, as [`Journal::holds_no_merge`] says. A merged category is offered again, each rule the merge re-pointed gets its category back with every transaction the rule still sets, and each transaction the merge moved gets its old category and what set it, through the rules and transactions it carried over to (ADR-0003 decision 5, ADR-0004 decision 12). The request stays approved, so it never applies again. A creation is refused: a category is never removed, and one made by mistake is merged into another.
    fn undo_approval(&mut self, target: BatchId) -> Result<Undone, StorageError> {
        let (categories, changes) = self.applied(target)?;
        let mut undone = Undone::default();
        for applied in categories {
            let (category, field) = applied.record();
            if self.category_changed_since(target, category, field)? {
                undone.left.push(Record::Category(category));
                continue;
            }
            match applied {
                Applied::Renamed { category, old, new } => {
                    let taken: bool = self.tx.query_row(
                        "SELECT EXISTS (SELECT 1 FROM categories WHERE folded_name = ?1 AND id <> ?2)",
                        params![fold(&old), category.0],
                        |row| row.get(0),
                    )?;
                    if taken {
                        return Err(StorageError::OldNameTaken(category));
                    }
                    self.tx.execute(
                        "UPDATE categories SET name = ?1, folded_name = ?2 WHERE id = ?3",
                        params![old, fold(&old), category.0],
                    )?;
                    self.record(
                        Record::Category(category),
                        Some(field),
                        Some(&json!(new)),
                        Some(&json!(old)),
                    )?;
                }
                Applied::Kind { category, old, new } => {
                    self.holds_no_merge(category)?;
                    self.tx.execute(
                        "UPDATE categories SET kind = ?1 WHERE id = ?2",
                        params![old, category.0],
                    )?;
                    self.record(
                        Record::Category(category),
                        Some(field),
                        Some(&json!(new)),
                        Some(&json!(old)),
                    )?;
                }
                Applied::Merged { category, into } => {
                    self.tx.execute(
                        "UPDATE categories SET merged_into_category_id = NULL WHERE id = ?1",
                        params![category.0],
                    )?;
                    self.record(
                        Record::Category(category),
                        Some(field),
                        Some(&json!(into.0)),
                        Some(&json!(null)),
                    )?;
                }
            }
            one_more(&mut undone.restored)?;
        }
        let reversed = self.reverse(target, &changes)?;
        undone.restored = undone
            .restored
            .checked_add(reversed.restored)
            .ok_or_else(|| StorageError::Internal("a count overflowed".into()))?;
        undone.left.extend(reversed.left);
        Ok(undone)
    }

    /// The journal entries of `target`, the batch that applied an approved request, in the order written: the changes to categories, and the changes to rules and transactions. The entries that record the answer on the request are not undone. A batch that created a category is refused.
    fn applied(&self, target: BatchId) -> Result<(Vec<Applied>, Vec<Change>), StorageError> {
        let mut statement = self.tx.prepare(
            "SELECT category_id, category_request_id, transaction_id, rule_id, field, old_value, new_value
             FROM journal_entries WHERE batch_id = ?1 ORDER BY id",
        )?;
        let rows = statement.query_map(params![target.0], |row| {
            Ok((
                row.get::<_, Option<i64>>(0)?,
                row.get::<_, Option<i64>>(1)?,
                row.get::<_, Option<i64>>(2)?,
                row.get::<_, Option<i64>>(3)?,
                row.get::<_, Option<String>>(4)?,
                row.get::<_, Option<String>>(5)?,
                row.get::<_, Option<String>>(6)?,
            ))
        })?;
        let mut categories = Vec::new();
        let mut changes = Vec::new();
        for row in rows {
            let (category, request, transaction, rule, field, old, new) = row?;
            let (field, old, new) = (field.as_deref(), old.as_deref(), new.as_deref());
            if request.is_some() {
                continue;
            }
            if let Some(category) = category.map(CategoryId) {
                let text = |value: Option<&str>| -> Result<String, StorageError> {
                    serde_json::from_str(value.unwrap_or("null"))
                        .map_err(|error| StorageError::Internal(Box::new(error)))
                };
                categories.push(match field {
                    None => {
                        return Err(StorageError::BatchNotUndoable {
                            batch: target,
                            reason: CATEGORY_CREATED,
                        });
                    }
                    Some("name") => Applied::Renamed {
                        category,
                        old: text(old)?,
                        new: text(new)?,
                    },
                    Some("kind") => Applied::Kind {
                        category,
                        old: text(old)?,
                        new: text(new)?,
                    },
                    Some(MERGED) => {
                        let into: Value = serde_json::from_str(new.unwrap_or("null"))
                            .map_err(|error| StorageError::Internal(Box::new(error)))?;
                        let into = into.as_i64().map(CategoryId).ok_or_else(|| {
                            StorageError::Internal("a merge's entry has no category".into())
                        })?;
                        Applied::Merged { category, into }
                    }
                    Some(_) => {
                        return Err(StorageError::Internal(
                            "the batch holds a category entry that no approval writes".into(),
                        ));
                    }
                });
                continue;
            }
            changes.push(change(transaction, rule, field, old, new)?.ok_or_else(|| {
                StorageError::Internal(
                    "the batch holds a journal entry that no approval writes".into(),
                )
            })?);
        }
        Ok((categories, changes))
    }

    /// Whether a batch after `target` wrote an entry on `field` of `category`.
    fn category_changed_since(
        &self,
        target: BatchId,
        category: CategoryId,
        field: &str,
    ) -> Result<bool, StorageError> {
        Ok(self.tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM journal_entries
                 WHERE category_id = ?1 AND field = ?2 AND batch_id > ?3)",
            params![category.0, field, target.0],
            |row| row.get(0),
        )?)
    }

    /// Every journal entry of `batch`, in the order written. Each must set an import's `excluded` or an account's `closed` from false to true, mark a transaction that was marked as no duplicate, or end a transaction's mark. The links and categories that an exclusion settled after it set the import excluded are no flags of their own, and are left out.
    fn flags(&self, batch: BatchId) -> Result<Vec<Flag>, StorageError> {
        let mut statement = self.tx.prepare(
            "SELECT file_import_id, account_id, transaction_id, field, old_value, new_value,
                 transaction_link_id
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
                row.get::<_, Option<i64>>(6)?,
            ))
        })?;
        let mut flags = Vec::new();
        for row in rows {
            let (import, account, transaction, field, old, new, link) = row?;
            let settled =
                link.is_some() || (transaction.is_some() && field.as_deref() == Some("category"));
            if settled && matches!(flags.last(), Some(Flag::Excluded(_))) {
                continue;
            }
            let set = old.as_deref() == Some("false") && new.as_deref() == Some("true");
            let id = |value: Option<&str>| value.and_then(|of| of.parse().ok()).map(TransactionId);
            let marked = old.is_none().then(|| id(new.as_deref())).flatten();
            let ended = new.is_none().then(|| id(old.as_deref())).flatten();
            flags.push(match (import, account, transaction, field.as_deref(), marked, ended) {
                (Some(import), None, None, Some("excluded"), _, _) if set => {
                    Flag::Excluded(ImportId(import))
                }
                (None, Some(account), None, Some("closed"), _, _) if set => {
                    Flag::Closed(AccountId(account))
                }
                (None, None, Some(transaction), Some("duplicate_of"), Some(of), None) => {
                    Flag::Duplicate {
                        transaction: TransactionId(transaction),
                        of,
                    }
                }
                (None, None, Some(transaction), Some("duplicate_of"), None, Some(of)) => {
                    Flag::Separated {
                        transaction: TransactionId(transaction),
                        of,
                    }
                }
                _ => return Err(StorageError::Internal(
                    "the batch holds a journal entry that excluding an import, closing an account, marking a duplicate, or separating two purchases never writes".into(),
                )),
            });
        }
        Ok(flags)
    }

    /// Whether a bank connection fed `account` when `target` closed it, and none that is not removed feeds it now. An open account in this state gets no purchases, and no warning says so. The connection it had then is the old value of the first later entry on that field, or today's when there is none. The removal of a connection writes no entry for an account that is closed already.
    fn feed_lost(&self, target: BatchId, account: AccountId) -> Result<bool, StorageError> {
        Ok(self.tx.query_row(
            "SELECT NOT EXISTS (SELECT 1 FROM provider_connections
                     WHERE id = accounts.provider_connection_id AND removed_at IS NULL)
                 AND COALESCE(
                     (SELECT COALESCE(json_type(old_value), 'null') <> 'null' FROM journal_entries
                      WHERE account_id = accounts.id AND field = 'provider_connection' AND batch_id > ?2
                      ORDER BY id LIMIT 1),
                     provider_connection_id IS NOT NULL)
             FROM accounts WHERE id = ?1",
            params![account.0, target.0],
            |row| row.get(0),
        )?)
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
            Flag::Duplicate { transaction, .. } | Flag::Separated { transaction, .. } => (
                "SELECT EXISTS (SELECT 1 FROM journal_entries
                     WHERE transaction_id = ?1 AND field = 'duplicate_of' AND batch_id > ?2)",
                transaction.0,
            ),
        };
        Ok(self
            .tx
            .query_row(statement, params![id, target.0], |row| row.get(0))?)
    }

    /// Sets the value back to the one before the batch, false, no duplicate mark, or the mark a separation ended, with its journal entry.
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
            Flag::Separated { transaction, of } => {
                self.tx.execute(
                    "UPDATE transactions SET duplicate_of_id = ?1 WHERE id = ?2",
                    params![of.0, transaction.0],
                )?;
                self.record(record, Some(field), None, Some(&json!(of.0)))
            }
        }
    }
}

#[cfg(test)]
mod tests;
