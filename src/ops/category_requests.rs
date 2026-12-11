//! Owner commands on category requests (ADR-0009 decision 3, ADR-0025 decisions 2 and 3): list, approve, and decline held requests. They run on the owner socket only; no key of any kind approves.

use super::{Caller, OpError, PAGE, gone, owner_only};
use crate::storage::{
    Actor, BatchId, Category, CategoryRequest, CategoryRequestId, Database, Merged, Mode, NewBatch,
    Operation, StorageError,
};

/// The request of `list_category_requests`. Without a cursor the list starts at the first request.
#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ListCategoryRequests {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) cursor: Option<CategoryRequestId>,
}

/// The answer of `list_category_requests`: one page, the cursor of the next page if there is one, and how many requests exist (ADR-0025 decision 10).
#[derive(Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct CategoryRequestList {
    pub(crate) requests: Vec<CategoryRequest>,
    pub(crate) cursor: Option<CategoryRequestId>,
    pub(crate) total: u64,
}

/// The request of `approve_category_request` and `decline_category_request`: the request, by its identifier.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct AnswerCategoryRequest {
    pub(crate) id: CategoryRequestId,
}

/// The answer of `approve_category_request`: the category as the change left it, what a merge moved into it, and the owner batch that applied it.
#[derive(Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct Approved {
    pub(crate) id: CategoryRequestId,
    pub(crate) category: Category,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) merged: Option<Merged>,
    pub(crate) batch: BatchId,
}

/// The answer of `decline_category_request`: the owner batch that recorded the answer.
#[derive(Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct Declined {
    pub(crate) id: CategoryRequestId,
    pub(crate) batch: BatchId,
}

/// Lists the category requests, 50 at a time in the order made, each with its state at `now`. An owner command.
pub(crate) async fn list_category_requests(
    database: &Database,
    caller: Caller,
    request: ListCategoryRequests,
    now: jiff::Timestamp,
) -> Result<CategoryRequestList, OpError> {
    owner_only(&caller)?;
    let (mut requests, total) = database
        .read(move |reader| {
            // One more than a page tells whether a next page exists.
            let requests = reader.category_requests(request.cursor, PAGE + 1, now)?;
            Ok::<_, StorageError>((requests, reader.category_requests_total()?))
        })
        .await
        .map_err(gone)??;
    let cursor = if requests.len() > PAGE {
        requests.pop().map(|next| next.id)
    } else {
        None
    };
    Ok(CategoryRequestList {
        requests,
        cursor,
        total,
    })
}

/// Approves a waiting request and applies its change, in one batch with the owner as its actor (ADR-0009 decision 5). A request whose categories changed since it was made, or that cannot apply now, is refused and stays waiting. An owner command.
pub(crate) async fn approve_category_request(
    database: &Database,
    caller: Caller,
    request: AnswerCategoryRequest,
    now: jiff::Timestamp,
) -> Result<Approved, OpError> {
    owner_only(&caller)?;
    let id = request.id;
    let batch = NewBatch {
        actor: Actor::Owner,
        operation: Operation::ApproveCategoryRequest,
        now,
    };
    let (batch, approval) = database
        .write(batch, Mode::Save, move |journal| {
            journal.approve_category_request(id)
        })
        .await
        .map_err(gone)??;
    Ok(Approved {
        id,
        category: approval.category,
        merged: approval.merged,
        batch: saved(batch)?,
    })
}

/// Declines a waiting request, in one batch with the owner as its actor. An owner command.
pub(crate) async fn decline_category_request(
    database: &Database,
    caller: Caller,
    request: AnswerCategoryRequest,
    now: jiff::Timestamp,
) -> Result<Declined, OpError> {
    owner_only(&caller)?;
    let id = request.id;
    let batch = NewBatch {
        actor: Actor::Owner,
        operation: Operation::DeclineCategoryRequest,
        now,
    };
    let (batch, ()) = database
        .write(batch, Mode::Save, move |journal| {
            journal.decline_category_request(id)
        })
        .await
        .map_err(gone)??;
    Ok(Declined {
        id,
        batch: saved(batch)?,
    })
}

/// The batch of an answer, which always writes journal entries and so is always saved.
fn saved(batch: Option<BatchId>) -> Result<BatchId, OpError> {
    batch.ok_or_else(|| OpError::Internal("an answer saved no batch".into()))
}

#[cfg(test)]
mod tests;
