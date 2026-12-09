//! Edit categories (ADR-0025 decision 1, ADR-0009): an agent with a full key asks for a change to the category list, and the request is held for the owner. Only a create request exists so far; rename, merge, change of kind, and approval arrive with #18.

use super::{Caller, OpError, gone};
use crate::storage::{
    Actor, BatchId, CategoryKind, CategoryRequestId, Database, KeyKind, Mode, NewBatch, Operation,
};

/// The change a request asks for.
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
    Create,
}

/// The request of `edit_categories`. With `preview`, the change runs and is rolled back (ADR-0025 decision 14).
#[derive(Debug, serde::Serialize, serde::Deserialize, rmcp::schemars::JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
#[serde(deny_unknown_fields)]
pub(crate) struct EditCategoriesRequest {
    pub(crate) change: Change,
    pub(crate) name: String,
    pub(crate) kind: CategoryKind,
    #[serde(default)]
    pub(crate) preview: bool,
}

/// The state of a held request.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum RequestState {
    Waiting,
}

/// The answer of `edit_categories`: the request, waiting for the owner, and the batch that holds it. A preview shows the same request, with no batch, and holds nothing.
#[derive(Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct HeldRequest {
    pub(crate) id: CategoryRequestId,
    pub(crate) change: Change,
    pub(crate) name: String,
    pub(crate) kind: CategoryKind,
    pub(crate) state: RequestState,
    pub(crate) batch: Option<BatchId>,
    pub(crate) preview: bool,
}

/// Holds a request to create a category, in one batch with the key as its actor. Only a full key may ask (ADR-0025 decision 1). The name is cleaned first (ADR-0008 decision 9). A request identical to a waiting one is refused with that one's identifier (ADR-0025 decision 15).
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
    let name = clean_name(&request.name)?;
    let kind = request.kind;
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
    let stored = name.clone();
    let (batch, id) = database
        .write(batch, mode, move |journal| {
            journal.request_category(key, &stored, kind)
        })
        .await
        .map_err(gone)??;
    Ok(HeldRequest {
        id,
        change: request.change,
        name,
        kind,
        state: RequestState::Waiting,
        batch,
        preview: request.preview,
    })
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

/// Characters that show nothing, or that break or reorder a line: format characters such as zero-width spaces, joiners, and direction marks; line and paragraph separators; variation selectors; fillers; and tags.
fn invisible(c: char) -> bool {
    matches!(
        c,
        '\u{00AD}'
            | '\u{034F}'
            | '\u{061C}'
            | '\u{115F}'
            | '\u{1160}'
            | '\u{17B4}'
            | '\u{17B5}'
            | '\u{180B}'..='\u{180F}'
            | '\u{200B}'..='\u{200F}'
            | '\u{2028}'..='\u{202E}'
            | '\u{2060}'..='\u{206F}'
            | '\u{3164}'
            | '\u{FE00}'..='\u{FE0F}'
            | '\u{FEFF}'
            | '\u{FFA0}'
            | '\u{FFF0}'..='\u{FFFB}'
            | '\u{1D173}'..='\u{1D17A}'
            | '\u{E0000}'..='\u{E0FFF}'
    )
}

#[cfg(test)]
mod tests;
