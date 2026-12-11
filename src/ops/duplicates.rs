//! The owner's mark of a duplicate the engine did not match (ADR-0006 decision 9, ADR-0025 decision 3).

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

#[cfg(test)]
mod tests;
