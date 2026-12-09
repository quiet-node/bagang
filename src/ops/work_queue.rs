//! Work queue (ADR-0025 decision 1, ADR-0004 decision 2): the transactions waiting for a category, oldest first. Each read is a line in the log (ADR-0003 decision 7), and the line holds no bank text.

use super::{Caller, OpError, PAGE, gone};
use crate::storage::{Database, QueueItem, StorageError, TransactionId};

/// The request of `work_queue`. Without a cursor the list starts at the oldest transaction.
#[derive(Debug, Default, serde::Serialize, serde::Deserialize, rmcp::schemars::JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
#[serde(deny_unknown_fields)]
pub(crate) struct WorkQueueRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) cursor: Option<TransactionId>,
}

/// The answer of `work_queue`: one page of transactions, the cursor of the next page if there is one, and how many transactions wait (ADR-0025 decision 10).
#[derive(Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct WorkQueue {
    pub(crate) transactions: Vec<QueueItem>,
    pub(crate) cursor: Option<TransactionId>,
    pub(crate) total: u64,
}

/// Lists the work queue, 50 transactions at a time, in date order, each with its description only in `bank_text` (ADR-0008 decisions 3 and 4). A read-only, sorter, or full key may read it (ADR-0025 decision 1).
pub(crate) async fn work_queue(
    database: &Database,
    caller: Caller,
    request: WorkQueueRequest,
) -> Result<WorkQueue, OpError> {
    let agent = match caller {
        Caller::Agent(agent) => agent,
        Caller::Owner => return Err(OpError::NotAllowed),
    };
    let (mut transactions, total) = database
        .read(move |reader| {
            // One more than a page tells whether a next page exists.
            let transactions = reader.work_queue(request.cursor, PAGE + 1)?;
            Ok::<_, StorageError>((transactions, reader.work_queue_total()?))
        })
        .await
        .map_err(gone)??;
    let cursor = if transactions.len() > PAGE {
        transactions.pop().map(|next| next.id)
    } else {
        None
    };
    tracing::info!(agent = %agent.name, op = "work_queue", count = transactions.len(), "read");
    Ok(WorkQueue {
        transactions,
        cursor,
        total,
    })
}

#[cfg(test)]
mod tests;
