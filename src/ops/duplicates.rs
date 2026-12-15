//! The owner's mark of a duplicate the engine did not match, and the owner's separation of two purchases a mark joined through bank link moves (ADR-0006 decision 9, ADR-0025 decision 3).

use super::{Caller, OpError, gone, owner_only};
use crate::storage::{Actor, BatchId, Database, Mode, NewBatch, Operation, TransactionId};

/// The request of `mark_duplicate`: the transaction to mark, and the counted transaction it duplicates, which is kept.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct MarkDuplicateRequest {
    pub(crate) transaction: TransactionId,
    pub(crate) of: TransactionId,
}

/// The answer of `mark_duplicate`: false when the transaction was marked as a duplicate of the same transaction already, and nothing changed; and the owner batch that marked it, which the owner undo command names, or none when nothing changed.
#[derive(Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct MarkedDuplicate {
    pub(crate) marked: bool,
    pub(crate) batch: Option<BatchId>,
}

/// Marks one transaction as a duplicate of another in one owner batch: its row, category, and links are kept, and it is no longer counted (ADR-0006 decision 9). The transaction marked must be posted, and the transaction kept must be counted; they may be in different accounts and of different amounts. Marking it again as a duplicate of the same transaction changes nothing and writes no batch. The owner undo command undoes the batch. An owner command.
pub(crate) async fn mark_duplicate(
    database: &Database,
    caller: Caller,
    request: MarkDuplicateRequest,
    now: jiff::Timestamp,
) -> Result<MarkedDuplicate, OpError> {
    owner_only(&caller)?;
    let batch = NewBatch {
        actor: Actor::Owner,
        operation: Operation::MarkDuplicate,
        now,
    };
    let (batch, marked) = database
        .write(batch, Mode::Save, move |journal| {
            journal.mark_duplicate(request.transaction, request.of)
        })
        .await
        .map_err(gone)??;
    Ok(MarkedDuplicate { marked, batch })
}

/// The request of `separate_purchases`: the transaction marked as a duplicate, and the transaction its mark leads to through bank link moves, which the owner confirms is a separate purchase.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SeparatePurchasesRequest {
    pub(crate) transaction: TransactionId,
    pub(crate) from: TransactionId,
}

/// The answer of `separate_purchases`: false when the transaction was marked as a duplicate of none, and nothing changed; and the owner batch that ended the mark, which the owner undo command names, or none when nothing changed.
#[derive(Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct Separated {
    pub(crate) separated: bool,
    pub(crate) batch: Option<BatchId>,
}

/// Ends the duplicate mark of a transaction in one owner batch, on the owner's word that it and the transaction its mark leads to through bank link moves made after the mark are two purchases, so both are counted (ADR-0006 decision 9). Refused while the count would then count a purchase more often than the live source that reports the most of its copies, as the owner's undo of the mark is. A transaction marked as a duplicate of none changes nothing and writes no batch. The owner undo command undoes the batch, which marks the transaction again. An owner command.
pub(crate) async fn separate_purchases(
    database: &Database,
    caller: Caller,
    request: SeparatePurchasesRequest,
    now: jiff::Timestamp,
) -> Result<Separated, OpError> {
    owner_only(&caller)?;
    let batch = NewBatch {
        actor: Actor::Owner,
        operation: Operation::SeparatePurchases,
        now,
    };
    let (batch, separated) = database
        .write(batch, Mode::Save, move |journal| {
            journal.separate_purchases(request.transaction, request.from)
        })
        .await
        .map_err(gone)??;
    Ok(Separated { separated, batch })
}

#[cfg(test)]
mod tests;
