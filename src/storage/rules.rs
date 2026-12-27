//! Rules, the work queue, and what set a transaction's category (ADR-0004, ADR-0023 decisions 7, 28 and 29).

use super::history::ActorKind;
use super::journal::{BatchId, Journal, Record};
use super::{AccountId, Category, CategoryId, CategoryKind, Reader, StorageError, TransactionId};
use crate::bank_text::{BankText, MatchingText, RuleText};
use crate::money::Cents;
use rusqlite::{OptionalExtension, params};
use serde_json::json;

/// A rule's identifier.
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
pub(crate) struct RuleId(pub(crate) i64);

/// A rule in force: its category, and its merchant text in `bank_text` (ADR-0008 decision 4).
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct Rule {
    pub(crate) id: RuleId,
    pub(crate) category: CategoryId,
    pub(crate) bank_text: BankText,
}

/// Whether a transaction is still pending or has posted.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum State {
    Pending,
    Posted,
}

/// A transaction waiting in the work queue, with its description only in `bank_text`.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct QueueItem {
    pub(crate) id: TransactionId,
    pub(crate) account: AccountId,
    pub(crate) amount: Cents,
    pub(crate) posted_date: jiff::civil::Date,
    pub(crate) state: State,
    pub(crate) bank_text: BankText,
}

/// Why a transaction has its category (ADR-0025 decision 23). It carries none of the transaction's own facts.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct Explanation {
    pub(crate) transaction: TransactionId,
    pub(crate) category: Option<Category>,
    pub(crate) set_by: Option<SetBy>,
}

/// What set a category, and who set it and when: the rule with its merchant text and the batch that made the rule, or the batch of a direct change.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SetBy {
    Rule {
        rule: RuleId,
        bank_text: BankText,
        batch: BatchId,
        actor: ActorKind,
        agent: Option<String>,
        at: jiff::Timestamp,
    },
    Change {
        batch: BatchId,
        actor: ActorKind,
        agent: Option<String>,
        at: jiff::Timestamp,
    },
}

/// What one classification did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Classified {
    /// The transaction already had a category, so nothing changed, a rule asked for included.
    Skipped,
    /// The transaction took the category, set by this batch.
    Direct,
    /// The rule was made, and the transaction took its category, set by the rule. [`Journal::sweep_queue`] then gives it the rest of the queue it matches.
    Rule { id: RuleId },
    /// The rule that an earlier classification of this batch made with the same text and category set the transaction's category.
    SameRule { id: RuleId },
}

/// What sets a category: the batch of a direct change, or a rule.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Setter {
    Batch(BatchId),
    Rule(RuleId),
}

impl Setter {
    /// The stored columns: the batch, then the rule.
    fn columns(self) -> (Option<i64>, Option<i64>) {
        match self {
            Self::Batch(batch) => (Some(batch.0), None),
            Self::Rule(rule) => (None, Some(rule.0)),
        }
    }

    /// The journal value: `{"batch": 3}` or `{"rule": 2}`.
    fn json(self) -> serde_json::Value {
        match self {
            Self::Batch(batch) => json!({"batch": batch.0}),
            Self::Rule(rule) => json!({"rule": rule.0}),
        }
    }

    /// What set the category stored in these columns, if both are not empty.
    pub(super) fn stored(batch: Option<i64>, rule: Option<i64>) -> Option<Self> {
        match (batch, rule) {
            (Some(batch), _) => Some(Self::Batch(BatchId(batch))),
            (None, Some(rule)) => Some(Self::Rule(RuleId(rule))),
            (None, None) => None,
        }
    }
}

/// A count stored as SQLite's `i64`, as `u64`.
fn count(value: i64) -> Result<u64, StorageError> {
    u64::try_from(value).map_err(|error| StorageError::Internal(Box::new(error)))
}

/// A page size, as SQLite's `i64`.
fn limit(limit: usize) -> Result<i64, StorageError> {
    i64::try_from(limit).map_err(|error| StorageError::Internal(Box::new(error)))
}

impl Reader<'_> {
    /// At most `limit` transactions of the work queue in date order, oldest first, starting at the transaction `from` when given.
    pub(crate) fn work_queue(
        &self,
        from: Option<TransactionId>,
        limit_to: usize,
    ) -> Result<Vec<QueueItem>, StorageError> {
        let mut statement = self.conn.prepare(
            "SELECT id, account_id, amount, posted_date, state, description FROM work_queue
             WHERE ?1 IS NULL OR (posted_date, id) >= (SELECT posted_date, id FROM transactions WHERE id = ?1)
             ORDER BY posted_date, id LIMIT ?2",
        )?;
        let rows =
            statement.query_map(params![from.map(|from| from.0), limit(limit_to)?], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, String>(5)?,
                ))
            })?;
        rows.map(|row| {
            let (id, account, amount, posted_date, state, description) = row?;
            Ok(QueueItem {
                id: TransactionId(id),
                account: AccountId(account),
                amount: Cents::new(amount),
                posted_date: posted_date
                    .parse()
                    .map_err(|error| StorageError::Internal(Box::new(error)))?,
                state: match state.as_str() {
                    "pending" => State::Pending,
                    "posted" => State::Posted,
                    _ => {
                        return Err(StorageError::Internal(
                            "a transaction has an unknown state".into(),
                        ));
                    }
                },
                bank_text: BankText::new(description),
            })
        })
        .collect()
    }

    /// How many transactions the work queue holds.
    pub(crate) fn work_queue_total(&self) -> Result<u64, StorageError> {
        count(
            self.conn
                .query_row("SELECT count(*) FROM work_queue", [], |row| row.get(0))?,
        )
    }

    /// At most `limit` rules in force, in the order made, starting at the rule `from` when given.
    pub(crate) fn rules(
        &self,
        from: Option<RuleId>,
        limit_to: usize,
    ) -> Result<Vec<Rule>, StorageError> {
        let mut statement = self.conn.prepare(
            "SELECT id, category_id, text FROM rules
             WHERE undone_by_batch_id IS NULL AND id >= ?1
             ORDER BY id LIMIT ?2",
        )?;
        let from = from.map_or(i64::MIN, |rule| rule.0);
        let rows = statement.query_map(params![from, limit(limit_to)?], |row| {
            Ok(Rule {
                id: RuleId(row.get(0)?),
                category: CategoryId(row.get(1)?),
                bank_text: BankText::new(row.get(2)?),
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// How many rules are in force.
    pub(crate) fn rules_total(&self) -> Result<u64, StorageError> {
        count(self.conn.query_row(
            "SELECT count(*) FROM rules WHERE undone_by_batch_id IS NULL",
            [],
            |row| row.get(0),
        )?)
    }

    /// Why `transaction` has its category, or `None` when no transaction has this identifier.
    pub(crate) fn explain(
        &self,
        transaction: TransactionId,
    ) -> Result<Option<Explanation>, StorageError> {
        let found = self
            .conn
            .query_row(
                "SELECT categories.id, categories.name, categories.kind,
                        category_set_by_batch_id, category_set_by_rule_id, rules.text, rules.created_batch_id
                 FROM transactions
                 LEFT JOIN categories ON categories.id = transactions.category_id
                 LEFT JOIN rules ON rules.id = transactions.category_set_by_rule_id
                 WHERE transactions.id = ?1",
                params![transaction.0],
                |row| {
                    Ok((
                        row.get::<_, Option<i64>>(0)?,
                        row.get::<_, Option<String>>(1)?,
                        row.get::<_, Option<String>>(2)?,
                        row.get::<_, Option<i64>>(3)?,
                        row.get::<_, Option<i64>>(4)?,
                        row.get::<_, Option<String>>(5)?,
                        row.get::<_, Option<i64>>(6)?,
                    ))
                },
            )
            .optional()?;
        let Some((id, name, kind, batch, rule, text, rule_batch)) = found else {
            return Ok(None);
        };
        let category = match (id, name, kind) {
            (Some(id), Some(name), Some(kind)) => Some(Category {
                id: CategoryId(id),
                name,
                kind: CategoryKind::stored(&kind)?,
            }),
            _ => None,
        };
        let set_by = match (Setter::stored(batch, rule), text, rule_batch) {
            (Some(Setter::Batch(batch)), _, _) => {
                let (actor, agent, at) = self.batch_facts(batch)?;
                Some(SetBy::Change {
                    batch,
                    actor,
                    agent,
                    at,
                })
            }
            (Some(Setter::Rule(rule)), Some(text), Some(rule_batch)) => {
                let batch = BatchId(rule_batch);
                let (actor, agent, at) = self.batch_facts(batch)?;
                Some(SetBy::Rule {
                    rule,
                    bank_text: BankText::new(text),
                    batch,
                    actor,
                    agent,
                    at,
                })
            }
            _ => None,
        };
        Ok(Some(Explanation {
            transaction,
            category,
            set_by,
        }))
    }

    /// Who made `batch`, the key's name when an agent made it, and when.
    fn batch_facts(
        &self,
        batch: BatchId,
    ) -> Result<(ActorKind, Option<String>, jiff::Timestamp), StorageError> {
        let (actor, agent, at): (String, Option<String>, i64) = self.conn.query_row(
            "SELECT batches.actor, keys.name, batches.created_at
             FROM batches LEFT JOIN keys ON keys.id = batches.agent_key_id
             WHERE batches.id = ?1",
            params![batch.0],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?;
        let at = jiff::Timestamp::from_millisecond(at)
            .map_err(|error| StorageError::Internal(Box::new(error)))?;
        Ok((ActorKind::stored(&actor)?, agent, at))
    }
}

impl Journal<'_> {
    /// The kind of `category` when it is offered: it exists and is not merged into another.
    pub(crate) fn offered_category(
        &self,
        category: CategoryId,
    ) -> Result<CategoryKind, StorageError> {
        let kind: Option<String> = self
            .tx
            .query_row(
                "SELECT kind FROM categories WHERE id = ?1 AND merged_into_category_id IS NULL",
                params![category.0],
                |row| row.get(0),
            )
            .optional()?;
        match kind {
            Some(kind) => CategoryKind::stored(&kind),
            None => Err(StorageError::CategoryNotFound(category)),
        }
    }

    /// Classifies `transaction` of the work queue into `category`, an offered category, with its journal entry (ADR-0004 decisions 3 and 4). With `merchant`, it makes a rule of that text and the category, and the transaction takes the category set by the rule; the caller sweeps the rest of the queue with [`Journal::sweep_queue`] once every transaction of the call has its own classification. A transaction that has a category is skipped, with its rule. A transaction that is not in the queue is refused.
    pub(crate) fn classify(
        &mut self,
        transaction: TransactionId,
        category: CategoryId,
        merchant: Option<&BankText>,
    ) -> Result<Classified, StorageError> {
        let found: Option<(Option<i64>, String, bool)> = self
            .tx
            .query_row(
                "SELECT category_id, description, EXISTS (SELECT 1 FROM work_queue WHERE work_queue.id = transactions.id)
                 FROM transactions WHERE id = ?1",
                params![transaction.0],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        let description = match found {
            Some((Some(_), _, _)) => return Ok(Classified::Skipped),
            Some((None, description, true)) => description,
            Some((None, _, false)) | None => {
                return Err(StorageError::TransactionNotInQueue(transaction));
            }
        };
        let Some(merchant) = merchant else {
            let batch = self.batch();
            self.set_category(transaction, category, Setter::Batch(batch), None)?;
            return Ok(Classified::Direct);
        };
        let rule_text =
            RuleText::new(merchant.as_received()).map_err(|_| StorageError::RuleTextTooShort)?;
        if !BankText::new(description).matches(&rule_text) {
            return Err(StorageError::RuleTextDoesNotMatch(transaction));
        }
        let existing: Option<(i64, i64, i64)> = self
            .tx
            .query_row(
                "SELECT id, category_id, created_batch_id FROM rules
                 WHERE folded_text = ?1 AND undone_by_batch_id IS NULL",
                params![rule_text.folded()],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        if let Some((existing, held_category, made_in)) = existing {
            let existing = RuleId(existing);
            // A rule this batch made: the same merchant text named again in the same call.
            if made_in == self.batch().0 {
                if held_category != category.0 {
                    return Err(StorageError::RuleCategoryConflict(existing));
                }
                self.set_category(transaction, category, Setter::Rule(existing), None)?;
                return Ok(Classified::SameRule { id: existing });
            }
            return Err(StorageError::RuleExists(existing));
        }
        let text = rule_text.text().as_received();
        self.tx.execute(
            "INSERT INTO rules (text, folded_text, category_id, created_batch_id) VALUES (?1, ?2, ?3, ?4)",
            params![text, rule_text.folded(), category.0, self.batch().0],
        )?;
        let rule = RuleId(self.tx.last_insert_rowid());
        let row = json!({"text": text, "category": category.0});
        self.record(Record::Rule(rule), None, None, Some(&row))?;
        self.set_category(transaction, category, Setter::Rule(rule), None)?;
        Ok(Classified::Rule { id: rule })
    }

    /// Classifies each transaction left in the work queue that one of the rules `made` matches, in date order (ADR-0004 decision 10). Among every rule in force that matches it, the longest text wins and on a tie the older rule, as for a new transaction (ADR-0004 decision 1). Returns each rule that classified a transaction, whether of `made` or older, with its category and how many it classified, in the order each first classified one.
    ///
    /// With Q transactions in the queue and R rules in force, the sweep builds Q matching forms, one for each transaction, and R, one for each rule, then makes at most Q × R substring tests: O(Q × L + Q × R × L) for texts of length L. Folding a transaction's text again for each rule it is tested against would build Q × R matching forms, each one allocated.
    pub(crate) fn sweep_queue(
        &mut self,
        made: &[RuleId],
    ) -> Result<Vec<(RuleId, CategoryId, u64)>, StorageError> {
        let mut counts: Vec<(RuleId, CategoryId, u64)> = Vec::new();
        if made.is_empty() {
            return Ok(counts);
        }
        let rules = self.rules_by_precedence()?;
        for (transaction, description) in self.queue()? {
            let mut matching = rules
                .iter()
                .filter(|(_, _, text)| description.matches(text));
            let Some((rule, category, _)) = matching.clone().next() else {
                continue;
            };
            if !matching.any(|(id, _, _)| made.contains(id)) {
                continue;
            }
            self.set_category(transaction, *category, Setter::Rule(*rule), None)?;
            match counts.iter_mut().find(|(id, _, _)| id == rule) {
                Some((_, _, count)) => {
                    *count = count.checked_add(1).ok_or_else(|| {
                        StorageError::Internal("a rule's count overflowed".into())
                    })?;
                }
                None => counts.push((*rule, *category, 1)),
            }
        }
        Ok(counts)
    }

    /// Gives each of `transactions` that has no category the category of the rule in force it matches, with the rule as what set it: the longest text wins, and on a tie the older rule (ADR-0004 decision 1). Returns how many it classified.
    ///
    /// Call it for new transactions only, once the category of a pending transaction has carried over (ADR-0023 decision 28). A file import calls it inside its batch, as the provider sync does.
    ///
    /// With T transactions and R rules in force, it builds T matching forms, one for each transaction, and R, one for each rule, then makes at most T × R substring tests: O(T × L + T × R × L) for texts of length L. Folding a transaction's text again for each rule it is tested against would build T × R matching forms, each one allocated.
    pub(crate) fn apply_rules(
        &mut self,
        transactions: &[TransactionId],
    ) -> Result<usize, StorageError> {
        let rules = self.rules_by_precedence()?;
        let mut classified = 0;
        for transaction in transactions {
            let (category, description): (Option<i64>, String) = self.tx.query_row(
                "SELECT category_id, description FROM transactions WHERE id = ?1",
                params![transaction.0],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?;
            if category.is_some() {
                continue;
            }
            let description = BankText::new(description).matching();
            let matched = rules.iter().find(|(_, _, text)| description.matches(text));
            if let Some((rule, category, _)) = matched {
                self.set_category(*transaction, *category, Setter::Rule(*rule), None)?;
                classified += 1;
            }
        }
        Ok(classified)
    }

    /// The rules in force, each with its category and text, in the order they take precedence: the longest matching form first, and on a tie the older rule.
    fn rules_by_precedence(&self) -> Result<Vec<(RuleId, CategoryId, RuleText)>, StorageError> {
        let mut statement = self.tx.prepare(
            "SELECT id, category_id, text FROM rules WHERE undone_by_batch_id IS NULL
             ORDER BY length(folded_text) DESC, id",
        )?;
        let rows = statement.query_map([], |row| {
            Ok((
                RuleId(row.get(0)?),
                CategoryId(row.get(1)?),
                RuleText::stored(row.get(2)?),
            ))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Every transaction of the work queue with its description in its matching form, in date order.
    fn queue(&self) -> Result<Vec<(TransactionId, MatchingText)>, StorageError> {
        let mut statement = self
            .tx
            .prepare("SELECT id, description FROM work_queue ORDER BY posted_date, id")?;
        let rows = statement.query_map([], |row| {
            Ok((
                TransactionId(row.get(0)?),
                BankText::new(row.get(1)?).matching(),
            ))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Gives `transaction`, which has no category, the category `category` set by `setter`, with its journal entry. A category carried over from the transaction `carried_from`, a pending one it replaced (ADR-0023 decision 28) or a copy whose link moved to it (ADR-0006 decision 11), names it.
    pub(super) fn set_category(
        &mut self,
        transaction: TransactionId,
        category: CategoryId,
        setter: Setter,
        carried_from: Option<TransactionId>,
    ) -> Result<(), StorageError> {
        let (batch, rule) = setter.columns();
        self.tx.execute(
            "UPDATE transactions SET category_id = ?1, category_set_by_batch_id = ?2, category_set_by_rule_id = ?3
             WHERE id = ?4",
            params![category.0, batch, rule, transaction.0],
        )?;
        let mut value = json!({"category": category.0, "set_by": setter.json()});
        if let Some(pending) = carried_from {
            value["carried_from"] = json!(pending.0);
        }
        self.record(
            Record::Transaction(transaction),
            Some("category"),
            None,
            Some(&value),
        )
    }
}

#[cfg(test)]
mod tests;
