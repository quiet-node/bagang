//! The owner's restore command (ADR-0025 decisions 3 and 20, ADR-0017 decision 15, ADR-0007 decision 10).

use super::keys::KeyEntry;
use super::{BeforeChange, Caller, OpError, gone, owner_only};
use crate::storage::Database;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// What the restore command states after it ran.
pub(crate) const NOTICE: &str = "The restore cannot be undone. The database as it was before the restore is in the file named in before_restore. Every key listed is active; remove any key that should not be.";

/// The request of `restore`: the backup file, by its full path.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RestoreRequest {
    pub(crate) file: PathBuf,
}

/// The answer of `restore`.
#[derive(Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct RestoreDone {
    /// The backup of the database as it was before the restore.
    pub(crate) before_restore: BeforeChange,
    /// Every key that is active after the restore.
    pub(crate) active_keys: Vec<KeyEntry>,
    pub(crate) notice: &'static str,
}

/// Restores the database from a backup made by this engine, after backing up the current one into `backups`, and lists every active key. An owner command; it cannot be undone.
pub(crate) async fn restore(
    database: &Arc<Database>,
    caller: Caller,
    request: RestoreRequest,
    backups: &Path,
    now: jiff::Timestamp,
) -> Result<RestoreDone, OpError> {
    owner_only(&caller)?;
    let restored = database.restore(&request.file, backups, now).await?;
    let keys = database
        .read(|reader| reader.active_keys())
        .await
        .map_err(gone)??;
    Ok(RestoreDone {
        before_restore: BeforeChange {
            file: restored.before_restore.file,
            in_data_folder: restored.before_restore.in_data_folder,
        },
        active_keys: keys.into_iter().map(KeyEntry::from).collect(),
        notice: NOTICE,
    })
}
