//! Agent keys (ADR-0005): the owner commands that create, list, and remove them, and the check of the key every agent request carries.

use super::{Agent, Caller, OpError, owner_only};
use crate::secret::Secret;
use crate::storage::{Actor, Database, KeyId, KeyKind, Mode, NewBatch, Operation, StorageError};
use sha2::{Digest, Sha256};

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
    if !valid_name(&request.name) {
        return Err(OpError::KeyNameInvalid);
    }
    let key = new_key(request.kind)?;
    let hash = hash(&key);
    let (name, kind) = (request.name, request.kind);
    let stored = name.clone();
    let batch = NewBatch {
        actor: Actor::Owner,
        operation: Operation::CreateKey,
        now,
    };
    let (_, id) = database
        .write(batch, Mode::Save, move |journal| {
            journal.create_key(&stored, kind, &hash)
        })
        .await
        .map_err(gone)??;
    Ok(CreatedKey {
        id,
        name,
        kind,
        key,
    })
}

/// Lists the keys, removed ones included, 50 at a time. An owner command.
pub(crate) async fn list_keys(
    database: &Database,
    caller: Caller,
    request: ListKeysRequest,
) -> Result<KeyList, OpError> {
    owner_only(&caller)?;
    let (mut keys, total) = database
        .read(move |reader| {
            // One more than a page tells whether a next page exists.
            let keys = reader.keys(request.cursor, PAGE + 1)?;
            Ok::<_, StorageError>((keys, reader.key_count()?))
        })
        .await
        .map_err(gone)??;
    let cursor = if keys.len() > PAGE {
        keys.pop().map(|next| next.id)
    } else {
        None
    };
    let keys = keys
        .into_iter()
        .map(|key| KeyEntry {
            id: key.id,
            name: key.name,
            kind: key.kind,
            created_at: key.created_at,
            removed_at: key.removed_at,
        })
        .collect();
    Ok(KeyList {
        keys,
        cursor,
        total,
    })
}

/// Removes a key in one owner batch. Its row and name are kept. Removing a removed key changes nothing and writes no batch. An owner command.
pub(crate) async fn remove_key(
    database: &Database,
    caller: Caller,
    request: RemoveKeyRequest,
    now: jiff::Timestamp,
) -> Result<RemovedKey, OpError> {
    owner_only(&caller)?;
    let batch = NewBatch {
        actor: Actor::Owner,
        operation: Operation::RemoveKey,
        now,
    };
    let (_, removed) = database
        .write(batch, Mode::Save, move |journal| {
            journal.remove_key(request.id)
        })
        .await
        .map_err(gone)??;
    Ok(RemovedKey { removed })
}

/// Finds the agent whose key `key` is, by hashing it and looking the hash up (ADR-0005 decision 3). A missing, unknown, or removed key is refused.
pub(crate) async fn authenticate(
    database: &Database,
    key: Option<Secret>,
) -> Result<Agent, OpError> {
    let hash = hash(&key.ok_or(OpError::KeyMissing)?);
    let found = database
        .read(move |reader| reader.key_by_hash(&hash))
        .await
        .map_err(gone)??;
    match found {
        None => Err(OpError::KeyUnknown),
        Some(key) if key.removed_at.is_some() => Err(OpError::KeyRemoved { name: key.name }),
        Some(key) => Ok(Agent {
            id: key.id,
            name: key.name,
            kind: key.kind,
        }),
    }
}

/// Most keys in one page of the list (ADR-0025 decision 10).
const PAGE: usize = 50;

/// The longest key name.
const NAME_LIMIT: usize = 40;

/// A key name is 1 to 40 ASCII letters, digits, dots, hyphens, or underscores, so it is safe in a log line and on a command line.
fn valid_name(name: &str) -> bool {
    (1..=NAME_LIMIT).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
}

/// A new key: the prefix of its kind and 32 random bytes from the operating system in lowercase hexadecimal (ADR-0005 decision 3).
fn new_key(kind: KeyKind) -> Result<Secret, OpError> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|error| OpError::Internal(Box::new(error)))?;
    let prefix = match kind {
        KeyKind::ReadOnly => "bagang_readonly_",
        KeyKind::Sorter => "bagang_sorter_",
        KeyKind::Full => "bagang_full_",
    };
    let mut text = String::with_capacity(prefix.len() + 64);
    text.push_str(prefix);
    for byte in bytes {
        text.push(char::from(HEX[usize::from(byte >> 4)]));
        text.push(char::from(HEX[usize::from(byte & 0x0f)]));
    }
    Ok(Secret::new(text))
}

const HEX: &[u8; 16] = b"0123456789abcdef";

/// The SHA-256 hash of a key, the only form the engine stores.
fn hash(key: &Secret) -> [u8; 32] {
    Sha256::digest(key.expose().as_bytes()).into()
}

/// The storage thread dropped the reply: it ended, which only a panic does.
fn gone(error: tokio::sync::oneshot::error::RecvError) -> OpError {
    OpError::Internal(Box::new(error))
}

fn shown_once<S: serde::Serializer>(key: &Secret, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(key.expose())
}

#[cfg(test)]
mod tests;
