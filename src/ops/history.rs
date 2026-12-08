//! History (ADR-0025 decision 1): the change journal, newest first, filtered by agent. Each read is a line in the log (ADR-0003 decision 7).

use super::{Caller, OpError, PAGE, gone};
use crate::storage::{Database, Entry, EntryId, KeyKind, StorageError};

/// The request of `history`. `agent` names a key; without it every entry is listed. Without a cursor the list starts at the newest entry.
#[derive(Debug, Default, serde::Serialize, serde::Deserialize, rmcp::schemars::JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
#[serde(deny_unknown_fields)]
pub(crate) struct HistoryRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) agent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) cursor: Option<EntryId>,
}

/// The answer of `history`: one page, the cursor of the next page if there is one, and how many entries the filtered list holds (ADR-0025 decision 10).
#[derive(Debug, PartialEq, serde::Serialize)]
pub(crate) struct History {
    pub(crate) entries: Vec<Entry>,
    pub(crate) cursor: Option<EntryId>,
    pub(crate) total: u64,
}

/// Lists the change journal, 50 entries at a time. A read-only or full key may read it (ADR-0025 decision 1).
pub(crate) async fn history(
    database: &Database,
    caller: Caller,
    request: HistoryRequest,
) -> Result<History, OpError> {
    let agent = match caller {
        Caller::Agent(agent) if matches!(agent.kind, KeyKind::ReadOnly | KeyKind::Full) => agent,
        Caller::Agent(_) | Caller::Owner => return Err(OpError::NotAllowed),
    };
    let (mut entries, total) = database
        .read(move |reader| {
            // One more than a page tells whether a next page exists.
            let filter = request.agent.as_deref();
            let entries = reader.history(filter, request.cursor, PAGE + 1)?;
            Ok::<_, StorageError>((entries, reader.history_total(filter)?))
        })
        .await
        .map_err(gone)??;
    let cursor = if entries.len() > PAGE {
        entries.pop().map(|next| next.id)
    } else {
        None
    };
    tracing::info!(agent = %agent.name, op = "history", count = entries.len(), "read");
    Ok(History {
        entries,
        cursor,
        total,
    })
}

#[cfg(test)]
mod tests;
