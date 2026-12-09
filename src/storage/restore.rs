//! Restore (ADR-0017 decision 15, ADR-0007 decision 10): replace the database with a checked backup made by the engine, safely.
//!
//! The steps, in order: check the backup; stop every connection thread after the jobs already queued, so no change reported as saved is lost; copy the backup to a temporary file in the data folder, upgrade it, and carry forward what a restore must never undo (removed keys, used key names, batch identifiers); back up the current database; remove the old write-ahead files; rename the temporary file over the database and sync the folder; open the write connection before the readers. Jobs submitted meanwhile wait in the queues and run on the restored database.

use super::backup::{BackupError, Kind, Temporary, passes_quick_check, safety_backup, sync_folder};
use super::connection::{self, Role};
use super::journal::{self, Actor, Mode, NewBatch, Operation};
use super::keys::CarriedKey;
use super::{Database, NewerDatabase, SafetyBackup, SignInId, StorageError, upgrade, worker};
use jiff::Timestamp;
use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::{Arc, PoisonError};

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
    /// A bank sign-in is open, so its token could be written into a database about to be replaced (ADR-0017 decision 15).
    #[error("bank sign-in {} is open; finish or cancel it before a restore", id.0)]
    SignInWaiting { id: SignInId },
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
        Self::waiting(path, newer, upgrade::STEPS)
    }

    /// A database newer than an engine that knows the upgrade steps `steps`, waiting for a restore.
    pub(super) fn waiting(
        path: &Path,
        newer: NewerDatabase,
        steps: &'static [upgrade::Step],
    ) -> Self {
        Self {
            readers: worker::Worker::closed("bagang-reader"),
            writer: worker::Worker::closed("bagang-writer"),
            path: path.to_path_buf(),
            maintenance: tokio::sync::Mutex::new(()),
            newer: std::sync::Mutex::new(Some(newer)),
            steps,
        }
    }

    /// The newer database this one waits to replace, if it is one.
    pub(crate) fn newer(&self) -> Option<NewerDatabase> {
        *self.newer.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Restores the backup at `backup`, made by this engine. The backup of the current database goes to `backups`, or to the data folder when `backups` cannot be reached. One restore or backup runs at a time. A restore cannot be undone.
    pub(crate) async fn restore(
        self: &Arc<Self>,
        backup: &Path,
        backups: &Path,
        now: Timestamp,
    ) -> Result<Restored, RestoreError> {
        let _one_at_a_time = self.maintenance.lock().await;
        let database = Arc::clone(self);
        let (backup, backups) = (backup.to_path_buf(), backups.to_path_buf());
        tokio::task::spawn_blocking(move || database.restore_now(&backup, &backups, now))
            .await
            .map_err(|error| StorageError::Internal(Box::new(error)))?
    }

    /// The restore's steps, on a thread that may block.
    fn restore_now(
        &self,
        backup: &Path,
        backups: &Path,
        now: Timestamp,
    ) -> Result<Restored, RestoreError> {
        check_backup(backup, upgrade::newest(self.steps))?;
        let was_ready = self.newer().is_none();
        if was_ready {
            // The readers close first and the writer last: the last connection to close checkpoints the write-ahead file, which a read-only connection cannot do.
            self.readers.stop()?;
            self.writer.stop()?;
        }
        let replaced = self.replace_with(backup, backups, now, was_ready);
        if (replaced.is_ok() || was_ready)
            && let Err(error) = self.reopen()
        {
            // The connections are closed and cannot open again; a server that cannot reach its database must not run on (ADR-0026 decision 17), and the service manager starts it again.
            tracing::error!(reason = %error, "the database could not be opened after a restore");
            panic!("the database could not be opened after a restore: {error}");
        }
        replaced.map(|before_restore| Restored { before_restore })
    }

    /// Prepares the restored file beside the database, backs up the current database, and puts the restored file in place. Until the rename, a failure leaves the current database as it was, and a failure before the backup removes no earlier backup.
    ///
    /// A database that was serving, `was_ready`, is refused while a bank sign-in in it is open. A database newer than this engine runs no sign-in, so it has none to wait for.
    fn replace_with(
        &self,
        backup: &Path,
        backups: &Path,
        now: Timestamp,
        was_ready: bool,
    ) -> Result<SafetyBackup, RestoreError> {
        let data = self
            .path
            .parent()
            .ok_or_else(|| StorageError::Internal("the database file has no folder".into()))?;
        let carried = carried(&self.path)?;
        if was_ready && let Some(id) = carried.open_sign_in {
            return Err(RestoreError::SignInWaiting { id });
        }
        let prepared = Temporary::create(&self.path).map_err(internal)?;
        let mut from = fs::File::open(backup).map_err(internal)?;
        let mut into = fs::OpenOptions::new()
            .write(true)
            .open(&prepared.0)
            .map_err(internal)?;
        std::io::copy(&mut from, &mut into).map_err(internal)?;
        into.sync_all().map_err(internal)?;
        drop(into);
        prepare(&prepared.0, &carried, now, self.steps)?;
        fs::File::open(&prepared.0)
            .and_then(|file| file.sync_all())
            .map_err(internal)?;
        // Last before the rename: the backup's own prune may remove the oldest earlier backup, which can be the file just restored, already copied.
        let before_restore = safety_backup(&self.path, backups, data, Kind::BeforeRestore, now)?;
        replace(&self.path, &prepared.0)?;
        Ok(before_restore)
    }

    /// Opens the write connection, then the readers, on the database file, and serves again.
    fn reopen(&self) -> Result<(), StorageError> {
        let (writer, readers) = super::connect(&self.path, self.steps)?.map_err(|newer| {
            StorageError::Internal(format!("the restored database is newer: {newer}").into())
        })?;
        self.writer.resume(vec![writer])?;
        self.readers.resume(readers)?;
        *self.newer.lock().unwrap_or_else(PoisonError::into_inner) = None;
        Ok(())
    }
}

/// Refuses a file that is not a backup this engine made: one named by a relative path, one that cannot be read as a database, one in write-ahead mode, which is a live database and not a backup (ADR-0017 decision 5), one with no schema, one made by an engine newer than schema version `known`, and one that fails its check.
fn check_backup(file: &Path, known: u32) -> Result<(), RestoreError> {
    let refuse = |reason| RestoreError::NotABackup {
        file: file.to_path_buf(),
        reason,
    };
    if !file.is_absolute() {
        return Err(refuse("name it by its full path"));
    }
    let conn = Connection::open_with_flags(
        file,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|_| refuse("it cannot be read"))?;
    let mode: String = conn
        .pragma_query_value(None, "journal_mode", |row| row.get(0))
        .map_err(|_| refuse("it is not a database"))?;
    if mode == "wal" {
        return Err(refuse("it is a live database, not a backup"));
    }
    let found = upgrade::user_version(&conn).map_err(|_| refuse("it is not a database"))?;
    if found == 0 {
        return Err(refuse("it holds no schema of this engine"));
    }
    if found > known {
        return Err(RestoreError::Newer { found, known });
    }
    if !passes_quick_check(&conn).map_err(|_| refuse("it failed its check"))? {
        return Err(refuse("it failed its check"));
    }
    Ok(())
}

/// What the database being replaced holds that a restore carries forward.
struct Carried {
    keys: Vec<CarriedKey>,
    /// The highest batch identifier it ever gave.
    last_batch: i64,
    /// Its open bank sign-in, waiting or answering, if any.
    open_sign_in: Option<SignInId>,
}

/// Whether the database on `conn` holds the sign-in sessions table, which a test that plays an older engine lacks.
fn holds_sign_ins(conn: &Connection) -> Result<bool, StorageError> {
    Ok(conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM sqlite_schema WHERE type = 'table' AND name = 'sign_in_sessions')",
        [],
        |row| row.get(0),
    )?)
}

/// Reads the keys, the highest batch identifier, and the open bank sign-in of the database at `path`, on a read-only connection.
fn carried(path: &Path) -> Result<Carried, StorageError> {
    let conn = connection::open(path, Role::Reader)?;
    let mut statement =
        conn.prepare("SELECT id, name, kind, hash, removed_at FROM keys ORDER BY id")?;
    let keys = statement
        .query_map([], |row| {
            Ok(CarriedKey {
                id: row.get(0)?,
                name: row.get(1)?,
                kind: row.get(2)?,
                hash: row.get(3)?,
                removed_at: row.get(4)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    let last_batch = conn.query_row(
        "SELECT max(
             coalesce((SELECT seq FROM sqlite_sequence WHERE name = 'batches'), 0),
             coalesce((SELECT max(id) FROM batches), 0))",
        [],
        |row| row.get(0),
    )?;
    let open_sign_in = if holds_sign_ins(&conn)? {
        conn.query_row(
            "SELECT id FROM sign_in_sessions WHERE state IN ('waiting', 'answering')",
            [],
            |row| row.get(0).map(SignInId),
        )
        .optional()?
    } else {
        None
    };
    Ok(Carried {
        keys,
        last_batch,
        open_sign_in,
    })
}

/// Upgrades the restored copy at `file` with `steps` and carries forward what the replaced database held, then leaves write-ahead mode, so the copy is one file with no write-ahead file beside it. A bank sign-in open in the backup is cancelled and its token dropped: its result belonged to the database the backup was made from.
fn prepare(
    file: &Path,
    carried: &Carried,
    now: Timestamp,
    steps: &[upgrade::Step],
) -> Result<(), StorageError> {
    let mut conn = connection::open(file, Role::Writer)?;
    if let upgrade::Outcome::Newer(newer) = upgrade::run(&mut conn, steps)? {
        return Err(StorageError::Internal(
            format!("the backup is newer: {newer}").into(),
        ));
    }
    // A batch identifier is never given twice (ADR-0003 decision 4, readiness finding S3).
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute(
        "UPDATE sqlite_sequence SET seq = ?1 WHERE name = 'batches' AND seq < ?1",
        params![carried.last_batch],
    )?;
    tx.execute(
        "INSERT INTO sqlite_sequence (name, seq) SELECT 'batches', ?1
         WHERE NOT EXISTS (SELECT 1 FROM sqlite_sequence WHERE name = 'batches')",
        params![carried.last_batch],
    )?;
    if holds_sign_ins(&tx)? {
        tx.execute(
            "UPDATE sign_in_sessions SET state = 'cancelled', ended_at = ?1, access_token = NULL, provider_item = NULL
             WHERE state IN ('waiting', 'answering')",
            params![now.as_millisecond()],
        )?;
    }
    tx.commit()?;
    let batch = NewBatch {
        actor: Actor::Engine,
        operation: Operation::Restore,
        now,
    };
    journal::write_batch(&mut conn, &batch, Mode::Save, |journal| {
        carried
            .keys
            .iter()
            .try_for_each(|key| journal.carry_key(key))
    })?;
    conn.pragma_update(None, "journal_mode", "DELETE")?;
    Ok(())
}

/// Puts the prepared file `prepared` in place of the database at `database`: removes the database's write-ahead files first, so the new file is never paired with them, renames, and syncs the folder.
pub(super) fn replace(database: &Path, prepared: &Path) -> Result<(), StorageError> {
    for suffix in ["-wal", "-shm"] {
        let mut name = database.as_os_str().to_owned();
        name.push(suffix);
        match fs::remove_file(PathBuf::from(name)) {
            Ok(()) => {}
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(StorageError::Internal(Box::new(error))),
        }
    }
    fs::rename(prepared, database).map_err(|error| StorageError::Internal(Box::new(error)))?;
    let folder = database
        .parent()
        .ok_or_else(|| StorageError::Internal("the database file has no folder".into()))?;
    sync_folder(folder).map_err(|error| match error {
        BackupError::Storage(error) => error,
        other => StorageError::Internal(Box::new(other)),
    })
}

fn internal(error: std::io::Error) -> RestoreError {
    RestoreError::Storage(StorageError::Internal(Box::new(error)))
}

#[cfg(test)]
mod tests;
