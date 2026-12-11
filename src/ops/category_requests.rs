//! Owner commands on category requests (ADR-0009 decision 3, ADR-0025 decisions 2 and 3): list, approve, and decline held requests. They run on the owner socket only; no key of any kind approves.
//!
//! The client's own dialog is the other path an answer comes by (ADR-0009 decision 2): the MCP adapter asks the question the engine wrote for a request it has just held, and passes on accept or decline for that request alone.

use super::{Caller, OpError, PAGE, gone, owner_only};
use crate::storage::{
    Actor, AnsweredBy, BatchId, Category, CategoryChange, CategoryKind, CategoryRequest,
    CategoryRequestId, Database, KeyKind, Merged, Mode, NewBatch, Operation, RequestState,
    StorageError,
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
            journal.approve_category_request(id, AnsweredBy::OwnerCommand)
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
            journal.decline_category_request(id, AnsweredBy::OwnerCommand)
        })
        .await
        .map_err(gone)??;
    Ok(Declined {
        id,
        batch: saved(batch)?,
    })
}

/// The owner's answer in the client's own dialog (ADR-0009 decision 2). Cancel, or no answer, is no answer: the request stays waiting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DialogAnswer {
    Accept,
    Decline,
}

/// The question the client's dialog shows the owner for the request `id`, or `None` when it no longer waits. Only the full key that made the request is asked for it. The question is written by the engine from the request as stored; each name in it is quoted, so it reads as data.
pub(crate) async fn ask_in_client(
    database: &Database,
    caller: Caller,
    id: CategoryRequestId,
    now: jiff::Timestamp,
) -> Result<Option<String>, OpError> {
    let (agent, request) = held_by(database, &caller, id, now).await?;
    Ok((request.state == RequestState::Waiting).then(|| question(&agent, &request)))
}

/// Applies `answer`, given in the client's own dialog, to the request `id`, and gives the request's state after it (ADR-0009 decisions 2 and 5). With no answer, such as a cancel or an answer sent again, nothing is applied and the state is given. Accept applies the change exactly as the owner's approve command does, and decline ends the request as the owner's decline does, each in one batch with the owner as its actor, journaled as answered through the client. Only the full key that made the request passes on an answer for it. A request that is no longer waiting, or whose change cannot apply now, is left as it is, and its state is given.
pub(crate) async fn answer_in_client(
    database: &Database,
    caller: Caller,
    id: CategoryRequestId,
    answer: Option<DialogAnswer>,
    now: jiff::Timestamp,
) -> Result<RequestState, OpError> {
    let (_, request) = held_by(database, &caller, id, now).await?;
    let Some(answer) = answer.filter(|_| request.state == RequestState::Waiting) else {
        return Ok(request.state);
    };
    let (operation, state) = match answer {
        DialogAnswer::Accept => (Operation::ApproveCategoryRequest, RequestState::Approved),
        DialogAnswer::Decline => (Operation::DeclineCategoryRequest, RequestState::Declined),
    };
    let batch = NewBatch {
        actor: Actor::Owner,
        operation,
        now,
    };
    let written = database
        .write(batch, Mode::Save, move |journal| match answer {
            DialogAnswer::Accept => journal
                .approve_category_request(id, AnsweredBy::Client)
                .map(|_| ()),
            DialogAnswer::Decline => journal.decline_category_request(id, AnsweredBy::Client),
        })
        .await
        .map_err(gone)?;
    match written.map_err(OpError::from) {
        Ok(_) => Ok(state),
        Err(OpError::Internal(source)) => Err(OpError::Internal(source)),
        Err(_) => Ok(held_by(database, &caller, id, now).await?.1.state),
    }
}

/// The request `id` and the name of the key that made it, when `caller` is that key and it is a full key.
async fn held_by(
    database: &Database,
    caller: &Caller,
    id: CategoryRequestId,
    now: jiff::Timestamp,
) -> Result<(String, CategoryRequest), OpError> {
    let agent = match caller {
        Caller::Agent(agent) if agent.kind == KeyKind::Full => agent,
        Caller::Agent(_) | Caller::Owner => return Err(OpError::NotAllowed),
    };
    let found = database
        .read(move |reader| reader.category_requests(Some(id), 1, now))
        .await
        .map_err(gone)??;
    let request = found
        .into_iter()
        .next()
        .filter(|request| request.id == id)
        .ok_or(OpError::CategoryRequestNotFound { id })?;
    if request.key != agent.id {
        return Err(OpError::NotAllowed);
    }
    Ok((agent.name.clone(), request))
}

/// The question for `request`, made by the key named `agent`, in the owner's words.
fn question(agent: &str, request: &CategoryRequest) -> String {
    let named = |name: &Option<String>, category: crate::storage::CategoryId| {
        name.as_deref()
            .map_or_else(|| category.0.to_string(), quoted)
    };
    let change = match &request.change {
        CategoryChange::Create { name, kind } => {
            format!("create the {} category {}", kind_name(*kind), quoted(name))
        }
        CategoryChange::Rename { category, name } => format!(
            "rename the category {} to {}",
            named(&request.category_name, *category),
            quoted(name)
        ),
        CategoryChange::Merge { category, into } => format!(
            "merge the category {} into {}, which takes its rules and transactions",
            named(&request.category_name, *category),
            named(&request.into_name, *into)
        ),
        CategoryChange::ChangeKind { category, kind } => format!(
            "change the kind of the category {} to {}",
            named(&request.category_name, *category),
            kind_name(*kind)
        ),
    };
    format!(
        "The agent {} asks to {change}. Accept applies the change; decline ends the request.",
        quoted(agent)
    )
}

/// `text` in double quotes, with each quote and backslash in it escaped, so it reads as one name.
fn quoted(text: &str) -> String {
    let mut quoted = String::with_capacity(text.len() + 2);
    quoted.push('"');
    for c in text.chars() {
        if c == '"' || c == '\\' {
            quoted.push('\\');
        }
        quoted.push(c);
    }
    quoted.push('"');
    quoted
}

/// A kind as the owner reads it.
fn kind_name(kind: CategoryKind) -> &'static str {
    match kind {
        CategoryKind::Spending => "spending",
        CategoryKind::Income => "income",
        CategoryKind::Transfer => "transfer",
    }
}

/// The batch of an answer, which always writes journal entries and so is always saved.
fn saved(batch: Option<BatchId>) -> Result<BatchId, OpError> {
    batch.ok_or_else(|| OpError::Internal("an answer saved no batch".into()))
}

#[cfg(test)]
mod tests;
