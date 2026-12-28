//! An agent's undo of one named batch (ADR-0003 decisions 5 and 8, ADR-0004 decision 7, ADR-0023 decision 28, ADR-0025 decisions 17 to 22).

use super::category_requests::MERGED;
use super::journal::{BatchId, Journal, Operation, Record};
use super::rules::{RuleId, Setter};
use super::{CategoryId, StorageError, TransactionId};
use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

/// What an undo did: how many records it restored, and each record it left as it is because it changed after the batch.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Undone {
    pub(crate) restored: u64,
    pub(crate) left: Vec<Record>,
}

/// The operations whose batches an agent's undo accepts, when an agent made them (ADR-0003 decision 8).
const AGENT_CHANGES: [Operation; 3] = [Operation::Classify, Operation::Correct, Operation::Undo];

/// Why an agent's undo refuses a batch that is not an agent change.
pub(crate) const NOT_AN_AGENT_CHANGE: &str =
    "an agent undoes only a batch that an agent made with classify, correct, or undo";

/// Why an undo that would bring a rule back into force is refused: a rule leaves force once, when the batch that made it is undone (ADR-0004 decision 5, ADR-0023 decision 7).
pub(crate) const RULE_OUT_OF_FORCE: &str =
    "it would bring back a rule that is no longer in force, and a rule leaves force for good";

/// Why an undo of the batch that made a rule is refused while a later batch has changed the rule's category: the correction depends on the rule, so it is undone first (ADR-0003 decision 5, ADR-0004 decision 5).
pub(crate) const RULE_CHANGED: &str =
    "a later batch changed the category of a rule this batch made; undo that batch first";

/// A transaction's category and what set it, or none.
pub(super) type Category = Option<(CategoryId, Setter)>;

/// One journal entry of the batch being undone that changed a rule or a transaction.
pub(super) enum Change {
    /// The batch made this rule with this category.
    RuleMade { rule: RuleId, category: CategoryId },
    /// The batch, an undo, took this rule out of force.
    RuleLeftForce,
    /// The batch changed this rule's category from `old` to `new`.
    RuleCategory {
        rule: RuleId,
        old: CategoryId,
        new: CategoryId,
    },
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
pub(super) fn parse_category(text: Option<&str>) -> Result<Category, StorageError> {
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

/// The category a rule's category entry holds as JSON text: `{"category": 2}`.
fn rule_category(text: Option<&str>) -> Result<CategoryId, StorageError> {
    let value: Value = serde_json::from_str(text.unwrap_or("null"))
        .map_err(|error| StorageError::Internal(Box::new(error)))?;
    value["category"]
        .as_i64()
        .map(CategoryId)
        .ok_or_else(|| StorageError::Internal("a rule's category entry has no category".into()))
}

/// A category that settling gave a transaction which had none: the transaction it came from, its value, and whether it is open: the exclusion being undone carried it over itself, or the transaction it came from does not count yet. Any other was settled earlier, so when it changed since, an earlier undo already reported it.
pub(super) struct Carried {
    pub(super) from: TransactionId,
    pub(super) value: Category,
    pub(super) open: bool,
}

/// The categories carried over after a batch, as [`Journal::carries_after`] reads them: for each transaction a category carried from, each transaction it carried to with the value carried, in the order written.
type Carries = BTreeMap<TransactionId, Vec<(TransactionId, Category)>>;

/// Every transaction the category `new` carried over to from `from` in `carries`, directly or through another transaction it carried over to, in the order reached, each with the transaction it carried from: a posted transaction that replaced a pending one (ADR-0023 decision 28), or the copy of a purchase that a provider's link moved to (ADR-0006 decision 11). Each transaction is visited once, so a cycle ends the walk.
fn carried_to(
    carries: &Carries,
    from: TransactionId,
    new: Category,
) -> Vec<(TransactionId, TransactionId)> {
    let mut carried = Vec::new();
    if new.is_none() {
        return carried;
    }
    let mut visited = BTreeSet::from([from]);
    let mut next = vec![from];
    while let Some(source) = next.pop() {
        for (to, value) in carries.get(&source).into_iter().flatten() {
            if *value == new && visited.insert(*to) {
                carried.push((*to, source));
                next.push(*to);
            }
        }
    }
    carried
}

/// The change a journal entry on `transaction` or `rule` records, with its `field` and its old and new values as JSON text, or `None` for an entry that changes neither a rule nor a transaction's category.
pub(super) fn change(
    transaction: Option<i64>,
    rule: Option<i64>,
    field: Option<&str>,
    old: Option<&str>,
    new: Option<&str>,
) -> Result<Option<Change>, StorageError> {
    Ok(Some(match (transaction, rule, field) {
        (Some(transaction), None, Some("category")) => Change::Category {
            transaction: TransactionId(transaction),
            old: parse_category(old)?,
            new: parse_category(new)?,
        },
        (None, Some(rule), None) => {
            let made: Value = serde_json::from_str(new.unwrap_or("null"))
                .map_err(|error| StorageError::Internal(Box::new(error)))?;
            let category = made["category"]
                .as_i64()
                .ok_or_else(|| StorageError::Internal("a rule's entry has no category".into()))?;
            Change::RuleMade {
                rule: RuleId(rule),
                category: CategoryId(category),
            }
        }
        (None, Some(_), Some("in_force")) => Change::RuleLeftForce,
        (None, Some(rule), Some("category")) => Change::RuleCategory {
            rule: RuleId(rule),
            old: rule_category(old)?,
            new: rule_category(new)?,
        },
        _ => return Ok(None),
    }))
}

/// Adds one to a count.
pub(super) fn one_more(count: &mut u64) -> Result<(), StorageError> {
    *count = count
        .checked_add(1)
        .ok_or_else(|| StorageError::Internal("a count overflowed".into()))?;
    Ok(())
}

impl Journal<'_> {
    /// Undoes `target`, a batch an agent made with classify, correct, or undo, in this batch (ADR-0003 decisions 5 and 8). Each record still holding the value the batch gave it gets its old value back with its journal entry; a record changed since is left as it is and reported. The undo is saved, and `target` counts as undone, unless it left every record, even when no record needed a new value.
    ///
    /// A rule the batch made leaves force, and every transaction whose current category it set returns to the work queue, a later one included (ADR-0004 decision 7). A transaction whose category carried over from one the batch set, directly or through other transactions it carried over to, follows it (ADR-0023 decision 28, ADR-0006 decision 11). An undo that would bring back a rule out of force, or a category no longer offered, is refused, and the caller's error rolls the whole batch back.
    pub(crate) fn undo(&mut self, target: BatchId) -> Result<Undone, StorageError> {
        let (actor, operation, undone_by) = self.batch_to_undo(target)?;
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
        let undone = self.reverse(target, &changes)?;
        if undone.left.is_empty() {
            // Nothing was left, so the undo is saved and `target` is undone even when no record needed a new value.
            self.settle();
        }
        self.tx.execute(
            "UPDATE batches SET undone_by_batch_id = ?1 WHERE id = ?2",
            params![self.batch.0, target.0],
        )?;
        Ok(undone)
    }

    /// The actor and the operation of `target`, and the batch that undid it, if one did. Only a batch older than this one exists for an undo: this batch already has its row, so its own number is not found, like any other number that no batch had before.
    pub(super) fn batch_to_undo(
        &self,
        target: BatchId,
    ) -> Result<(String, String, Option<i64>), StorageError> {
        self.tx
            .query_row(
                "SELECT actor, operation, undone_by_batch_id FROM batches WHERE id = ?1 AND id < ?2",
                params![target.0, self.batch.0],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?
            .ok_or(StorageError::BatchNotFound(target))
    }

    /// Gives back what `changes`, the entries of `target` on rules and transactions, set, in this batch: each rule's category with every transaction the rule still sets, then each transaction, and each transaction a category carried over to from one of them (ADR-0003 decision 5, ADR-0004 decisions 7 and 11). A record changed since is left as it is and reported.
    pub(super) fn reverse(
        &mut self,
        target: BatchId,
        changes: &[Change],
    ) -> Result<Undone, StorageError> {
        let mut undone = Undone::default();
        // Transactions already restored or left, so each is reached once.
        let mut reached = BTreeSet::new();
        for change in changes {
            match change {
                Change::RuleMade { rule, category } => {
                    self.undo_rule(target, *rule, *category, &mut undone, &mut reached)?;
                }
                Change::RuleCategory { rule, old, new } => {
                    self.undo_rule_category(target, *rule, *old, *new, &mut undone, &mut reached)?;
                }
                Change::RuleLeftForce | Change::Category { .. } => {}
            }
        }
        let carries = self.carries_after(target)?;
        for change in changes {
            if let Change::Category {
                transaction,
                old,
                new,
            } = change
            {
                // The value to give back is settled once, on the transaction the entry names, so each transaction the category carried over to gets the same value.
                let (old, source) = self.standing(target, *transaction, *old)?;
                if reached.insert(*transaction) {
                    self.restore(target, *transaction, old, *new, source, &mut undone)?;
                }
                for (carried, from) in carried_to(&carries, *transaction, *new) {
                    if reached.insert(carried) {
                        self.restore(target, carried, old, *new, Some(from), &mut undone)?;
                    }
                }
            }
        }
        Ok(undone)
    }

    /// Takes back each category of `carried`, which the settling of an exclusion that no longer stands, or of the undo of one, carried over from a transaction that is counted again, so the category stands on that one alone, as before the exclusion. A category carried from a transaction that is still not counted stays, and one changed since is left as it is, reported only when it is open.
    pub(super) fn take_back_carried(
        &mut self,
        target: BatchId,
        carried: &BTreeMap<TransactionId, Carried>,
        undone: &mut Undone,
    ) -> Result<(), StorageError> {
        for (&transaction, Carried { from, value, open }) in carried {
            if self.counted(*from)? && (*open || self.category_of(transaction)? == *value) {
                self.restore(target, transaction, None, *value, None, undone)?;
            }
        }
        Ok(())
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
            change(
                transaction,
                rule,
                field.as_deref(),
                old.as_deref(),
                new.as_deref(),
            )?
            .ok_or_else(|| {
                StorageError::Internal(
                    "the batch holds a journal entry that no agent change writes".into(),
                )
            })
        })
        .collect()
    }

    /// Takes `rule`, made with `category`, out of force, and returns to the work queue every transaction whose current category it set. A rule whose category a later batch changed refuses the undo of `target`: the rule would stay in force with no batch left to take it out, so that later batch is undone first (ADR-0003 decision 5, ADR-0004 decision 5).
    fn undo_rule(
        &mut self,
        target: BatchId,
        rule: RuleId,
        category: CategoryId,
        undone: &mut Undone,
        reached: &mut BTreeSet<TransactionId>,
    ) -> Result<(), StorageError> {
        let (held, in_force) = self.rule_state(rule)?;
        if !in_force || held != category {
            return Err(StorageError::BatchNotUndoable {
                batch: target,
                reason: RULE_CHANGED,
            });
        }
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
        for (transaction, held) in self.set_by_rule(rule)? {
            reached.insert(transaction);
            self.put_category(transaction, Some((held, Setter::Rule(rule))), None, None)?;
            one_more(&mut undone.restored)?;
        }
        Ok(())
    }

    /// Gives `rule` back the category `old` that `target` changed to `new`, settled as [`Journal::rule_standing`] says, and moves every transaction whose current category the rule set to it, a later one included (ADR-0004 decision 11). A rule out of force, or whose category a batch after `target` changed, is left with its transactions, and all are reported. A rule that already holds the settled category changes nothing and is neither restored nor reported (ADR-0003 decision 5). A category no longer offered refuses the undo.
    fn undo_rule_category(
        &mut self,
        target: BatchId,
        rule: RuleId,
        old: CategoryId,
        new: CategoryId,
        undone: &mut Undone,
        reached: &mut BTreeSet<TransactionId>,
    ) -> Result<(), StorageError> {
        let (held, in_force) = self.rule_state(rule)?;
        let set = self.set_by_rule(rule)?;
        reached.extend(set.iter().map(|(transaction, _)| *transaction));
        if !in_force || held != new || self.rule_changed_since(target, rule)? {
            undone.left.push(Record::Rule(rule));
            undone.left.extend(
                set.into_iter()
                    .map(|(transaction, _)| Record::Transaction(transaction)),
            );
            return Ok(());
        }
        let old = self.rule_standing(target, rule, old)?;
        if old == held {
            // The undos that stand already gave the rule this category, so the rule and its transactions stay as they are, and the undo is saved with no entry for them.
            self.settle();
            return Ok(());
        }
        self.restorable(old)?;
        let moved = self.set_rule_category(rule, new, old)?;
        undone.restored = undone
            .restored
            .checked_add(moved)
            .and_then(|restored| restored.checked_add(1))
            .ok_or_else(|| StorageError::Internal("a count overflowed".into()))?;
        Ok(())
    }

    /// Whether a batch after `target` changed the category of `rule` and still stands, its own undo not standing as [`Journal::undo_stands`] says: a rule changed away and back since `target` still counts as changed, and so does one whose correction stands again because its undo was undone. The undo of a batch later than `target` is not a change of its own: it reverses that batch, which counts or not by the same test. So a correction whose undo stands cancels out, and corrections undone newest first each restore their step (ADR-0003 decision 5).
    fn rule_changed_since(&self, target: BatchId, rule: RuleId) -> Result<bool, StorageError> {
        let mut statement = self.tx.prepare(
            "SELECT DISTINCT batch_id FROM journal_entries
             WHERE rule_id = ?1 AND field = 'category' AND batch_id > ?2
                 AND NOT EXISTS (SELECT 1 FROM batches AS reversed
                     WHERE reversed.undone_by_batch_id = journal_entries.batch_id AND reversed.id > ?2)",
        )?;
        let later = statement
            .query_map(params![rule.0, target.0], |row| row.get(0).map(BatchId))?
            .collect::<Result<Vec<_>, _>>()?;
        for batch in later {
            if !self.undo_stands(target, batch)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// The category `old` that the entry of `target` on `rule` replaced, with each batch that set it whose undo stands replaced by what that batch's own entry on the rule replaced, as [`Journal::standing`] does for a transaction (ADR-0003 decision 5), so the undos of two merges give the rule the same category in either order. The category the rule was made with ends the walk.
    fn rule_standing(
        &self,
        target: BatchId,
        rule: RuleId,
        mut old: CategoryId,
    ) -> Result<CategoryId, StorageError> {
        let mut entry = self.rule_entry(target, rule)?;
        while let Some((batch, set, replaced)) = self.rule_setter(rule, entry)? {
            if !self.undo_stands(target, batch)? {
                break;
            }
            old = replaced;
            entry = set;
        }
        Ok(old)
    }

    /// The batch that set the category `rule` held before the entry `before`, the identifier of that batch's entry on it, and the category the entry replaced; `None` when the rule was made with it. An undo sets nothing of its own: the category it gave back was set by whatever set it before the batch it undid, so that batch's entry is followed back instead.
    fn rule_setter(
        &self,
        rule: RuleId,
        mut before: i64,
    ) -> Result<Option<(BatchId, i64, CategoryId)>, StorageError> {
        loop {
            let found: Option<(i64, i64, Option<String>, Option<String>)> = self
                .tx
                .query_row(
                    "SELECT id, batch_id, field, old_value FROM journal_entries
                     WHERE rule_id = ?1 AND id < ?2 AND (field = 'category' OR field IS NULL)
                     ORDER BY id DESC LIMIT 1",
                    params![rule.0, before],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
                )
                .optional()?;
            let Some((id, batch, Some(_), replaced)) = found else {
                return Ok(None);
            };
            let undid: Option<i64> = self
                .tx
                .query_row(
                    "SELECT id FROM batches WHERE undone_by_batch_id = ?1",
                    params![batch],
                    |row| row.get(0),
                )
                .optional()?;
            match undid {
                Some(undid) => before = self.rule_entry(BatchId(undid), rule)?,
                None => {
                    return Ok(Some((
                        BatchId(batch),
                        id,
                        rule_category(replaced.as_deref())?,
                    )));
                }
            }
        }
    }

    /// The identifier of the first entry `batch` wrote on the category of `rule`.
    fn rule_entry(&self, batch: BatchId, rule: RuleId) -> Result<i64, StorageError> {
        let entry: Option<i64> = self.tx.query_row(
            "SELECT min(id) FROM journal_entries
             WHERE batch_id = ?1 AND rule_id = ?2 AND field = 'category'",
            params![batch.0, rule.0],
            |row| row.get(0),
        )?;
        entry.ok_or_else(|| {
            StorageError::Internal(
                format!(
                    "batch {} wrote no entry on the category of rule {}",
                    batch.0, rule.0
                )
                .into(),
            )
        })
    }

    /// Refuses `category` as a value an undo gives back when it is no longer offered: with `category_merged` and the batch of the merge when a merge took it away since, so an undo never points a rule or a transaction at a merged category (ADR-0003 decision 5).
    fn restorable(&self, category: CategoryId) -> Result<(), StorageError> {
        let merge: Option<i64> = self
            .tx
            .query_row(
                "SELECT journal_entries.batch_id FROM categories
                 JOIN journal_entries ON journal_entries.category_id = categories.id
                 WHERE categories.id = ?1 AND categories.merged_into_category_id IS NOT NULL
                     AND journal_entries.field = ?2
                 ORDER BY journal_entries.id DESC LIMIT 1",
                params![category.0, MERGED],
                |row| row.get(0),
            )
            .optional()?;
        match merge {
            Some(batch) => Err(StorageError::CategoryMerged {
                category,
                batch: BatchId(batch),
            }),
            None => self.offered_category(category).map(|_| ()),
        }
    }

    /// The category of `rule`, and whether it is in force.
    fn rule_state(&self, rule: RuleId) -> Result<(CategoryId, bool), StorageError> {
        Ok(self.tx.query_row(
            "SELECT category_id, undone_by_batch_id IS NULL FROM rules WHERE id = ?1",
            params![rule.0],
            |row| Ok((CategoryId(row.get(0)?), row.get(1)?)),
        )?)
    }

    /// Gives `transaction` the category `old` when it still holds `new`, and otherwise leaves it and reports it. A transaction whose old category was set by a rule that holds another category since is left and reported too, and a transaction left is never refused for a category merged since: only the category the undo would give is checked (ADR-0003 decision 5). The caller settles `old` first with [`Journal::standing`]. A category no longer offered, or a rule out of force, refuses the undo of `target`: a rule leaves force for good (ADR-0004 decision 5). Only the undo's own entry can still hold such a rule here, since a walk back to one gives back no category.
    ///
    /// A transaction the category carried over to from `carried_from` gets the category the undo restores there, journaled as carried from it, so that undoing the batch or rule that set that category reaches it too (ADR-0003 decision 5, ADR-0023 decision 28).
    fn restore(
        &mut self,
        target: BatchId,
        transaction: TransactionId,
        old: Category,
        new: Category,
        carried_from: Option<TransactionId>,
        undone: &mut Undone,
    ) -> Result<(), StorageError> {
        if self.category_of(transaction)? != new {
            undone.left.push(Record::Transaction(transaction));
            return Ok(());
        }
        if let Some((category, setter)) = old {
            if let Setter::Rule(rule) = setter {
                let (held, in_force) = self.rule_state(rule)?;
                if !in_force {
                    return Err(StorageError::BatchNotUndoable {
                        batch: target,
                        reason: RULE_OUT_OF_FORCE,
                    });
                }
                if held != category {
                    undone.left.push(Record::Transaction(transaction));
                    return Ok(());
                }
            }
            self.restorable(category)?;
        }
        self.put_category(transaction, new, old, carried_from)?;
        one_more(&mut undone.restored)
    }

    /// The value `old` of `transaction` as the undo of `target` gives it back, with the transaction the value is given back as carried from. Each setter batch whose undo stands is replaced by what that batch's own entry on the transaction replaced, as its undo gave back or would have: an undo never gives back a category from a batch whose undo stands (ADR-0003 decision 5). A value the batch's category reached the transaction with by a carry is the one its entry on the transaction it carried from replaced, as [`Journal::replaced_by`] says. `target`, the batch this undo undoes, counts as undone.
    ///
    /// A walk back that ends on a category set by a rule out of force gives back no category: the undo of the batch that made the rule stands, and it returns every transaction the rule set to the work queue (ADR-0004 decision 7). When `old` itself was set by such a rule, [`Journal::restore`] refuses the undo. A value set by a batch whose own entry is on another transaction is given back as carried from that one, wherever it was read, so undoing that batch reaches this transaction too.
    fn standing(
        &self,
        target: BatchId,
        transaction: TransactionId,
        mut old: Category,
    ) -> Result<(Category, Option<TransactionId>), StorageError> {
        let mut seen = BTreeSet::new();
        let mut read_on = transaction;
        let mut walked = false;
        while let Some((_, Setter::Batch(batch))) = old {
            if !seen.insert(batch) || !self.undo_stands(target, batch)? {
                break;
            }
            (old, read_on) = self.replaced_by(batch, read_on)?;
            walked = true;
        }
        let source = match old {
            Some((_, Setter::Rule(rule))) => {
                if walked && !self.rule_state(rule)?.1 {
                    return Ok((None, None));
                }
                Some(read_on)
            }
            Some((_, Setter::Batch(batch))) => {
                self.entry_of(batch, read_on)?.map(|(_, holder)| holder)
            }
            None => None,
        };
        Ok((old, source.filter(|source| *source != transaction)))
    }

    /// The category that `setter` set as `category`, as it is now although another one is shown since, or none when the setter was undone. A change of the rule that set it, and a merge, count for it as they do for a category still shown.
    pub(super) fn set_by(
        &self,
        category: CategoryId,
        setter: Setter,
    ) -> Result<Option<CategoryId>, StorageError> {
        let (mut category, stands) = match setter {
            Setter::Batch(batch) => (category, !self.undo_stands(self.batch, batch)?),
            Setter::Rule(rule) => self.rule_state(rule)?,
        };
        if !stands {
            return Ok(None);
        }
        while let Some(into) = self.merged_into(category)? {
            category = into;
        }
        Ok(Some(category))
    }

    /// The category that `category` was merged into, if it was.
    fn merged_into(&self, category: CategoryId) -> Result<Option<CategoryId>, StorageError> {
        Ok(self.tx.query_row(
            "SELECT merged_into_category_id FROM categories WHERE id = ?1",
            params![category.0],
            |row| Ok(row.get::<_, Option<i64>>(0)?.map(CategoryId)),
        )?)
    }

    /// The category `batch` replaced on `transaction`, with the transaction it was read on, as [`Journal::entry_of`] finds it. A batch whose category reached the transaction with neither an entry nor a carry is a journal shape the engine never writes, so the undo fails as an internal error that names both.
    fn replaced_by(
        &self,
        batch: BatchId,
        transaction: TransactionId,
    ) -> Result<(Category, TransactionId), StorageError> {
        let Some((replaced, holder)) = self.entry_of(batch, transaction)? else {
            return Err(StorageError::Internal(
                format!(
                    "batch {} set the category of transaction {} with no journal entry on it and no carry to it",
                    batch.0, transaction.0
                )
                .into(),
            ));
        };
        Ok((parse_category(replaced.as_deref())?, holder))
    }

    /// The old value, as JSON text, of the first entry `batch` wrote on the category of `transaction`, with the transaction that holds it: `transaction`, or, when the batch's category reached it by a carry, the one the category carried from, through every carry. `None` when the journal holds neither.
    fn entry_of(
        &self,
        batch: BatchId,
        mut transaction: TransactionId,
    ) -> Result<Option<(Option<String>, TransactionId)>, StorageError> {
        let mut seen = BTreeSet::new();
        while seen.insert(transaction) {
            let replaced: Option<Option<String>> = self
                .tx
                .query_row(
                    "SELECT old_value FROM journal_entries
                     WHERE batch_id = ?1 AND transaction_id = ?2 AND field = 'category'
                     ORDER BY id LIMIT 1",
                    params![batch.0, transaction.0],
                    |row| row.get(0),
                )
                .optional()?;
            if let Some(text) = replaced {
                return Ok(Some((text, transaction)));
            }
            let from: Option<i64> = self
                .tx
                .query_row(
                    "SELECT json_extract(new_value, '$.carried_from') FROM journal_entries
                     WHERE transaction_id = ?1 AND field = 'category'
                         AND json_extract(new_value, '$.set_by.batch') = ?2
                         AND json_extract(new_value, '$.carried_from') IS NOT NULL
                     ORDER BY id DESC LIMIT 1",
                    params![transaction.0, batch.0],
                    |row| row.get(0),
                )
                .optional()?;
            let Some(from) = from else {
                return Ok(None);
            };
            transaction = TransactionId(from);
        }
        Ok(None)
    }

    /// Whether the undo of `batch` stands once this undo of `target` is done: following the batches that undid it, each undo reverses the one before, and `target` is undone by this batch. This is the one test of whether a batch's change stands, which it does exactly when its undo does not: the walk back of a value ([`Journal::standing`], [`Journal::rule_standing`]), the later changes to a rule ([`Journal::rule_changed_since`]), and a category that is not shown any more ([`Journal::set_by`]) all use it.
    fn undo_stands(&self, target: BatchId, batch: BatchId) -> Result<bool, StorageError> {
        let mut stands = false;
        let mut next = batch;
        loop {
            let by = if next == target {
                Some(self.batch.0)
            } else {
                self.tx.query_row(
                    "SELECT undone_by_batch_id FROM batches WHERE id = ?1",
                    params![next.0],
                    |row| row.get::<_, Option<i64>>(0),
                )?
            };
            let Some(by) = by else {
                return Ok(stands);
            };
            stands = !stands;
            if by == self.batch.0 {
                return Ok(stands);
            }
            next = BatchId(by);
        }
    }

    /// Every category carried over after `target` by a batch not undone since, or by an undone exclusion of an import whose undo left the category there, read in one pass over the journal: for each transaction a category carried from, each transaction it carried to with the value carried, in the order written. A carry before `target` cannot hold the value `target` left, so an earlier carry of the same value is never followed, nor one an undo reversed.
    ///
    /// The bank can carry a category on from a transaction that got it from an exclusion, before the exclusion is undone. The undo can take the category back from that transaction but not from the one the bank carried it to. So a carry out of a transaction from which the undo of an exclusion took a category back later counts as a carry out of the transaction that exclusion took it from.
    fn carries_after(&self, target: BatchId) -> Result<Carries, StorageError> {
        let mut statement = self.tx.prepare(
            "WITH taken_back AS MATERIALIZED (
                 SELECT transaction_id, MAX(batch_id) AS batch FROM journal_entries
                 WHERE field = 'category' AND new_value IS NULL
                     AND batch_id IN (SELECT undone_by_batch_id FROM batches WHERE operation = 'exclude_import')
                 GROUP BY transaction_id
             )
             SELECT json_extract(new_value, '$.carried_from'), journal_entries.transaction_id, new_value,
                 taken_back.batch IS NOT NULL
             FROM journal_entries JOIN batches ON batches.id = journal_entries.batch_id
             LEFT JOIN taken_back ON taken_back.transaction_id = journal_entries.transaction_id
                 AND taken_back.batch > journal_entries.batch_id
             WHERE journal_entries.batch_id > ?1
                 AND (batches.undone_by_batch_id IS NULL OR batches.operation = 'exclude_import')
                 AND field = 'category' AND json_extract(new_value, '$.carried_from') IS NOT NULL
             ORDER BY journal_entries.id",
        )?;
        let rows = statement.query_map(params![target.0], |row| {
            Ok((
                TransactionId(row.get(0)?),
                TransactionId(row.get(1)?),
                row.get::<_, String>(2)?,
                row.get::<_, bool>(3)?,
            ))
        })?;
        let mut carries = Carries::new();
        // For each transaction from which the undo of an exclusion took a category back, each transaction it came from with the value carried.
        let mut passed: BTreeMap<TransactionId, Vec<TransactionId>> = BTreeMap::new();
        for row in rows {
            let (from, to, value, taken_back) = row?;
            let value = parse_category(Some(&value))?;
            let mut sources = vec![from];
            sources.extend(passed.get(&from).into_iter().flatten());
            for source in sources {
                if taken_back {
                    passed.entry(to).or_default().push(source);
                } else {
                    carries.entry(source).or_default().push((to, value));
                }
            }
        }
        Ok(carries)
    }

    /// The category of `transaction` and what set it.
    pub(super) fn category_of(&self, transaction: TransactionId) -> Result<Category, StorageError> {
        let (category, batch, rule): (Option<i64>, Option<i64>, Option<i64>) = self.tx.query_row(
            "SELECT category_id, category_set_by_batch_id, category_set_by_rule_id FROM transactions WHERE id = ?1",
            params![transaction.0],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?;
        Ok(category.map(CategoryId).zip(Setter::stored(batch, rule)))
    }

    /// Changes the category of `transaction` from `from` to `to`, with its journal entry. A category carried over from the transaction `carried_from` names it in the entry.
    pub(super) fn put_category(
        &mut self,
        transaction: TransactionId,
        from: Category,
        to: Category,
        carried_from: Option<TransactionId>,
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
        let mut new = category_json(to);
        if let (Some(value), Some(source)) = (new.as_mut(), carried_from) {
            value["carried_from"] = json!(source.0);
        }
        self.record(
            Record::Transaction(transaction),
            Some("category"),
            category_json(from).as_ref(),
            new.as_ref(),
        )
    }
}

#[cfg(test)]
mod tests;
