//! Undo (ADR-0025 decisions 1 and 17 to 22, ADR-0003 decisions 5 and 8): an agent reverses one batch, named by its identifier, that an agent made with classify, correct, or undo.

use super::{Caller, OpError, gone};
use crate::storage::{Actor, BatchId, Database, KeyKind, Mode, NewBatch, Operation, Record};

/// The request of `undo`: the batch to undo, by its identifier. There is no default batch (ADR-0025 decision 18). With `preview`, the undo runs and is rolled back (ADR-0025 decision 14).
#[derive(Debug, serde::Serialize, serde::Deserialize, rmcp::schemars::JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
#[serde(deny_unknown_fields)]
pub(crate) struct UndoRequest {
    pub(crate) batch: BatchId,
    #[serde(default)]
    pub(crate) preview: bool,
}

/// The answer of `undo`: the batch the undo wrote, the batch it undid, how many records got their old value back, and each record left as it is because it changed after that batch. A preview gives the same answer with no batch, and so does an undo that found every record changed since, which saves nothing.
#[derive(Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct Undone {
    pub(crate) batch: Option<BatchId>,
    pub(crate) preview: bool,
    pub(crate) undid: BatchId,
    pub(crate) restored: u64,
    pub(crate) left: Vec<Record>,
}

/// Undoes one batch in a new batch with the key as its actor. Only a full key may undo (ADR-0025 decision 1), and only a batch an agent made with classify, correct, or undo (ADR-0025 decision 17). A batch already undone is refused with the batch that undid it, so the call is safe to repeat (ADR-0025 decision 15). Any refusal saves nothing.
pub(crate) async fn undo(
    database: &Database,
    caller: Caller,
    request: UndoRequest,
    now: jiff::Timestamp,
) -> Result<Undone, OpError> {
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
        operation: Operation::Undo,
        now,
    };
    let target = request.batch;
    let (batch, undone) = database
        .write(batch, mode, move |journal| journal.undo(target))
        .await
        .map_err(gone)??;
    Ok(Undone {
        batch,
        preview: request.preview,
        undid: target,
        restored: undone.restored,
        left: undone.left,
    })
}

#[cfg(test)]
mod tests;
