//! Backups (ADR-0017 decisions 9 and 13): a copy made with `VACUUM INTO` on a connection of its own (ADR-0011 decision 3), checked with `PRAGMA quick_check`, then renamed. Only then is the oldest backup of its kind removed.

use super::{Database, StorageError};
use jiff::Timestamp;
use std::path::{Path, PathBuf};

/// What a backup is made for. Each kind has its own name and its own count of files kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    /// The daily backup, or one the owner asked for: the last 14 are kept.
    Daily,
    /// The backup made before an upgrade from schema version `from` to `to`: the last 3 are kept, apart from the daily ones.
    BeforeUpgrade { from: u32, to: u32 },
}

/// Why a backup was not made. The message names a folder or file, never a secret.
#[derive(Debug, thiserror::Error)]
pub(crate) enum BackupError {
    #[error("the backups folder {} cannot be reached", folder.display())]
    Unreachable {
        folder: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("the new backup failed its check, so it was removed")]
    CheckFailed,
    #[error(transparent)]
    Storage(#[from] StorageError),
}

/// Where the backup made before an upgrade was written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct UpgradeBackup {
    pub(crate) file: PathBuf,
    /// True when the backups folder could not be reached and the data folder holds it instead.
    pub(crate) in_data_folder: bool,
}

/// Backs up the database at `database` into `folder` as a backup of `kind` made at `now`, and returns its path.
///
/// The folder is created, for the owner's account only, when its parent exists; a folder whose parent is missing, such as one on a disk that is not attached, cannot be reached. The copy goes to a temporary name unique to this backup, created readable and writable by the owner only, and is checked, synced, and renamed. Only then are backups of the same kind beyond the number kept removed, oldest first.
pub(crate) fn back_up(
    database: &Path,
    folder: &Path,
    kind: Kind,
    now: Timestamp,
) -> Result<PathBuf, BackupError> {
    let _ = (database, folder, kind, now);
    todo!()
}

/// Makes the backup before an upgrade from `from` to `to`: in the backups folder, or in the data folder when the backups folder cannot be reached.
pub(crate) fn before_upgrade(
    database: &Path,
    backups: &Path,
    data: &Path,
    (from, to): (u32, u32),
    now: Timestamp,
) -> Result<UpgradeBackup, BackupError> {
    let _ = (database, backups, data, from, to, now);
    todo!()
}

/// Removes every temporary backup file left in `folder` by a backup or a restore that did not finish. A missing folder has none.
pub(crate) fn remove_temporary(folder: &Path) -> Result<(), StorageError> {
    let _ = folder;
    todo!()
}

impl Database {
    /// Makes a daily backup into `folder` and records it as a run of the backup job, whether it succeeds or fails. One backup runs at a time.
    pub(crate) async fn backup(
        &self,
        folder: &Path,
        now: Timestamp,
    ) -> Result<PathBuf, BackupError> {
        let _ = (folder, now);
        todo!()
    }
}

#[cfg(test)]
mod tests;
