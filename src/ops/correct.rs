//! Correct (ADR-0025 decisions 1 and 15, ADR-0004 decisions 3, 4 and 11): an agent changes the category of a transaction that already has one, or the category of a rule, stating the category it expects to replace.

use super::{Caller, OpError, gone};
use crate::storage::{
    Actor, BatchId, CategoryId, Database, KeyKind, Mode, NewBatch, Operation, Record, RuleId,
    TransactionId,
};

/// The request of `correct`: one correction, and `preview`, with which the change runs and is rolled back (ADR-0025 decision 14).
#[derive(Debug, serde::Serialize, serde::Deserialize, rmcp::schemars::JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
#[serde(deny_unknown_fields)]
pub(crate) struct CorrectRequest {
    pub(crate) correction: Correction,
    #[serde(default)]
    pub(crate) preview: bool,
}

/// One correction. Its scope is stated, with no default (ADR-0004 decision 3): this transaction only, or the rule, which carries the transactions it set. `expected` is the category the correction replaces; a correction whose record holds another is refused (ADR-0025 decision 15).
#[derive(
    Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize, rmcp::schemars::JsonSchema,
)]
#[schemars(crate = "rmcp::schemars")]
#[serde(tag = "scope", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Correction {
    /// This transaction only: it takes the category, set by the correction.
    Transaction {
        transaction: TransactionId,
        expected: CategoryId,
        category: CategoryId,
    },
    /// The rule: it takes the category, and so does every transaction whose current category it set.
    Rule {
        rule: RuleId,
        expected: CategoryId,
        category: CategoryId,
    },
}

/// The answer of `correct`: the batch, the record corrected, its category before and after, and how many transactions a rule's correction re-pointed. A preview gives the same answer with no batch, and so does a correction to the category the record already holds, which saves nothing.
#[derive(Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct Corrected {
    pub(crate) batch: Option<BatchId>,
    pub(crate) preview: bool,
    pub(crate) record: Record,
    pub(crate) from: CategoryId,
    pub(crate) to: CategoryId,
    pub(crate) moved: u64,
}

/// Corrects one category in a batch with the key as its actor. Only a full key may correct (ADR-0025 decision 1). A record whose current category is not the expected one is refused, so the call is safe to repeat (ADR-0025 decision 15). Any refusal saves nothing.
pub(crate) async fn correct(
    database: &Database,
    caller: Caller,
    request: CorrectRequest,
    now: jiff::Timestamp,
) -> Result<Corrected, OpError> {
    let key = match caller {
        Caller::Agent(agent) if agent.kind == KeyKind::Full => agent.id,
        Caller::Agent(_) | Caller::Owner => return Err(OpError::NotAllowed),
    };
    let mode = if request.preview {
        Mode::Preview
    } else {
        Mode::Save
    };
    let batch = NewBatch {
        actor: Actor::Agent(key),
        operation: Operation::Correct,
        now,
    };
    let correction = request.correction;
    let (batch, (record, from, to, moved)) = database
        .write(batch, mode, move |journal| match correction {
            Correction::Transaction {
                transaction,
                expected,
                category,
            } => journal
                .correct_transaction(transaction, expected, category)
                .map(|_| (Record::Transaction(transaction), expected, category, 0)),
            Correction::Rule {
                rule,
                expected,
                category,
            } => journal
                .correct_rule(rule, expected, category)
                .map(|moved| (Record::Rule(rule), expected, category, moved)),
        })
        .await
        .map_err(gone)??;
    Ok(Corrected {
        batch,
        preview: request.preview,
        record,
        from,
        to,
        moved,
    })
}

#[cfg(test)]
mod tests;
