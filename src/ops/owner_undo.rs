//! The owner undo command (ADR-0025 decisions 3 and 20, ADR-0003 decisions 5 and 8): the owner reverses one owner batch, named by its identifier, where the batch's record allows it.

use super::{Caller, OpError, gone, owner_only};
use crate::storage::{Actor, BatchId, Database, Mode, NewBatch, Operation, Record};

/// The request of `owner_undo`: the batch to undo, by its identifier. There is no default batch (ADR-0025 decision 18), and an owner command takes no preview flag (ADR-0025 decision 14).
#[derive(Debug, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct OwnerUndoRequest {
    pub(crate) batch: BatchId,
}

/// The answer of `owner_undo`: the batch the undo wrote, the batch it undid, how many records got their old value back, and each record left as it is because it changed after that batch. An undo that found every record changed since saves nothing and gives no batch.
#[derive(Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct OwnerUndone {
    pub(crate) batch: Option<BatchId>,
    pub(crate) undid: BatchId,
    pub(crate) restored: u64,
    pub(crate) left: Vec<Record>,
}

/// Undoes one owner batch in a new owner batch: the exclusion of an import (ADR-0024 decision 14), the closing of an account (ADR-0024 decision 13), a duplicate mark or the separation of two purchases (ADR-0006 decision 9), or the approved rename, merge, or change of kind of a category (ADR-0009 decision 5). Every other batch is refused, as ADR-0003 decision 8 and ADR-0025 decisions 19 and 20 set out. A batch already undone is refused with the batch that undid it, so the command is safe to repeat. An owner command.
pub(crate) async fn owner_undo(
    database: &Database,
    caller: Caller,
    request: OwnerUndoRequest,
    now: jiff::Timestamp,
) -> Result<OwnerUndone, OpError> {
    owner_only(&caller)?;
    let batch = NewBatch {
        actor: Actor::Owner,
        operation: Operation::Undo,
        now,
    };
    let target = request.batch;
    let (batch, undone) = database
        .write(batch, Mode::Save, move |journal| journal.owner_undo(target))
        .await
        .map_err(gone)??;
    Ok(OwnerUndone {
        batch,
        undid: target,
        restored: undone.restored,
        left: undone.left,
    })
}

#[cfg(test)]
mod tests;
