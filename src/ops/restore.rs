//! The owner's restore command (ADR-0025 decisions 3 and 20, ADR-0017 decision 15, ADR-0007 decision 10).

use super::keys::KeyEntry;
use super::{BeforeChange, Caller, OpError, OpenSignIn, gone, owner_only};
use crate::key_file;
use crate::plaid::Environment;
use crate::storage::{
    BEFORE_RESTORE_KEPT, ConnectionId, Database, LostConnection, RestoreError, StorageError,
};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// What the restore command states when no Plaid keys are stored and the restored database holds a bank connection that is not removed.
const NO_BANK_KEYS: &str = "No Plaid keys are stored, so the bank connections of the restored database are not read. Store the keys with bagang bank keys.";

/// What the restore command states after it ran.
pub(crate) const NOTICE: &str = "The restore cannot be undone. The database as it was before the restore is in the file named in before_restore. Every key listed is active; remove any key that should not be.";

/// What the restore command states, before it runs, about the provider connections it lists.
pub(crate) fn lost_notice() -> String {
    format!(
        "Each provider connection listed was made after the backup and is not removed. The restore loses it, with its Plaid Trial slot, which Plaid does not give back. The restore does not remove it at Plaid: it stays live at Plaid, and may keep being billed. To end one at Plaid for good, run bagang bank remove <id> before the restore. The backup the restore makes first still holds each listed connection, so restoring that file brings it back, but that file is kept only until {BEFORE_RESTORE_KEPT} newer backups made by later restores replace it. Once it is gone, the engine can neither bring a listed connection back nor remove it at Plaid."
    )
}

/// The request of `check_restore` and `restore`: the backup file, by its full path, and the provider connections made after the backup that the owner accepts to lose, as `check_restore` named them. `check_restore` reads only the file.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RestoreRequest {
    pub(crate) file: PathBuf,
    #[serde(default)]
    pub(crate) lose_connections: Vec<ConnectionId>,
}

/// The answer of `check_restore`: every provider connection the restore would lose.
#[derive(Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct RestoreCheck {
    pub(crate) lost_connections: Vec<LostConnection>,
    pub(crate) notice: String,
}

/// The answer of `restore`.
#[derive(Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct RestoreDone {
    /// The backup of the database as it was before the restore.
    pub(crate) before_restore: BeforeChange,
    /// Every key that is active after the restore.
    pub(crate) active_keys: Vec<KeyEntry>,
    pub(crate) notice: &'static str,
    /// In words, that no Plaid keys are stored while the restored database holds a bank connection that is not removed, so no bank is read.
    pub(crate) bank_keys_warning: Option<&'static str>,
}

/// Checks the backup as a restore of it would, except that a cancelled bank sign-in of another Plaid environment is left to the restore, and names every provider connection made after the backup, which the restore would lose. It changes nothing. `now` decides the hint of a refusal by an open bank sign-in. An owner command, which the restore command runs before the restore.
pub(crate) async fn check_restore(
    database: &Arc<Database>,
    caller: Caller,
    request: RestoreRequest,
    data_dir: &Path,
    now: jiff::Timestamp,
) -> Result<RestoreCheck, OpError> {
    owner_only(&caller)?;
    let keys = stored_environment(data_dir)?;
    let lost_connections = match database.lost_connections(&request.file, keys).await {
        Ok(lost) => lost,
        Err(error) => return Err(refusal(database, error, now).await),
    };
    Ok(RestoreCheck {
        lost_connections,
        notice: lost_notice(),
    })
}

/// Restores the database from a backup made by this engine, after backing up the current one into `backups`, and lists every active key. When Plaid keys are stored in `data_dir`, a backup holding connections made in another Plaid environment is refused. A restore that would lose a provider connection made after the backup is refused unless the request names it in `lose_connections`, so no client loses one the owner was not shown. An owner command; it cannot be undone.
pub(crate) async fn restore(
    database: &Arc<Database>,
    caller: Caller,
    request: RestoreRequest,
    data_dir: &Path,
    backups: &Path,
    now: jiff::Timestamp,
) -> Result<RestoreDone, OpError> {
    owner_only(&caller)?;
    // Held until the restored database is in place, so no keys of another environment are stored meanwhile.
    let _turn = database.environment_turn().await;
    let environment = stored_environment(data_dir)?;
    let restored = match database
        .restore(
            &request.file,
            backups,
            environment,
            &request.lose_connections,
            now,
        )
        .await
    {
        Ok(restored) => restored,
        Err(error) => return Err(refusal(database, error, now).await),
    };
    let (keys, connections) = database
        .read(|reader| {
            Ok::<_, StorageError>((reader.active_keys()?, reader.live_connection_count()?))
        })
        .await
        .map_err(gone)??;
    Ok(RestoreDone {
        before_restore: BeforeChange {
            file: restored.before_restore.file,
            in_data_folder: restored.before_restore.in_data_folder,
        },
        active_keys: keys.into_iter().map(KeyEntry::from).collect(),
        notice: NOTICE,
        bank_keys_warning: (environment.is_none() && connections > 0).then_some(NO_BANK_KEYS),
    })
}

/// The error of a refused check or restore. For one refused by an open bank sign-in it reads where that sign-in stands at `now`, which decides its hint.
async fn refusal(database: &Database, error: RestoreError, now: jiff::Timestamp) -> OpError {
    let RestoreError::SignInWaiting { id } = error else {
        return error.into();
    };
    let session = database.read(move |reader| reader.sign_in(id)).await;
    let stands = match session {
        Ok(Ok(Some(session))) => OpenSignIn::of(&session, now),
        _ => None,
    };
    OpError::SignInWaiting { id, stands }
}

/// The environment of the Plaid keys stored in `data_dir`, if any. A key file that cannot be read refuses the restore, since its environment is unknown.
fn stored_environment(data_dir: &Path) -> Result<Option<Environment>, OpError> {
    key_file::read(data_dir)
        .map(|keys| keys.map(|keys| keys.environment))
        .map_err(|error| OpError::Internal(Box::new(error)))
}

#[cfg(test)]
mod tests;
