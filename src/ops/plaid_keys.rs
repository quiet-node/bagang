//! The owner command that stores the Plaid keys (ADR-0007 decisions 1 to 3 and 11, ADR-0023 decision 2).

use super::{Caller, OpError, gone, owner_only};
use crate::key_file::{self, PlaidKeys};
use crate::plaid::{Bank, Environment, PlaidClient, PlaidError, SessionKind};
use crate::secret::Secret;
use crate::sign_in::RESULT_KEPT;
use crate::storage::{Database, StorageError};
use jiff::Timestamp;
use std::path::Path;

/// The request of `set_plaid_keys`: the environment and the two keys, as the guided prompt read them. Its `Debug` prints each key as `[redacted]`.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SetPlaidKeysRequest {
    pub(crate) environment: Environment,
    #[serde(serialize_with = "crate::secret::send")]
    pub(crate) client_id: Secret,
    #[serde(serialize_with = "crate::secret::send")]
    pub(crate) secret: Secret,
}

/// The answer of `set_plaid_keys`. It never holds a key.
#[derive(Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct KeysStored {
    pub(crate) environment: Environment,
    /// Whether keys were stored before, and are now replaced.
    pub(crate) replaced: bool,
}

/// Checks the keys with Plaid at once and, only when they work, stores them in the key file of `data_dir` and gives the server a client of them. A refusal or a failure leaves the stored keys and the held client as they were. Keys of an environment other than that of the stored provider connections, of a connection still to be removed at Plaid, or of a bank sign-in that may still make a connection, are refused before any call, because one data folder holds one environment. An owner command.
///
/// `connect` builds the client of the new keys: [`PlaidClient::new`] in the server. `now` is the time of the check's sign-in session.
pub(crate) async fn set_plaid_keys(
    database: &Database,
    caller: Caller,
    request: SetPlaidKeysRequest,
    bank: &Bank,
    data_dir: &Path,
    connect: impl FnOnce(&PlaidKeys) -> Result<PlaidClient, PlaidError>,
    now: Timestamp,
) -> Result<KeysStored, OpError> {
    owner_only(&caller)?;
    let keys = PlaidKeys {
        environment: request.environment,
        client_id: request.client_id,
        secret: request.secret,
    };
    // Held until the keys are stored, so no connect is started under the old keys, and no restore brings in a connection of another environment, meanwhile.
    let _turn = database.environment_turn().await;
    let held = database
        .read(move |reader| {
            let mut held = reader.connection_environments()?;
            held.extend(reader.connect_environments(now - RESULT_KEPT)?);
            Ok::<_, StorageError>(held)
        })
        .await
        .map_err(gone)??;
    if let Some(&held) = held.iter().find(|held| **held != keys.environment) {
        return Err(OpError::PlaidEnvironmentMismatch { held });
    }
    let client = connect(&keys).map_err(refused)?;
    // Creating a sign-in session is the one call of the seven that needs nothing but the keys. The session is left to expire.
    client
        .create_session(SessionKind::Connect, now)
        .await
        .map_err(refused)?;
    let replaced = key_file::read(data_dir)
        .map(|stored| stored.is_some())
        .unwrap_or(true);
    key_file::write(data_dir, &keys).map_err(|error| OpError::Internal(Box::new(error)))?;
    bank.replace(client);
    Ok(KeysStored {
        environment: keys.environment,
        replaced,
    })
}

/// The error for keys whose check failed: refused when Plaid or the request refused them, unreachable otherwise. A rate limit (429) or a failure on Plaid's side (5xx) says nothing about the keys, so it is unreachable.
fn refused(error: PlaidError) -> OpError {
    match error {
        PlaidError::Refused { status, .. } if status == 429 || status >= 500 => {
            OpError::PlaidUnreachable
        }
        PlaidError::Refused { code, .. } => OpError::PlaidKeysRefused { code },
        PlaidError::InvalidKeys | PlaidError::LoginRequired | PlaidError::ConnectionGone => {
            OpError::PlaidKeysRefused { code: None }
        }
        PlaidError::Transport(source) => {
            tracing::warn!(reason = %source, op = "set_plaid_keys", "Plaid could not be reached");
            OpError::PlaidUnreachable
        }
        PlaidError::Unreadable => OpError::PlaidUnreachable,
    }
}

#[cfg(test)]
mod tests;
