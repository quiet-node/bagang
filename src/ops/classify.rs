//! Classify (ADR-0025 decision 1, ADR-0004 decisions 3, 4, 8 and 10): an agent assigns categories to transactions in the work queue, each for this transaction only or for the merchant from now on.

use super::{Caller, OpError, gone};
use crate::bank_text::BankText;
use crate::storage::{
    Actor, BatchId, CategoryId, CategoryKind, Classified as Done, Database, KeyKind, Mode,
    NewBatch, Operation, RuleId, StorageError, TransactionId,
};

/// The most transactions one call carries (ADR-0025 decision 11).
const CALL_LIMIT: usize = 50;

/// The request of `classify`. With `preview`, the change runs and is rolled back (ADR-0025 decision 14).
#[derive(Debug, serde::Serialize, serde::Deserialize, rmcp::schemars::JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
#[serde(deny_unknown_fields)]
pub(crate) struct ClassifyRequest {
    pub(crate) transactions: Vec<Classification>,
    #[serde(default)]
    pub(crate) preview: bool,
}

/// One classification. Its scope is stated, with no default (ADR-0004 decision 3): this transaction only, or the merchant from now on, which makes a rule of `merchant_text`.
#[derive(
    Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize, rmcp::schemars::JsonSchema,
)]
#[schemars(crate = "rmcp::schemars")]
#[serde(tag = "scope", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Classification {
    /// This transaction only.
    Transaction {
        transaction: TransactionId,
        category: CategoryId,
    },
    /// The merchant from now on: a rule of `merchant_text`, which the transaction's description must contain.
    Merchant {
        transaction: TransactionId,
        category: CategoryId,
        merchant_text: BankText,
    },
}

impl Classification {
    fn parts(&self) -> (TransactionId, CategoryId, Option<&BankText>) {
        match self {
            Self::Transaction {
                transaction,
                category,
            } => (*transaction, *category, None),
            Self::Merchant {
                transaction,
                category,
                merchant_text,
            } => (*transaction, *category, Some(merchant_text)),
        }
    }
}

/// The answer of `classify`: the batch, the transactions classified for themselves only, the rules made with how many transactions each classified, the rules already in force with how many transactions each classified in the call's sweep, and the transactions skipped because they already had a category. A preview gives the same answer with no batch.
#[derive(Debug, Default, PartialEq, Eq, serde::Serialize)]
pub(crate) struct Classified {
    pub(crate) batch: Option<BatchId>,
    pub(crate) preview: bool,
    pub(crate) classified: Vec<TransactionId>,
    pub(crate) rules: Vec<CreatedRule>,
    pub(crate) rules_in_force: Vec<RuleInForce>,
    pub(crate) skipped: Vec<Skipped>,
}

/// A rule the call made: the transactions it was asked with, its category, and how many transactions of the work queue it classified, those among them. Classifications of one call that name the same merchant text and category make one rule.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct CreatedRule {
    pub(crate) id: RuleId,
    pub(crate) transactions: Vec<TransactionId>,
    pub(crate) category: CategoryId,
    pub(crate) classified: u64,
}

/// A rule in force before the call, with its category and how many transactions of the work queue it classified when a rule of the call swept the queue: those transactions match a rule of the call, and this rule's longer text, or older rule on a tie, takes precedence (ADR-0004 decisions 1 and 10).
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct RuleInForce {
    pub(crate) id: RuleId,
    pub(crate) category: CategoryId,
    pub(crate) classified: u64,
}

/// A transaction that already had a category, so it was left as it was, with the rule asked for with it, if any (ADR-0025 decision 15).
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct Skipped {
    pub(crate) transaction: TransactionId,
    pub(crate) rule_skipped: bool,
}

/// Classifies up to 50 transactions of the work queue in one batch with the key as its actor. A sorter or full key may classify; a sorter only into spending and income categories (ADR-0025 decision 1). A transaction that already has a category is skipped and reported, so the call is safe to repeat (ADR-0025 decision 15). Any refusal saves nothing.
pub(crate) async fn classify(
    database: &Database,
    caller: Caller,
    request: ClassifyRequest,
    now: jiff::Timestamp,
) -> Result<Classified, OpError> {
    let (key, kind) = match caller {
        Caller::Agent(agent) if matches!(agent.kind, KeyKind::Sorter | KeyKind::Full) => {
            (agent.id, agent.kind)
        }
        Caller::Agent(_) | Caller::Owner => return Err(OpError::NotAllowed),
    };
    if request.transactions.len() > CALL_LIMIT {
        return Err(OpError::TooManyTransactions);
    }
    let mode = if request.preview {
        Mode::Preview
    } else {
        Mode::Save
    };
    let batch = NewBatch {
        actor: Actor::Agent(key),
        operation: Operation::Classify,
        now,
    };
    let preview = request.preview;
    let (batch, mut answer) = database
        .write(batch, mode, move |journal| {
            for classification in &request.transactions {
                let (_, category, _) = classification.parts();
                let category_kind = journal.offered_category(category)?;
                if kind == KeyKind::Sorter && category_kind == CategoryKind::Transfer {
                    return Err(OpError::TransferNeedsFullKey { category });
                }
            }
            let mut answer = Classified::default();
            for classification in &request.transactions {
                let (transaction, category, merchant) = classification.parts();
                let done = match journal.classify(transaction, category, merchant) {
                    Err(StorageError::RuleCategoryConflict(rule)) => {
                        let first = answer
                            .rules
                            .iter()
                            .find(|made| made.id == rule)
                            .and_then(|made| made.transactions.first().copied())
                            .ok_or_else(|| {
                                OpError::Internal(
                                    "a rule of this call has no classification".into(),
                                )
                            })?;
                        return Err(OpError::MerchantCategoryConflict {
                            first,
                            second: transaction,
                        });
                    }
                    done => done?,
                };
                match done {
                    Done::Skipped => answer.skipped.push(Skipped {
                        transaction,
                        rule_skipped: merchant.is_some(),
                    }),
                    Done::Direct => answer.classified.push(transaction),
                    Done::Rule { id } => answer.rules.push(CreatedRule {
                        id,
                        transactions: vec![transaction],
                        category,
                        classified: 1,
                    }),
                    Done::SameRule { id } => {
                        let made = answer
                            .rules
                            .iter_mut()
                            .find(|made| made.id == id)
                            .ok_or_else(|| {
                                OpError::Internal("a rule of this call was not reported".into())
                            })?;
                        made.transactions.push(transaction);
                        made.classified = made
                            .classified
                            .checked_add(1)
                            .ok_or_else(|| OpError::Internal("a rule's count overflowed".into()))?;
                    }
                }
            }
            // Each transaction of the call has taken its own classification; the new rules then sort the rest of the queue, where an older rule in force can take precedence.
            let made: Vec<RuleId> = answer.rules.iter().map(|rule| rule.id).collect();
            for (id, category, swept) in journal.sweep_queue(&made)? {
                match answer.rules.iter_mut().find(|rule| rule.id == id) {
                    Some(rule) => {
                        rule.classified = rule
                            .classified
                            .checked_add(swept)
                            .ok_or_else(|| OpError::Internal("a rule's count overflowed".into()))?;
                    }
                    None => {
                        if kind == KeyKind::Sorter
                            && journal.offered_category(category)? == CategoryKind::Transfer
                        {
                            return Err(OpError::TransferNeedsFullKey { category });
                        }
                        answer.rules_in_force.push(RuleInForce {
                            id,
                            category,
                            classified: swept,
                        });
                    }
                }
            }
            Ok::<_, OpError>(answer)
        })
        .await
        .map_err(gone)??;
    answer.batch = batch;
    answer.preview = preview;
    Ok(answer)
}

#[cfg(test)]
mod tests;
