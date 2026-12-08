//! Restore (ADR-0017 decision 15, ADR-0007 decision 10): replace the database with a checked backup made by the engine, safely.
//!
//! The steps, in order: check the backup; stop every connection thread after the jobs already queued, so no change reported as saved is lost; back up the current database; copy the backup to a temporary file in the data folder, upgrade it, and carry forward what a restore must never undo (removed keys, used key names, batch identifiers); remove the old write-ahead files; rename the temporary file over the database and sync the folder; open the write connection before the readers. Jobs submitted meanwhile wait in the queues and run on the restored database.

use super::backup::BackupError;
use super::{Database, NewerDatabase, SafetyBackup, StorageError};
use jiff::Timestamp;
use std::path::Path;
use std::sync::Arc;

/// Why a restore was refused or failed. The message names a file, never a secret.
#[derive(Debug, thiserror::Error)]
pub(crate) enum RestoreError {
    /// The file is not a backup this engine made: missing, not a database, a live database, or failing its check.
    #[error("{} is not a backup made by this engine: {reason}", file.display())]
    NotABackup {
        file: std::path::PathBuf,
        reason: &'static str,
    },
    /// The backup was made by a newer engine.
    #[error(
        "the backup is at schema version {found}, newer than version {known}, the newest this engine knows; install the newer engine to restore it"
    )]
    Newer { found: u32, known: u32 },
    /// The backup of the current database, made before the restore, failed, so nothing was changed.
    #[error("the backup of the current database failed, so nothing was changed: {0}")]
    Backup(#[from] BackupError),
    #[error(transparent)]
    Storage(#[from] StorageError),
}

/// What a restore did.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Restored {
    /// The backup of the database as it was before the restore.
    pub(crate) before_restore: SafetyBackup,
}

impl Database {
    /// A database newer than this engine knows, left as it was, with no connection open: it waits for a restore (ADR-0017 decision 10). Every job submitted to it is dropped, so its caller sees the reply channel close.
    pub(crate) fn waiting_for_restore(path: &Path, newer: NewerDatabase) -> Self {
        let _ = (path, newer);
        todo!()
    }

    /// The newer database this one waits to replace, if it is one.
    pub(crate) fn newer(&self) -> Option<NewerDatabase> {
        todo!()
    }

    /// Restores the backup at `backup`, made by this engine. The backup of the current database goes to `backups`, or to the data folder when `backups` cannot be reached. One restore or backup runs at a time. A restore cannot be undone.
    pub(crate) async fn restore(
        self: &Arc<Self>,
        backup: &Path,
        backups: &Path,
        now: Timestamp,
    ) -> Result<Restored, RestoreError> {
        let _ = (backup, backups, now);
        todo!()
    }
}

/// Puts the prepared file `prepared` in place of the database at `database`: removes the database's write-ahead files first, so the new file is never paired with them, renames, and syncs the folder.
pub(super) fn replace(database: &Path, prepared: &Path) -> Result<(), StorageError> {
    let _ = (database, prepared);
    todo!()
}

#[cfg(test)]
mod tests;
