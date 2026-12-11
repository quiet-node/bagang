//! Restore (ADR-0017 decision 15, ADR-0007 decision 10): replace the database with a checked backup made by the engine, safely.
//!
//! The steps, in order: check the backup; stop every connection thread after the jobs already queued, so no change reported as saved is lost; copy the backup to a temporary file in the data folder, upgrade it, and carry forward what a restore must never undo (removed keys, used key names, batch identifiers); back up the current database; remove the old write-ahead files; rename the temporary file over the database and sync the folder; open the write connection before the readers. Jobs submitted meanwhile wait in the queues and run on the restored database.

use super::backup::{BackupError, Kind, Temporary, passes_quick_check, safety_backup, sync_folder};
use super::connection::{self, Role};
use super::journal::{self, Actor, Mode, NewBatch, Operation};
use super::keys::CarriedKey;
use super::{
    Account, AccountId, ConnectionId, Database, NewerDatabase, Reader, SafetyBackup, SignInId,
    StorageError, upgrade, worker,
};
use crate::plaid::Environment;
use jiff::Timestamp;
use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};
use std::collections::HashSet;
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
    /// Plaid keys are stored, and the backup holds a provider connection made in another Plaid environment (ADR-0017 decision 15, ADR-0013 decision 12).
    #[error(
        "the backup holds bank connections made in Plaid's {} environment, and the stored Plaid keys belong to the {} environment",
        backup.as_str(),
        keys.as_str()
    )]
    EnvironmentMismatch {
        backup: Environment,
        keys: Environment,
    },
    /// The restore would lose provider connections made after the backup that the request does not accept, named by their identifiers (ADR-0017 decision 15).
    #[error(
        "the restore would lose the provider {}, made after the backup",
        named_connections(connections)
    )]
    LosesConnections { connections: Vec<ConnectionId> },
    #[error(transparent)]
    Storage(#[from] StorageError),
}

/// Provider connections named by their identifiers, as an error message names them: `connection 4` or `connections 4, 7`.
pub(crate) fn named_connections(connections: &[ConnectionId]) -> String {
    let ids: Vec<String> = connections.iter().map(|id| id.0.to_string()).collect();
    match ids.as_slice() {
        [one] => format!("connection {one}"),
        _ => format!("connections {}", ids.join(", ")),
    }
}

/// A provider connection the database holds, not removed, and a backup lacks: it was made after the backup, and a restore of the backup loses it with its Trial slot (ADR-0017 decision 15). It is named by its identifier and its accounts, never by its token or the provider's identifier.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct LostConnection {
    pub(crate) id: ConnectionId,
    pub(crate) accounts: Vec<Account>,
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

    /// Checks the backup at `backup` as a restore of it would, with `keys` the environment of the stored Plaid keys, and names every provider connection the restore would lose. It reads both databases on connections of its own, so it runs while the database waits for a restore too, and it changes nothing.
    pub(crate) async fn lost_connections(
        self: &Arc<Self>,
        backup: &Path,
        keys: Option<Environment>,
    ) -> Result<Vec<LostConnection>, RestoreError> {
        let database = Arc::clone(self);
        let backup = backup.to_path_buf();
        tokio::task::spawn_blocking(move || {
            let checked = database.check(&backup, keys)?;
            if database.newer().is_none()
                && let Some(id) = carried(&database.path)?.open_sign_in
            {
                return Err(RestoreError::SignInWaiting { id });
            }
            let current = connection::open(&database.path, Role::Reader)?;
            Ok(lost_connections(&current, &checked)?)
        })
        .await
        .map_err(|error| StorageError::Internal(Box::new(error)))?
    }

    /// Restores the backup at `backup`, made by this engine, with `keys` the environment of the stored Plaid keys, if any. A restore that would lose a provider connection made after the backup and not named in `accepted` is refused (ADR-0017 decision 15). The backup of the current database goes to `backups`, or to the data folder when `backups` cannot be reached. One restore or backup runs at a time. A restore cannot be undone.
    pub(crate) async fn restore(
        self: &Arc<Self>,
        backup: &Path,
        backups: &Path,
        keys: Option<Environment>,
        accepted: &[ConnectionId],
        now: Timestamp,
    ) -> Result<Restored, RestoreError> {
        let _one_at_a_time = self.maintenance.lock().await;
        let database = Arc::clone(self);
        let (backup, backups, accepted) = (
            backup.to_path_buf(),
            backups.to_path_buf(),
            accepted.to_vec(),
        );
        tokio::task::spawn_blocking(move || {
            database.restore_now(&backup, &backups, keys, &accepted, now)
        })
        .await
        .map_err(|error| StorageError::Internal(Box::new(error)))?
    }

    /// Checks the backup at `backup` and, when Plaid keys of the environment `keys` are stored, refuses one holding a provider connection made in another environment. Returns a read-only connection to the backup.
    fn check(&self, backup: &Path, keys: Option<Environment>) -> Result<Connection, RestoreError> {
        let checked = check_backup(backup, upgrade::newest(self.steps))?;
        if let Some(keys) = keys
            && let Some(&other) = environments(&checked)?.iter().find(|held| **held != keys)
        {
            return Err(RestoreError::EnvironmentMismatch {
                backup: other,
                keys,
            });
        }
        Ok(checked)
    }

    /// The restore's steps, on a thread that may block.
    fn restore_now(
        &self,
        backup: &Path,
        backups: &Path,
        keys: Option<Environment>,
        accepted: &[ConnectionId],
        now: Timestamp,
    ) -> Result<Restored, RestoreError> {
        let checked = self.check(backup, keys)?;
        let was_ready = self.newer().is_none();
        if was_ready {
            // The readers close first and the writer last: the last connection to close checkpoints the write-ahead file, which a read-only connection cannot do.
            self.readers.stop()?;
            self.writer.stop()?;
        }
        let replaced = self.replace_with(backup, &checked, accepted, backups, now, was_ready);
        drop(checked);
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
    /// A database that was serving, `was_ready`, is refused while a bank sign-in in it is open. A database newer than this engine runs no sign-in, so it has none to wait for. Then the restore is refused when it would lose a provider connection that the backup on `checked` lacks and `accepted` does not name; read here, with every connection stopped, no connection can be made after it.
    fn replace_with(
        &self,
        backup: &Path,
        checked: &Connection,
        accepted: &[ConnectionId],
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
        let current = connection::open(&self.path, Role::Reader)?;
        let unaccepted: Vec<ConnectionId> = lost_connections(&current, checked)?
            .into_iter()
            .map(|lost| lost.id)
            .filter(|id| !accepted.contains(id))
            .collect();
        drop(current);
        if !unaccepted.is_empty() {
            return Err(RestoreError::LosesConnections {
                connections: unaccepted,
            });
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

/// Refuses a file that is not a backup this engine made: one named by a relative path, one that cannot be read as a database, one in write-ahead mode, which is a live database and not a backup (ADR-0017 decision 5), one with no schema, one made by an engine newer than schema version `known`, and one that fails its check. Returns the read-only connection it checked the backup on.
fn check_backup(file: &Path, known: u32) -> Result<Connection, RestoreError> {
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
    Ok(conn)
}

/// The Plaid environment of each provider connection the database on `conn` holds, removed ones included, each named once. A database older than provider connections holds none.
fn environments(conn: &Connection) -> Result<Vec<Environment>, StorageError> {
    if !holds_table(conn, "provider_connections")? {
        return Ok(Vec::new());
    }
    Reader { conn }.connection_environments()
}

/// Every provider connection of the database on `current` not yet removed, whose provider item the database on `backup` lacks, oldest first, each with its accounts. A removed connection's item was already removed at Plaid, or Plaid no longer knows it, so a restore loses nothing live with it. The provider item tells them apart, not the identifier: an identifier can name another connection after an earlier restore.
fn lost_connections(
    current: &Connection,
    backup: &Connection,
) -> Result<Vec<LostConnection>, StorageError> {
    if !holds_table(current, "provider_connections")? {
        return Ok(Vec::new());
    }
    let kept: HashSet<String> = if holds_table(backup, "provider_connections")? {
        let mut statement = backup.prepare("SELECT provider_item FROM provider_connections")?;
        statement
            .query_map([], |row| row.get(0))?
            .collect::<Result<_, _>>()?
    } else {
        HashSet::new()
    };
    let mut statement = current.prepare(
        "SELECT id, provider_item FROM provider_connections WHERE removed_at IS NULL ORDER BY id",
    )?;
    let connections = statement
        .query_map([], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    let mut accounts = current.prepare(
        "SELECT id, name, institution, last_four, closed FROM accounts WHERE provider_connection_id = ?1 ORDER BY id",
    )?;
    let mut lost = Vec::new();
    for (id, item) in connections {
        if kept.contains(&item) {
            continue;
        }
        let held = accounts
            .query_map(params![id], |row| {
                Ok(Account {
                    id: AccountId(row.get(0)?),
                    name: row.get(1)?,
                    institution: row.get(2)?,
                    last_four: row.get(3)?,
                    closed: row.get(4)?,
                })
            })?
            .collect::<Result<_, _>>()?;
        lost.push(LostConnection {
            id: ConnectionId(id),
            accounts: held,
        });
    }
    Ok(lost)
}

/// What the database being replaced holds that a restore carries forward.
struct Carried {
    keys: Vec<CarriedKey>,
    /// The highest batch identifier it ever gave.
    last_batch: i64,
    /// Its open bank sign-in, waiting or answering, if any.
    open_sign_in: Option<SignInId>,
}

/// Whether the database on `conn` holds the table `name`, which a database of an older engine can lack.
fn holds_table(conn: &Connection, name: &str) -> Result<bool, StorageError> {
    Ok(conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM sqlite_schema WHERE type = 'table' AND name = ?1)",
        [name],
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
    let open_sign_in = if holds_table(&conn, "sign_in_sessions")? {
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
    if holds_table(&tx, "sign_in_sessions")? {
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
