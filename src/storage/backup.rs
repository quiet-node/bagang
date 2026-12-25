//! Backups (ADR-0017 decisions 9 and 13): a copy made with `VACUUM INTO` on a connection of its own (ADR-0011 decision 3), checked with `PRAGMA quick_check`, then renamed. Only then is the oldest backup of its kind removed.

use super::connection::{self, Role};
use super::jobs::Job;
use super::{Database, StorageError};
use jiff::Timestamp;
use rusqlite::{Connection, OpenFlags};
use std::fs;
use std::io::ErrorKind;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// How many backups made by restores are kept, apart from the others.
pub(crate) const BEFORE_RESTORE_KEPT: usize = 3;

/// What a backup is made for. Each kind has its own name and its own count of files kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    /// The daily backup, or one the owner asked for: the last 14 are kept.
    Daily,
    /// The backup made before an upgrade from schema version `from` to `to`: the last 3 are kept, apart from the daily ones.
    BeforeUpgrade { from: u32, to: u32 },
    /// The backup a restore makes of the database it replaces: the last 3 are kept, apart from the others.
    BeforeRestore,
}

impl Kind {
    /// The start of the name of each backup of this kind. The time follows it, so names of one kind sort by time.
    fn prefix(self) -> &'static str {
        match self {
            Self::Daily => "bagang-backup-",
            Self::BeforeUpgrade { .. } => "bagang-before-upgrade-",
            Self::BeforeRestore => "bagang-before-restore-",
        }
    }

    /// How many backups of this kind are kept.
    fn kept(self) -> usize {
        match self {
            Self::Daily => 14,
            Self::BeforeUpgrade { .. } => 3,
            Self::BeforeRestore => BEFORE_RESTORE_KEPT,
        }
    }

    /// The file name of a backup of this kind made at `now`, with the time in UTC to the millisecond.
    fn file_name(self, now: Timestamp) -> String {
        let time = now.strftime("%Y%m%dT%H%M%S%.3fZ");
        match self {
            Self::Daily | Self::BeforeRestore => format!("{}{time}.db", self.prefix()),
            Self::BeforeUpgrade { from, to } => {
                format!("{}{time}-v{from}-to-v{to}.db", self.prefix())
            }
        }
    }
}

/// What every temporary backup name holds after the final name, before its random part. A restore's temporary copy of the database uses it too.
pub(super) const TEMPORARY: &str = ".tmp-";

/// Why a backup was not made. The message names a folder or file, never a secret.
#[derive(Debug, thiserror::Error)]
pub(crate) enum BackupError {
    #[error("the backups folder {} cannot be reached", folder.display())]
    Unreachable {
        folder: PathBuf,
        #[source]
        source: std::io::Error,
    },
    /// The disk that holds `folder` filled up, so no backup was made. `left` is the new file when it was in place already and could not be removed again.
    #[error("there is not enough free space in {}", folder.display())]
    DiskFull {
        folder: PathBuf,
        left: Option<PathBuf>,
        #[source]
        source: StorageError,
    },
    #[error("the new backup failed its check, so it was removed")]
    CheckFailed,
    #[error(transparent)]
    Storage(#[from] StorageError),
}

/// Where a backup the engine made before changing the database, an upgrade or a restore, was written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SafetyBackup {
    pub(crate) file: PathBuf,
    /// True when the backups folder could not be reached and the data folder holds it instead.
    pub(crate) in_data_folder: bool,
}

/// Backs up the database at `database` into `folder` as a backup of `kind` made at `now`, and returns its path.
///
/// The folder is created, for the owner's account only, when its parent exists; a folder whose parent is missing, such as one on a disk that is not attached, cannot be reached. The copy goes to a temporary name unique to this backup, created readable and writable by the owner only, and is checked, synced, and renamed. Only then are backups of the same kind beyond the number kept removed, oldest first, and never the new one.
pub(crate) fn back_up(
    database: &Path,
    folder: &Path,
    kind: Kind,
    now: Timestamp,
) -> Result<PathBuf, BackupError> {
    let made = write(database, folder, kind, now)?;
    prune(&made, kind);
    Ok(made)
}

/// Makes the backup as `back_up` does, and removes no earlier one.
fn write(
    database: &Path,
    folder: &Path,
    kind: Kind,
    now: Timestamp,
) -> Result<PathBuf, BackupError> {
    let unreachable = |source| BackupError::Unreachable {
        folder: folder.to_path_buf(),
        source,
    };
    let not_written = |source: StorageError| {
        if source.is_disk_full() {
            BackupError::DiskFull {
                folder: folder.to_path_buf(),
                left: None,
                source,
            }
        } else {
            source.into()
        }
    };
    match fs::DirBuilder::new().mode(0o700).create(folder) {
        Ok(()) => {}
        Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
        Err(error) => return Err(unreachable(error)),
    }
    let file = folder.join(kind.file_name(now));
    let temporary = Temporary::create(&file).map_err(unreachable)?;
    copy(database, &temporary.0).map_err(not_written)?;
    check(&temporary.0)?;
    fs::File::open(&temporary.0)
        .and_then(|copy| copy.sync_all())
        .and_then(|()| fs::rename(&temporary.0, &file))
        .map_err(|error| not_written(StorageError::Internal(Box::new(error))))?;
    // The backup is in place by now, but not surely on disk. A full disk made no backup here either, so the file is removed again.
    sync_folder(folder).map_err(|source| {
        let mut error = not_written(source);
        if let BackupError::DiskFull { left, .. } = &mut error {
            *left = withdraw(&file);
        }
        error
    })?;
    Ok(file)
}

/// Removes `made`, the backup just made for a command that a full disk stopped. Returns its path when it cannot be removed, and logs why.
pub(super) fn withdraw(made: &Path) -> Option<PathBuf> {
    let error = fs::remove_file(made).err()?;
    tracing::warn!(reason = %error, "the backup made by a command that a full disk stopped could not be removed");
    Some(made.to_path_buf())
}

/// Makes the backup before an upgrade from `from` to `to`: in the backups folder, or in the data folder when the backups folder cannot be reached.
pub(crate) fn before_upgrade(
    database: &Path,
    backups: &Path,
    data: &Path,
    (from, to): (u32, u32),
    now: Timestamp,
) -> Result<SafetyBackup, BackupError> {
    let kind = Kind::BeforeUpgrade { from, to };
    let made = safety_backup(database, backups, data, kind, now)?;
    prune(&made.file, kind);
    Ok(made)
}

/// Makes a backup of `kind` before the database changes: in the backups folder, or in the data folder when the backups folder cannot be reached (ADR-0017 decision 9). A backups folder on a full disk stops a restore, which can wait until there is room. An upgrade goes on with the data folder when the disk has no room to create the backups folder or a file in it, and stops when the copy cannot be written. It removes no earlier backup: the caller does, once the change is made.
pub(super) fn safety_backup(
    database: &Path,
    backups: &Path,
    data: &Path,
    kind: Kind,
    now: Timestamp,
) -> Result<SafetyBackup, BackupError> {
    match write(database, backups, kind, now) {
        Ok(file) => Ok(SafetyBackup {
            file,
            in_data_folder: false,
        }),
        Err(BackupError::Unreachable { source, .. })
            if kind != Kind::BeforeRestore || source.kind() != ErrorKind::StorageFull =>
        {
            let file = write(database, data, kind, now)?;
            tracing::warn!(
                "the backups folder cannot be reached, so the backup before the change is in the data folder"
            );
            Ok(SafetyBackup {
                file,
                in_data_folder: true,
            })
        }
        Err(error) => Err(error),
    }
}

/// Removes every temporary backup file left in `folder` by a backup or a restore that did not finish. A missing folder has none.
pub(crate) fn remove_temporary(folder: &Path) -> Result<(), StorageError> {
    let entries = match fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(StorageError::Internal(Box::new(error))),
    };
    for entry in entries {
        let entry = entry.map_err(|error| StorageError::Internal(Box::new(error)))?;
        let name = entry.file_name();
        let temporary = name.to_str().is_some_and(|name| {
            name.starts_with("bagang") && name.contains(&format!(".db{TEMPORARY}"))
        });
        if temporary {
            fs::remove_file(entry.path())
                .map_err(|error| StorageError::Internal(Box::new(error)))?;
        }
    }
    Ok(())
}

/// A temporary file, removed when dropped unless it was renamed away first, with the files SQLite makes beside it while it is written as a database.
pub(super) struct Temporary(pub(super) PathBuf);

impl Temporary {
    /// Creates an empty file beside `file`, with a random part in its name, readable and writable by the owner's account only. `VACUUM INTO` writes into an empty file.
    pub(super) fn create(file: &Path) -> std::io::Result<Self> {
        let mut random = [0u8; 8];
        getrandom::fill(&mut random).map_err(std::io::Error::other)?;
        let mut name = file.as_os_str().to_owned();
        name.push(TEMPORARY);
        for byte in random {
            name.push(format!("{byte:02x}"));
        }
        let path = PathBuf::from(name);
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)?;
        Ok(Self(path))
    }
}

impl Drop for Temporary {
    fn drop(&mut self) {
        // After the rename the file is gone, and there is nothing to remove. A failure is left alone, so that it does not hide why the file was given up.
        for suffix in ["", "-journal", "-wal", "-shm"] {
            let mut name = self.0.clone().into_os_string();
            name.push(suffix);
            let _ = fs::remove_file(name);
        }
    }
}

/// Copies the database into the empty file `into` on a read-only connection of its own. The copy holds every change committed when it began.
fn copy(database: &Path, into: &Path) -> Result<(), StorageError> {
    let into = into
        .to_str()
        .ok_or_else(|| StorageError::Internal("a backup path is not UTF-8".into()))?;
    let source = connection::open(database, Role::Reader)?;
    source.execute("VACUUM INTO ?1", [into])?;
    Ok(())
}

/// Checks the copy with `PRAGMA quick_check`, on a read-only connection.
fn check(copy: &Path) -> Result<(), BackupError> {
    let conn = Connection::open_with_flags(
        copy,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(StorageError::from)?;
    if passes_quick_check(&conn)? {
        Ok(())
    } else {
        Err(BackupError::CheckFailed)
    }
}

/// Whether `PRAGMA quick_check` finds the database on `conn` sound.
pub(super) fn passes_quick_check(conn: &Connection) -> Result<bool, StorageError> {
    let mut statement = conn.prepare("PRAGMA quick_check")?;
    let rows = statement
        .query_map([], |row| row.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows == ["ok"])
}

/// Syncs `folder`, so a rename in it is on disk.
pub(super) fn sync_folder(folder: &Path) -> Result<(), StorageError> {
    fs::File::open(folder)
        .and_then(|folder| folder.sync_all())
        .map_err(|error| StorageError::Internal(Box::new(error)))
}

/// Removes the oldest backups of `kind` beyond the number kept from the folder of `made`, the backup just made, and never that one, even when a clock set back gives it the oldest name. A failure is logged: the new backup is made either way.
pub(super) fn prune(made: &Path, kind: Kind) {
    let names = fs::read_dir(made.with_file_name("")).and_then(|entries| {
        entries
            .map(|entry| entry.map(|entry| entry.file_name()))
            .collect::<Result<Vec<_>, _>>()
    });
    let mut names: Vec<String> = match names {
        Ok(names) => names
            .into_iter()
            .filter_map(|name| name.into_string().ok())
            .filter(|name| name.starts_with(kind.prefix()) && name.ends_with(".db"))
            .collect(),
        Err(error) => {
            tracing::warn!(reason = %error, "old backups could not be listed");
            return;
        }
    };
    names.sort_unstable();
    let extra = names.len().saturating_sub(kind.kept());
    let earlier = names.iter().map(|name| made.with_file_name(name));
    for old in earlier.filter(|old| old != made).take(extra) {
        if let Err(error) = fs::remove_file(old) {
            tracing::warn!(reason = %error, "an old backup could not be removed");
        }
    }
}

impl Database {
    /// Makes a daily backup into `folder` and records it as a run of the backup job, whether it succeeds or fails. A backup that was made stays made when its run cannot be recorded. One backup runs at a time.
    pub(crate) async fn backup(
        &self,
        folder: &Path,
        now: Timestamp,
    ) -> Result<PathBuf, BackupError> {
        // The guard goes to the thread, so it is not released early when the caller goes away.
        let one_at_a_time = Arc::clone(&self.maintenance).lock_owned().await;
        let database = self.path.clone();
        let into = folder.to_path_buf();
        let made = tokio::task::spawn_blocking(move || {
            let _one_at_a_time = one_at_a_time;
            back_up(&database, &into, Kind::Daily, now)
        })
        .await
        .map_err(|error| StorageError::Internal(Box::new(error)))?;
        self.record_run(
            Job::Backup,
            now,
            made.as_ref().map(drop).map_err(ToString::to_string),
        )
        .await;
        made
    }
}

#[cfg(test)]
mod tests;
