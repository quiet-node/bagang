//! Agent keys (ADR-0005): the owner commands that create, list, and remove them, and the check of the key every agent request carries.

use super::{Agent, Caller, OpError, owner_only};
use crate::secret::Secret;
use crate::storage::{Actor, Database, KeyId, KeyKind, Mode, NewBatch, Operation};

/// The request of `create_key`.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct CreateKeyRequest {
    pub(crate) name: String,
    pub(crate) kind: KeyKind,
}

/// The answer of `create_key`: the new key, shown this once (ADR-0005 decision 3).
#[derive(Debug, serde::Serialize)]
pub(crate) struct CreatedKey {
    pub(crate) id: KeyId,
    pub(crate) name: String,
    pub(crate) kind: KeyKind,
    #[serde(serialize_with = "shown_once")]
    pub(crate) key: Secret,
}

/// The request of `list_keys`. Without a cursor the list starts at the first key.
#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ListKeysRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) cursor: Option<KeyId>,
}

/// The answer of `list_keys`: one page, the cursor of the next page if there is one, and how many keys exist (ADR-0025 decision 10).
#[derive(Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct KeyList {
    pub(crate) keys: Vec<KeyEntry>,
    pub(crate) cursor: Option<KeyId>,
    pub(crate) total: u64,
}

/// A key as listed: never the key or its hash.
#[derive(Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct KeyEntry {
    pub(crate) id: KeyId,
    pub(crate) name: String,
    pub(crate) kind: KeyKind,
    pub(crate) created_at: jiff::Timestamp,
    pub(crate) removed_at: Option<jiff::Timestamp>,
}

/// The request of `remove_key`.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RemoveKeyRequest {
    pub(crate) id: KeyId,
}

/// The answer of `remove_key`: false when the key was already removed, and nothing changed.
#[derive(Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct RemovedKey {
    pub(crate) removed: bool,
}

/// Creates a key of the requested kind and name in one owner batch, and returns it this once. An owner command (ADR-0025 decision 3).
pub(crate) async fn create_key(
    database: &Database,
    caller: Caller,
    request: CreateKeyRequest,
    now: jiff::Timestamp,
) -> Result<CreatedKey, OpError> {
    owner_only(&caller)?;
    let _ = (
        database,
        request,
        now,
        Actor::Owner,
        Mode::Save,
        Operation::CreateKey,
    );
    Err(OpError::Internal("not written".into()))
}

/// Lists the keys, removed ones included, 50 at a time. An owner command.
pub(crate) async fn list_keys(
    database: &Database,
    caller: Caller,
    request: ListKeysRequest,
) -> Result<KeyList, OpError> {
    owner_only(&caller)?;
    let _ = (database, request);
    Err(OpError::Internal("not written".into()))
}

/// Removes a key in one owner batch. Its row and name are kept. An owner command.
pub(crate) async fn remove_key(
    database: &Database,
    caller: Caller,
    request: RemoveKeyRequest,
    now: jiff::Timestamp,
) -> Result<RemovedKey, OpError> {
    owner_only(&caller)?;
    let _ = (database, request, now, NewBatch::clone);
    Err(OpError::Internal("not written".into()))
}

/// Finds the agent whose key `key` is, by hashing it and looking the hash up (ADR-0005 decision 3). A missing, unknown, or removed key is refused.
pub(crate) async fn authenticate(
    database: &Database,
    key: Option<Secret>,
) -> Result<Agent, OpError> {
    let _ = (database, key);
    Err(OpError::Internal("not written".into()))
}

fn shown_once<S: serde::Serializer>(key: &Secret, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(key.expose())
}

#[cfg(test)]
mod tests;
