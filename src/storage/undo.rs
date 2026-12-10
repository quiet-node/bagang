//! An agent's undo of one named batch (ADR-0003 decisions 5 and 8, ADR-0004 decision 7, ADR-0023 decision 28, ADR-0025 decisions 17 to 22).

use super::journal::{BatchId, Journal, Operation, Record};
use super::rules::{RuleId, Setter};
use super::{CategoryId, StorageError, TransactionId};
use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};
use std::collections::BTreeSet;

/// What an undo did: how many records it restored, and each record it left as it is because it changed after the batch.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Undone {
    pub(crate) restored: u64,
    pub(crate) left: Vec<Record>,
}

/// The operations whose batches an agent's undo accepts, when an agent made them (ADR-0003 decision 8). Correct joins them when it lands (#35).
const AGENT_CHANGES: [Operation; 2] = [Operation::Classify, Operation::Undo];

/// Why an agent's undo refuses a batch that is not an agent change.
pub(crate) const NOT_AN_AGENT_CHANGE: &str =
    "an agent undoes only a batch that an agent made with classify, correct, or undo";

/// Why an undo that would bring a rule back into force is refused: a rule leaves force once, when the batch that made it is undone (ADR-0004 decision 5, ADR-0023 decision 7).
pub(crate) const RULE_OUT_OF_FORCE: &str =
    "it would bring back a rule that is no longer in force, and a rule leaves force for good";

/// A transaction's category and what set it, or none.
type Category = Option<(CategoryId, Setter)>;

/// One journal entry of the batch being undone.
enum Change {
    /// The batch made this rule with this category.
    RuleMade { rule: RuleId, category: CategoryId },
    /// The batch, an undo, took this rule out of force.
    RuleLeftForce,
    /// The batch changed this transaction's category from `old` to `new`.
    Category {
        transaction: TransactionId,
        old: Category,
        new: Category,
    },
}

/// The JSON of a category value: `{"category": 2, "set_by": {"batch": 3}}`, or no value.
fn category_json(category: Category) -> Option<Value> {
    category.map(|(category, setter)| {
        let set_by = match setter {
            Setter::Batch(batch) => json!({"batch": batch.0}),
            Setter::Rule(rule) => json!({"rule": rule.0}),
        };
        json!({"category": category.0, "set_by": set_by})
    })
}

/// The category value a journal entry holds as JSON text. Any other key, such as `carried_from`, is not part of it.
fn parse_category(text: Option<&str>) -> Result<Category, StorageError> {
    let Some(text) = text else {
        return Ok(None);
    };
    let value: Value =
        serde_json::from_str(text).map_err(|error| StorageError::Internal(Box::new(error)))?;
    let category = value["category"].as_i64().map(CategoryId);
    let setter = Setter::stored(
        value["set_by"]["batch"].as_i64(),
        value["set_by"]["rule"].as_i64(),
    );
    match (category, setter) {
        (Some(category), Some(setter)) => Ok(Some((category, setter))),
        _ => Err(StorageError::Internal(
            "a category entry has no category or setter".into(),
        )),
    }
}

/// Adds one to a count.
fn one_more(count: &mut u64) -> Result<(), StorageError> {
    *count = count
        .checked_add(1)
        .ok_or_else(|| StorageError::Internal("a count overflowed".into()))?;
    Ok(())
}

impl Journal<'_> {
    /// Undoes `target`, a batch an agent made with classify or undo, in this batch (ADR-0003 decisions 5 and 8). Each record still holding the value the batch gave it gets its old value back with its journal entry; a record changed since is left as it is and reported.
    ///
    /// A rule the batch made leaves force, and every transaction whose current category it set returns to the work queue, a later one included (ADR-0004 decision 7). A posted transaction whose category carried over from a pending one the batch set follows it (ADR-0023 decision 28). An undo that would bring back a rule out of force, or a category no longer offered, is refused, and the caller's error rolls the whole batch back.
    pub(crate) fn undo(&mut self, target: BatchId) -> Result<Undone, StorageError> {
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
        if actor != "agent" || !AGENT_CHANGES.iter().any(|made| made.name() == operation) {
            return Err(StorageError::BatchNotUndoable {
                batch: target,
                reason: NOT_AN_AGENT_CHANGE,
            });
        }
        if let Some(by) = undone_by {
            return Err(StorageError::AlreadyUndone {
                batch: target,
                by: BatchId(by),
            });
        }
        let changes = self.changes(target)?;
        if changes
            .iter()
            .any(|change| matches!(change, Change::RuleLeftForce))
        {
            return Err(StorageError::BatchNotUndoable {
                batch: target,
                reason: RULE_OUT_OF_FORCE,
            });
        }
        let mut undone = Undone::default();
        // Transactions already restored or left, so each is reached once.
        let mut reached = BTreeSet::new();
        for change in &changes {
            if let Change::RuleMade { rule, category } = change {
                self.undo_rule(*rule, *category, &mut undone, &mut reached)?;
            }
        }
        for change in &changes {
            if let Change::Category {
                transaction,
                old,
                new,
            } = change
            {
                if reached.insert(*transaction) {
                    self.restore(target, *transaction, *old, *new, &mut undone)?;
                }
                if let Some(posted) = self.carried_to(*transaction, *new)?
                    && reached.insert(posted)
                {
                    self.restore(target, posted, *old, *new, &mut undone)?;
                }
            }
        }
        self.tx.execute(
            "UPDATE batches SET undone_by_batch_id = ?1 WHERE id = ?2",
            params![self.batch.0, target.0],
        )?;
        Ok(undone)
    }

    /// Every journal entry of `batch`, in the order written.
    fn changes(&self, batch: BatchId) -> Result<Vec<Change>, StorageError> {
        let mut statement = self.tx.prepare(
            "SELECT transaction_id, rule_id, field, old_value, new_value
             FROM journal_entries WHERE batch_id = ?1 ORDER BY id",
        )?;
        let rows = statement.query_map(params![batch.0], |row| {
            Ok((
                row.get::<_, Option<i64>>(0)?,
                row.get::<_, Option<i64>>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, Option<String>>(4)?,
            ))
        })?;
        rows.map(|row| {
            let (transaction, rule, field, old, new) = row?;
            match (transaction, rule, field.as_deref()) {
                (Some(transaction), None, Some("category")) => Ok(Change::Category {
                    transaction: TransactionId(transaction),
                    old: parse_category(old.as_deref())?,
                    new: parse_category(new.as_deref())?,
                }),
                (None, Some(rule), None) => {
                    let made: Value = serde_json::from_str(new.as_deref().unwrap_or("null"))
                        .map_err(|error| StorageError::Internal(Box::new(error)))?;
                    let category = made["category"].as_i64().ok_or_else(|| {
                        StorageError::Internal("a rule's entry has no category".into())
                    })?;
                    Ok(Change::RuleMade {
                        rule: RuleId(rule),
                        category: CategoryId(category),
                    })
                }
                (None, Some(_), Some("in_force")) => Ok(Change::RuleLeftForce),
                _ => Err(StorageError::Internal(
                    "the batch holds a journal entry that no agent change writes".into(),
                )),
            }
        })
        .collect()
    }

    /// Takes `rule`, made with `category`, out of force, and returns to the work queue every transaction whose current category it set. A rule whose category changed since is left with its transactions, and all are reported.
    fn undo_rule(
        &mut self,
        rule: RuleId,
        category: CategoryId,
        undone: &mut Undone,
        reached: &mut BTreeSet<TransactionId>,
    ) -> Result<(), StorageError> {
        let (held, in_force): (i64, bool) = self.tx.query_row(
            "SELECT category_id, undone_by_batch_id IS NULL FROM rules WHERE id = ?1",
            params![rule.0],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        let set: Vec<(TransactionId, CategoryId)> = {
            let mut statement = self.tx.prepare(
                "SELECT id, category_id FROM transactions WHERE category_set_by_rule_id = ?1 ORDER BY id",
            )?;
            let rows = statement.query_map(params![rule.0], |row| {
                Ok((TransactionId(row.get(0)?), CategoryId(row.get(1)?)))
            })?;
            rows.collect::<Result<_, _>>()?
        };
        let unchanged = in_force && held == category.0;
        if unchanged {
            self.tx.execute(
                "UPDATE rules SET undone_by_batch_id = ?1 WHERE id = ?2",
                params![self.batch.0, rule.0],
            )?;
            self.record(
                Record::Rule(rule),
                Some("in_force"),
                Some(&json!(true)),
                Some(&json!(false)),
            )?;
            one_more(&mut undone.restored)?;
        } else {
            undone.left.push(Record::Rule(rule));
        }
        for (transaction, held) in set {
            reached.insert(transaction);
            if unchanged {
                self.put_category(transaction, Some((held, Setter::Rule(rule))), None)?;
                one_more(&mut undone.restored)?;
            } else {
                undone.left.push(Record::Transaction(transaction));
            }
        }
        Ok(())
    }

    /// Gives `transaction` the category `old` when it still holds `new`, and otherwise leaves it and reports it. A category no longer offered, or a rule out of force, refuses the undo of `target`.
    fn restore(
        &mut self,
        target: BatchId,
        transaction: TransactionId,
        old: Category,
        new: Category,
        undone: &mut Undone,
    ) -> Result<(), StorageError> {
        if self.category_of(transaction)? != new {
            undone.left.push(Record::Transaction(transaction));
            return Ok(());
        }
        if let Some((category, setter)) = old {
            self.offered_category(category)?;
            if let Setter::Rule(rule) = setter {
                let in_force: bool = self.tx.query_row(
                    "SELECT undone_by_batch_id IS NULL FROM rules WHERE id = ?1",
                    params![rule.0],
                    |row| row.get(0),
                )?;
                if !in_force {
                    return Err(StorageError::BatchNotUndoable {
                        batch: target,
                        reason: RULE_OUT_OF_FORCE,
                    });
                }
            }
        }
        self.put_category(transaction, new, old)?;
        one_more(&mut undone.restored)
    }

    /// The posted transaction that replaced `pending` and took the category `new` from it when it carried over, if any (ADR-0023 decision 28).
    fn carried_to(
        &self,
        pending: TransactionId,
        new: Category,
    ) -> Result<Option<TransactionId>, StorageError> {
        let carried: Option<(i64, String)> = self
            .tx
            .query_row(
                "SELECT transactions.id, journal_entries.new_value
                 FROM transactions JOIN journal_entries ON journal_entries.transaction_id = transactions.id
                 WHERE transactions.replaced_pending_id = ?1 AND journal_entries.field = 'category'
                     AND json_extract(journal_entries.new_value, '$.carried_from') = ?1
                 ORDER BY journal_entries.id DESC LIMIT 1",
                params![pending.0],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        match carried {
            Some((posted, value)) if new.is_some() && parse_category(Some(&value))? == new => {
                Ok(Some(TransactionId(posted)))
            }
            _ => Ok(None),
        }
    }

    /// The category of `transaction` and what set it.
    fn category_of(&self, transaction: TransactionId) -> Result<Category, StorageError> {
        let (category, batch, rule): (Option<i64>, Option<i64>, Option<i64>) = self.tx.query_row(
            "SELECT category_id, category_set_by_batch_id, category_set_by_rule_id FROM transactions WHERE id = ?1",
            params![transaction.0],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?;
        Ok(category.map(CategoryId).zip(Setter::stored(batch, rule)))
    }

    /// Changes the category of `transaction` from `from` to `to`, with its journal entry.
    fn put_category(
        &mut self,
        transaction: TransactionId,
        from: Category,
        to: Category,
    ) -> Result<(), StorageError> {
        let (category, batch, rule) = match to {
            None => (None, None, None),
            Some((category, Setter::Batch(batch))) => (Some(category.0), Some(batch.0), None),
            Some((category, Setter::Rule(rule))) => (Some(category.0), None, Some(rule.0)),
        };
        self.tx.execute(
            "UPDATE transactions SET category_id = ?1, category_set_by_batch_id = ?2, category_set_by_rule_id = ?3
             WHERE id = ?4",
            params![category, batch, rule, transaction.0],
        )?;
        self.record(
            Record::Transaction(transaction),
            Some("category"),
            category_json(from).as_ref(),
            category_json(to).as_ref(),
        )
    }
}

#[cfg(test)]
mod tests;
