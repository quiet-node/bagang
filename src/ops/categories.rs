//! Edit categories (ADR-0025 decision 1, ADR-0009): an agent with a full key asks to create, rename, or merge a category, or to change its kind, and the request is held for the owner. No key applies it.

use super::{Caller, OpError, gone};
use crate::bank_text::invisible;
use crate::storage::{
    Actor, BatchId, CategoryChange, CategoryId, CategoryKind, CategoryRequestId, Database, KeyKind,
    Mode, NewBatch, Operation, RequestState,
};

/// The change an `edit_categories` request asks for (ADR-0009 decision 1).
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    serde::Serialize,
    serde::Deserialize,
    rmcp::schemars::JsonSchema,
)]
#[schemars(crate = "rmcp::schemars")]
#[serde(rename_all = "snake_case")]
pub(crate) enum Change {
    /// A new category: `name` and `kind`.
    Create,
    /// A new name for `category`: `name`.
    Rename,
    /// `category` merged into `into`, which takes its rules and transactions.
    Merge,
    /// A new kind for `category`: `kind`.
    #[serde(rename = "change_kind")]
    Kind,
}

/// The request of `edit_categories`: the change and the fields it takes, and no other. With `preview`, the change runs and is rolled back (ADR-0025 decision 14).
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize, rmcp::schemars::JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
#[serde(deny_unknown_fields)]
pub(crate) struct EditCategoriesRequest {
    pub(crate) change: Change,
    /// The category a rename, a merge, or a change of kind names; for a merge, the one merged away.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) category: Option<CategoryId>,
    /// The category a merge keeps.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) into: Option<CategoryId>,
    /// The name of a create or a rename: at most 40 characters on one line.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) name: Option<String>,
    /// The kind of a create or a change of kind.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) kind: Option<CategoryKind>,
    #[serde(default)]
    pub(crate) preview: bool,
}

/// The answer of `edit_categories`: the request, waiting for the owner, and the batch that holds it. A preview shows the same request, with no batch, and holds nothing.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct HeldRequest {
    pub(crate) id: CategoryRequestId,
    #[serde(flatten)]
    pub(crate) change: CategoryChange,
    pub(crate) state: RequestState,
    pub(crate) batch: Option<BatchId>,
    pub(crate) preview: bool,
}

/// Holds a request for a change to the category list, in one batch with the key as its actor. Only a full key may ask (ADR-0025 decision 1). A request that lacks a field its change needs, or names one it does not take, is invalid; a name is cleaned first (ADR-0008 decision 9). A change that cannot apply to the categories as they are, or one identical to a waiting request, is refused before it reaches the owner (ADR-0009 decision 7, ADR-0025 decision 15).
pub(crate) async fn edit_categories(
    database: &Database,
    caller: Caller,
    request: EditCategoriesRequest,
    now: jiff::Timestamp,
) -> Result<HeldRequest, OpError> {
    let key = match caller {
        Caller::Agent(agent) if agent.kind == KeyKind::Full => agent.id,
        Caller::Agent(_) | Caller::Owner => return Err(OpError::NotAllowed),
    };
    let change = asked(&request)?;
    let mode = if request.preview {
        Mode::Preview
    } else {
        Mode::Save
    };
    let batch = NewBatch {
        actor: Actor::Agent(key),
        operation: Operation::EditCategories,
        now,
    };
    let held = change.clone();
    let (batch, id) = database
        .write(batch, mode, move |journal| {
            journal.request_category(key, &held)
        })
        .await
        .map_err(gone)??;
    Ok(HeldRequest {
        id,
        change,
        state: RequestState::Waiting,
        batch,
        preview: request.preview,
    })
}

impl EditCategoriesRequest {
    /// The change this request asks for, as [`edit_categories`] would hold it: a client's answer in a new call must ask for the change the engine asked about.
    pub(crate) fn requested_change(&self) -> Result<CategoryChange, OpError> {
        asked(self)
    }
}

/// The change `request` asks for, with its name cleaned. Each change takes exactly its own fields, and a merge names two different categories.
fn asked(request: &EditCategoriesRequest) -> Result<CategoryChange, OpError> {
    let EditCategoriesRequest {
        change,
        category,
        into,
        name,
        kind,
        preview: _,
    } = request;
    match (change, *category, *into, name, *kind) {
        (Change::Create, None, None, Some(name), Some(kind)) => Ok(CategoryChange::Create {
            name: clean_name(name)?,
            kind,
        }),
        (Change::Rename, Some(category), None, Some(name), None) => Ok(CategoryChange::Rename {
            category,
            name: clean_name(name)?,
        }),
        (Change::Merge, Some(category), Some(into), None, None) if category != into => {
            Ok(CategoryChange::Merge { category, into })
        }
        (Change::Kind, Some(category), None, None, Some(kind)) => {
            Ok(CategoryChange::ChangeKind { category, kind })
        }
        _ => Err(OpError::InvalidRequest),
    }
}

/// The longest category name, in characters (ADR-0008 decision 9).
const NAME_LIMIT: usize = 40;

/// A category name, cleaned as [`clean`] does (ADR-0008 decision 9).
fn clean_name(name: &str) -> Result<String, OpError> {
    clean(name).ok_or(OpError::CategoryNameInvalid)
}

/// A name with control and invisible characters removed and the ends trimmed, or `None` when what is left is not 1 to 40 characters. The result shows on one line as written. Category and account names are cleaned the same way.
pub(super) fn clean(name: &str) -> Option<String> {
    let kept: String = name
        .chars()
        .filter(|c| !c.is_control() && !invisible(*c))
        .collect();
    let kept = kept.trim();
    (1..=NAME_LIMIT)
        .contains(&kept.chars().count())
        .then(|| kept.to_owned())
}

#[cfg(test)]
mod tests;
