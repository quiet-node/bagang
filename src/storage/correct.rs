//! An agent's correction of a category that is already set: a transaction's, or a rule's together with the transactions the rule set (ADR-0004 decisions 4 and 11, ADR-0025 decisions 1 and 15).

use super::journal::{Journal, Record};
use super::rules::{RuleId, Setter};
use super::{CategoryId, StorageError, TransactionId};
use rusqlite::{OptionalExtension, params};
use serde_json::json;

impl Journal<'_> {
    /// Gives `transaction` the category `category`, set by this batch, when its current category is `expected` (ADR-0004 decision 4). Returns whether it changed: a correction to the category it holds changes nothing. A transaction with another category, or none, is refused with its current one.
    pub(crate) fn correct_transaction(
        &mut self,
        transaction: TransactionId,
        expected: CategoryId,
        category: CategoryId,
    ) -> Result<bool, StorageError> {
        let exists: Option<i64> = self
            .tx
            .query_row(
                "SELECT id FROM transactions WHERE id = ?1",
                params![transaction.0],
                |row| row.get(0),
            )
            .optional()?;
        if exists.is_none() {
            return Err(StorageError::TransactionNotFound(transaction));
        }
        let current = self.category_of(transaction)?;
        let held = current.map(|(held, _)| held);
        if held != Some(expected) {
            return Err(StorageError::CategoryDiffers { current: held });
        }
        self.offered_category(category)?;
        if category == expected {
            return Ok(false);
        }
        let batch = self.batch();
        self.put_category(
            transaction,
            current,
            Some((category, Setter::Batch(batch))),
            None,
        )?;
        Ok(true)
    }

    /// Gives `rule`, a rule in force, the category `category` when its current category is `expected`, and re-points every transaction whose current category the rule set, in this batch (ADR-0004 decision 11). Returns how many transactions it re-pointed. A transaction whose category was set directly is left alone.
    pub(crate) fn correct_rule(
        &mut self,
        rule: RuleId,
        expected: CategoryId,
        category: CategoryId,
    ) -> Result<u64, StorageError> {
        let held: Option<i64> = self
            .tx
            .query_row(
                "SELECT category_id FROM rules WHERE id = ?1 AND undone_by_batch_id IS NULL",
                params![rule.0],
                |row| row.get(0),
            )
            .optional()?;
        let Some(held) = held.map(CategoryId) else {
            return Err(StorageError::RuleNotFound(rule));
        };
        if held != expected {
            return Err(StorageError::CategoryDiffers {
                current: Some(held),
            });
        }
        self.offered_category(category)?;
        if category == expected {
            return Ok(0);
        }
        self.set_rule_category(rule, held, category)
    }

    /// Changes the category of `rule` from `from` to `to` with its journal entry, and gives every transaction whose current category the rule set the category `to`, each with its journal entry. Returns how many transactions it re-pointed.
    pub(super) fn set_rule_category(
        &mut self,
        rule: RuleId,
        from: CategoryId,
        to: CategoryId,
    ) -> Result<u64, StorageError> {
        self.tx.execute(
            "UPDATE rules SET category_id = ?1 WHERE id = ?2",
            params![to.0, rule.0],
        )?;
        self.record(
            Record::Rule(rule),
            Some("category"),
            Some(&json!({"category": from.0})),
            Some(&json!({"category": to.0})),
        )?;
        let mut moved: u64 = 0;
        for (transaction, held) in self.set_by_rule(rule)? {
            self.put_category(
                transaction,
                Some((held, Setter::Rule(rule))),
                Some((to, Setter::Rule(rule))),
                None,
            )?;
            moved = moved
                .checked_add(1)
                .ok_or_else(|| StorageError::Internal("a count overflowed".into()))?;
        }
        Ok(moved)
    }

    /// Every transaction whose current category `rule` set, with that category, in the order stored.
    pub(super) fn set_by_rule(
        &self,
        rule: RuleId,
    ) -> Result<Vec<(TransactionId, CategoryId)>, StorageError> {
        let mut statement = self.tx.prepare(
            "SELECT id, category_id FROM transactions WHERE category_set_by_rule_id = ?1 ORDER BY id",
        )?;
        let rows = statement.query_map(params![rule.0], |row| {
            Ok((TransactionId(row.get(0)?), CategoryId(row.get(1)?)))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }
}
