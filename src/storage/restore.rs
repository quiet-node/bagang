//! Restore (ADR-0017 decision 15, ADR-0007 decision 10): replace the database with a checked backup made by the engine, safely.
//!
//! The steps, in order: copy the backup to a temporary file in the data folder and check the copy, so the file put in place is the file checked; stop every connection thread after the jobs already queued, so no change reported as saved is lost; move the changes still in the write-ahead file into the database file; upgrade the copy, and carry forward what a restore must never undo (removed keys, used key names, batch identifiers); back up the current database; move any change saved since into the database file; remove the old write-ahead files; rename the temporary file over the database and sync the folder; remove the oldest backups made by earlier restores; open the write connection before the readers. Jobs submitted meanwhile wait in the queues and run on the restored database.

use super::backup::{
    BackupError, Kind, Temporary, passes_quick_check, prune, safety_backup, sync_folder, withdraw,
};
use super::connection::{self, Role};
use super::journal::{self, Actor, Mode, NewBatch, Operation};
use super::keys::CarriedKey;
use super::sign_in::{DroppedConnection, KEEP_DROPPED};
use super::sync::environment;
use super::{
    Account, AccountId, ConnectionId, Database, NewerDatabase, Reader, SafetyBackup, SignInId,
    StorageError, upgrade, worker,
};
use crate::plaid::Environment;
use crate::secret::Secret;
use crate::sign_in::RESULT_KEPT;
use jiff::Timestamp;
use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};
use rustix::fs::OFlags;
use std::collections::{BTreeSet, HashSet};
use std::fs;
use std::io::{ErrorKind, Read};
use std::os::fd::IntoRawFd;
use std::os::unix::fs::{FileExt, MetadataExt, OpenOptionsExt};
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
    /// The backup of the current database, made before the restore, failed, so the database was not replaced.
    #[error("the backup of the current database failed, so the database was not replaced: {0}")]
    Backup(#[from] BackupError),
    /// A bank sign-in is open, so its token could be written into a database about to be replaced (ADR-0017 decision 15).
    #[error("bank sign-in {} is open; finish or cancel it before a restore", id.0)]
    SignInWaiting { id: SignInId },
    /// The backup holds a provider connection, one still to be removed at Plaid, or a cancelled bank sign-in that may still make one, of another Plaid environment than `keys`: that of the stored Plaid keys or, with none stored, that of what the restore carries over (ADR-0017 decision 15, ADR-0013 decision 12).
    #[error(
        "the backup holds bank connections, or a cancelled bank sign-in that may still make one, of Plaid's {} environment, and this data folder belongs to the {} environment",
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
    /// The disk that holds the data folder, `folder`, has no room for the restore. `left` is the backup made first when it stays; with none, nothing was changed. A full disk that stops that backup is [`BackupError::DiskFull`], or [`BackupError::Unreachable`] with a source of the kind `StorageFull` when its folder or file cannot be created.
    #[error("there is not enough free space in {}", folder.display())]
    DiskFull {
        folder: PathBuf,
        left: Option<PathBuf>,
        #[source]
        source: StorageError,
    },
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
            maintenance: Arc::new(tokio::sync::Mutex::new(())),
            environment: tokio::sync::Mutex::new(()),
            newer: std::sync::Mutex::new(Some(newer)),
            steps,
        }
    }

    /// The newer database this one waits to replace, if it is one.
    pub(crate) fn newer(&self) -> Option<NewerDatabase> {
        *self.newer.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Checks the backup at `backup` as a restore of it would, with `keys` the environment of the stored Plaid keys, and names every provider connection the restore would lose. It is given no time, so it leaves a cancelled bank sign-in of another environment to the restore. It reads a copy of the backup and the current database on connections of its own, so it runs while the database waits for a restore too, and it changes nothing. It waits for a running backup or restore, so one copy at a time takes room on the disk.
    pub(crate) async fn lost_connections(
        self: &Arc<Self>,
        backup: &Path,
        keys: Option<Environment>,
    ) -> Result<Vec<LostConnection>, RestoreError> {
        // A check that waits holds no thread, as a running backup or restore needs one. The guard goes to the thread, so it is not released early when the caller goes away.
        let one_at_a_time = Arc::clone(&self.maintenance).lock_owned().await;
        let database = Arc::clone(self);
        let backup = backup.to_path_buf();
        tokio::task::spawn_blocking(move || {
            let _one_at_a_time = one_at_a_time;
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
        let one_at_a_time = Arc::clone(&self.maintenance).lock_owned().await;
        let database = Arc::clone(self);
        let (backup, backups, accepted) = (
            backup.to_path_buf(),
            backups.to_path_buf(),
            accepted.to_vec(),
        );
        tokio::task::spawn_blocking(move || {
            let _one_at_a_time = one_at_a_time;
            database.restore_now(&backup, &backups, keys, &accepted, now)
        })
        .await
        .map_err(|error| StorageError::Internal(Box::new(error)))?
    }

    /// Checks the backup at `backup` as `check_copy` does, on a copy that is removed again, comparing no cancelled bank sign-in. SQLite opens a file by its path, so it could open a file that replaced the backup after its type was read, or a named pipe beside the backup that has the name of its journal.
    fn check(&self, backup: &Path, keys: Option<Environment>) -> Result<Connection, RestoreError> {
        let copy = self.copy_of(backup)?;
        // The connection keeps the copy open after its name is removed.
        self.check_copy(backup, &copy.0, keys, None)
    }

    /// Copies the backup at `backup` to a temporary file beside the database, once `open_backup` and `stated_length` accept it. The copy is judged by its own header again, as a program can write to the backup meanwhile. It is not copied when that would leave less free than the current database takes, so a large file cannot fill the disk the engine writes to.
    fn copy_of(&self, backup: &Path) -> Result<Temporary, RestoreError> {
        let mut shared = self.path.clone().into_os_string();
        shared.push("-shm");
        let from = open_backup(backup, &[&self.path, Path::new(&shared)])?;
        let length = stated_length(backup, &from)?;
        let current = fs::metadata(&self.path).map_err(internal)?.len();
        let not_written =
            |error: std::io::Error| self.not_written(StorageError::Internal(Box::new(error)));
        let copy = Temporary::create(&self.path).map_err(not_written)?;
        let mut into = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&copy.0)
            .map_err(internal)?;
        let disk = rustix::fs::fstatvfs(&into).map_err(|error| internal(error.into()))?;
        if length.saturating_add(current) > disk.f_bavail.saturating_mul(disk.f_frsize) {
            return Err(not_written(std::io::Error::new(
                ErrorKind::StorageFull,
                "the disk has no room for a copy of the backup",
            )));
        }
        std::io::copy(&mut from.take(length), &mut into).map_err(not_written)?;
        stated_length(backup, &into)?;
        Ok(copy)
    }

    /// The failure `source` of a write in the data folder before the restored database is put in place: a full disk names the folder.
    fn not_written(&self, source: StorageError) -> RestoreError {
        match self.path.parent() {
            Some(folder) if source.is_disk_full() => RestoreError::DiskFull {
                folder: folder.to_path_buf(),
                left: None,
                source,
            },
            _ => source.into(),
        }
    }

    /// The failure `error` of [`replace`], after the backup `made` was made. A full disk at the rename changed nothing when the database is still the file `current` names, so `made` is removed then. After any other failure `made` stays, and a full disk names it.
    fn not_replaced(&self, error: NotReplaced, current: (u64, u64), made: &Path) -> RestoreError {
        let (at_rename, source) = match error {
            NotReplaced::BeforeRename(source) => (false, source),
            NotReplaced::AtRename(source) => (true, source),
        };
        let mut error = self.not_written(source);
        if let RestoreError::DiskFull { left, .. } = &mut error {
            let unchanged = at_rename && identity(&self.path).is_ok_and(|file| file == current);
            *left = if unchanged {
                withdraw(made)
            } else {
                Some(made.to_path_buf())
            };
        }
        error
    }

    /// Checks the backup at `backup` by reading `read`, a copy of it, and refuses one holding a provider connection, one still to be removed at Plaid, or a cancelled bank sign-in that may still make one, of another environment than `keys`, that of the stored Plaid keys. With no keys stored, it compares with what the restore carries over instead, so one database never holds both environments. A cancelled bank sign-in may still make a connection when its address expires after `since`; with none given, no cancelled one is compared. Returns a read-only connection to `read`.
    fn check_copy(
        &self,
        backup: &Path,
        read: &Path,
        keys: Option<Environment>,
        since: Option<Timestamp>,
    ) -> Result<Connection, RestoreError> {
        let checked = check_backup(backup, read, self.steps)?;
        let carried = carried(&self.path)?;
        if let Some(keys) = keys.or_else(|| carried.environment(since))
            && let Some(&other) = environments(&checked, &carried, since)?
                .iter()
                .find(|held| **held != keys)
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
        let prepared = self.copy_of(backup)?;
        let checked = self.check_copy(backup, &prepared.0, keys, Some(now - RESULT_KEPT))?;
        let was_ready = self.newer().is_none();
        if was_ready {
            // The readers close first and the writer last: the last connection to close checkpoints the write-ahead file, which a read-only connection cannot do.
            self.readers.stop()?;
            self.writer.stop()?;
        }
        let replaced = self.replace_with(prepared, checked, accepted, backups, now, was_ready);
        if (replaced.is_ok() || was_ready)
            && let Err(error) = self.reopen()
        {
            // The connections are closed and cannot open again; a server that cannot reach its database must not run on (ADR-0026 decision 17), and the service manager starts it again.
            tracing::error!(reason = %error, "the database could not be opened after a restore");
            panic!("the database could not be opened after a restore: {error}");
        }
        replaced.map(|before_restore| Restored { before_restore })
    }

    /// Prepares the checked copy `prepared` of the backup, read on `checked`, backs up the current database, and puts the copy in place. Until the rename, a failure leaves every change of the current database and every earlier backup.
    ///
    /// A database that was serving, `was_ready`, is refused while a bank sign-in in it is open. A database newer than this engine runs no sign-in, so it has none to wait for. Then the restore is refused when it would lose a provider connection that the backup on `checked` lacks and `accepted` does not name; read here, with every connection stopped, no connection can be made after it.
    fn replace_with(
        &self,
        prepared: Temporary,
        checked: Connection,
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
        let unaccepted: Vec<ConnectionId> = lost_connections(&current, &checked)?
            .into_iter()
            .map(|lost| lost.id)
            .filter(|id| !accepted.contains(id))
            .collect();
        drop(current);
        drop(checked);
        if !unaccepted.is_empty() {
            return Err(RestoreError::LosesConnections {
                connections: unaccepted,
            });
        }
        // `replace` does this again. Done here first, a full disk or another program refuses the restore before it makes a backup.
        fold(&self.path).map_err(|error| self.not_written(error))?;
        prepare(&prepared.0, &carried, now, self.steps).map_err(|error| self.not_written(error))?;
        fs::File::open(&prepared.0)
            .and_then(|file| file.sync_all())
            .map_err(|error| self.not_written(StorageError::Internal(Box::new(error))))?;
        let current = identity(&self.path).map_err(internal)?;
        let before_restore = safety_backup(&self.path, backups, data, Kind::BeforeRestore, now)?;
        replace(&self.path, &prepared.0)
            .map_err(|error| self.not_replaced(error, current, &before_restore.file))?;
        // The restored database is in place by now, so a failure here is not a disk that stopped the restore.
        sync_folder(data)?;
        prune(&before_restore.file, Kind::BeforeRestore);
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

/// Why a path that names no regular file is refused.
const NOT_REGULAR: &str = "it is not a regular file";

/// Why the live database is refused.
const LIVE_DATABASE: &str = "it is a live database, not a backup";

/// Why a file that SQLite cannot read is refused.
const NOT_A_DATABASE: &str = "it is not a database";

/// Opens the backup at `file` for reading. A file named by a relative path, one that cannot be opened, one that is not a regular file, and one of `live`, the live database and its shared memory file, are refused. It is judged by its path first and then again by the open file, so a path replaced meanwhile is judged by what is read. It is opened without waiting, as a named pipe that replaced it would otherwise wait for a writer.
///
/// SQLite drops its locks on a file when this process closes any handle to it. So a live file is refused by its path before it is opened, and one that replaced the path just after that is refused with its handle left open for good.
fn open_backup(file: &Path, live: &[&Path]) -> Result<fs::File, RestoreError> {
    let refuse = |reason| RestoreError::NotABackup {
        file: file.to_path_buf(),
        reason,
    };
    let is_live = |found: &fs::Metadata| {
        live.iter().any(|live| {
            fs::metadata(live)
                .is_ok_and(|live| (live.dev(), live.ino()) == (found.dev(), found.ino()))
        })
    };
    if !file.is_absolute() {
        return Err(refuse("name it by its full path"));
    }
    let unreadable = |_| refuse("it cannot be read");
    let named = fs::metadata(file).map_err(unreadable)?;
    if is_live(&named) {
        return Err(refuse(LIVE_DATABASE));
    }
    // Opening a device can act on it.
    if !named.is_file() {
        return Err(refuse(NOT_REGULAR));
    }
    let from = fs::OpenOptions::new()
        .read(true)
        .custom_flags((OFlags::NONBLOCK | OFlags::NOCTTY).bits().cast_signed())
        .open(file)
        .map_err(unreadable)?;
    let opened = from.metadata().map_err(internal)?;
    if is_live(&opened) {
        // The raw handle closes nothing when it is dropped.
        let _ = from.into_raw_fd();
        return Err(refuse(LIVE_DATABASE));
    }
    if !opened.is_file() {
        return Err(refuse(NOT_REGULAR));
    }
    Ok(from)
}

/// The length of the database in `from`, the open backup at `file` or a copy of it, as its header states it: the page size times the number of pages. Refused by the header alone are a file that is not a SQLite database, one in write-ahead mode, which is a live database and not a backup (ADR-0017 decision 5), and one of another length than it states. SQLite is not asked for the mode, as it makes two more files beside such a database when it reads it, and leaves them there.
fn stated_length(file: &Path, from: &fs::File) -> Result<u64, RestoreError> {
    let refuse = |reason| RestoreError::NotABackup {
        file: file.to_path_buf(),
        reason,
    };
    let mut header = [0; 100];
    from.read_exact_at(&mut header, 0)
        .map_err(|error| match error.kind() {
            ErrorKind::UnexpectedEof => refuse(NOT_A_DATABASE),
            _ => internal(error),
        })?;
    if !header.starts_with(b"SQLite format 3\0") {
        return Err(refuse(NOT_A_DATABASE));
    }
    // The read version, which is 2 in write-ahead mode.
    if header[19] == 2 {
        return Err(refuse(LIVE_DATABASE));
    }
    // A page size of 65536 does not fit its two bytes and is written as 1.
    let page = match u16::from_be_bytes([header[16], header[17]]) {
        1 => 65536,
        size => u64::from(size),
    };
    let pages = u32::from_be_bytes([header[28], header[29], header[30], header[31]]);
    let length = page * u64::from(pages);
    if from.metadata().map_err(internal)?.len() != length {
        return Err(refuse("its size is not the size it states"));
    }
    Ok(length)
}

/// Refuses the file named `file`, read at `read`, a copy of it, when it is not a backup this engine made: one that cannot be read as a database, one with no schema, one made by an engine newer than the upgrade steps `steps` reach, one whose schema is not the schema `steps` make for its version, and one that fails its check. The schema is untrusted while it is read, so nothing in it runs, and it is compared before the check reads any table. Returns the read-only connection it checked `read` on.
fn check_backup(
    file: &Path,
    read: &Path,
    steps: &[upgrade::Step],
) -> Result<Connection, RestoreError> {
    let refuse = |reason| RestoreError::NotABackup {
        file: file.to_path_buf(),
        reason,
    };
    let conn = Connection::open_with_flags(
        read,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|_| refuse("it cannot be read"))?;
    conn.pragma_update(None, "trusted_schema", false)
        .map_err(|_| refuse("it cannot be read"))?;
    let found = upgrade::user_version(&conn).map_err(|_| refuse(NOT_A_DATABASE))?;
    if found == 0 {
        return Err(refuse("it holds no schema of this engine"));
    }
    let known = upgrade::newest(steps);
    if found > known {
        return Err(RestoreError::Newer { found, known });
    }
    let held = schema(&conn).map_err(|_| refuse(NOT_A_DATABASE))?;
    let made = engine_schema(steps, found)?;
    if !made.is_subset(&held) || !held.difference(&made).all(made_by_sqlite) {
        return Err(refuse("its schema is not this engine's"));
    }
    if !passes_quick_check(&conn).map_err(|_| refuse("it failed its check"))? {
        return Err(refuse("it failed its check"));
    }
    Ok(conn)
}

/// The highest batch identifier given in the database on `conn`, as SQLite finds it: the higher of the sequence, read as a whole number, and the highest in the table. After `i64::MAX` none is left, and SQLite then calls the disk full.
fn last_batch(conn: &Connection) -> Result<i64, StorageError> {
    Ok(conn.query_row(
        "SELECT max(
             coalesce((SELECT CAST(seq AS INTEGER) FROM sqlite_sequence WHERE name = 'batches'), 0),
             coalesce((SELECT max(id) FROM batches), 0))",
        [],
        |row| row.get(0),
    )?)
}

/// One object of a schema as `sqlite_schema` records it: its type, name, table, and SQL text, which SQLite leaves empty for the index of a key or unique constraint.
type SchemaObject = (String, String, String, Option<String>);

/// The tables SQLite itself adds to a database when the engine runs `PRAGMA optimize`, with the SQL text SQLite gives them. A backup may hold them though a fresh database lacks them.
const SQLITE_STATISTICS: [(&str, &str); 2] = [
    ("sqlite_stat1", "CREATE TABLE sqlite_stat1(tbl,idx,stat)"),
    (
        "sqlite_stat4",
        "CREATE TABLE sqlite_stat4(tbl,idx,neq,nlt,ndlt,sample)",
    ),
];

/// Every object of the schema of the database on `conn`.
fn schema(conn: &Connection) -> Result<BTreeSet<SchemaObject>, rusqlite::Error> {
    let mut statement = conn.prepare("SELECT type, name, tbl_name, sql FROM sqlite_schema")?;
    statement
        .query_map([], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })?
        .collect()
}

/// The schema of a fresh database that the upgrade steps `steps` bring to schema version `version`.
fn engine_schema(
    steps: &[upgrade::Step],
    version: u32,
) -> Result<BTreeSet<SchemaObject>, StorageError> {
    let mut conn = Connection::open_in_memory()?;
    let reached = steps.partition_point(|step| step.version <= version);
    upgrade::run(&mut conn, &steps[..reached])?;
    Ok(schema(&conn)?)
}

/// Whether `object` is one of the statistics tables SQLite adds, exactly as SQLite makes it.
fn made_by_sqlite(object: &SchemaObject) -> bool {
    let (kind, name, table, sql) = object;
    SQLITE_STATISTICS.iter().any(|&(statistics, text)| {
        kind == "table" && name == statistics && table == statistics && sql.as_deref() == Some(text)
    })
}

/// The Plaid environment of each provider connection the database on `conn` holds, removed ones included, of each one still to be removed at Plaid, and of each cancelled connect that may still make one: its address expires after `since`, and neither it nor `carried` holds it as settled. With no `since`, no cancelled connect is read. A database of an older engine can lack either table.
fn environments(
    conn: &Connection,
    carried: &Carried,
    since: Option<Timestamp>,
) -> Result<Vec<Environment>, StorageError> {
    if holds_table(conn, "connections_to_remove")? {
        let reader = Reader { conn };
        let mut held = reader.connection_environments()?;
        // An open one does not count, as a restore sets it aside.
        if let Some(since) = since {
            held.extend(
                reader
                    .cancelled_connects(since)?
                    .iter()
                    .filter(|connect| !carried.settled(&connect.link_token))
                    .filter_map(|connect| Environment::of_link_token(&connect.link_token)),
            );
        }
        return Ok(held);
    }
    if !holds_table(conn, "provider_connections")? {
        return Ok(Vec::new());
    }
    conn.prepare("SELECT DISTINCT environment FROM provider_connections ORDER BY environment")?
        .query_map([], |row| row.get::<_, String>(0))?
        .map(|name| environment(&name?))
        .collect()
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
    /// The connections it still has to remove at Plaid.
    to_remove: Vec<DroppedConnection>,
    /// Its cancelled connects, without those a restore set aside, whose end it does not know. The owner may still have finished one that is not settled at Plaid.
    cancelled: Vec<CancelledConnect>,
}

impl Carried {
    /// The Plaid environment of a connection still to be removed, or of a cancelled connect that is not settled and whose address expires after `since`, if there is one. With no `since`, no cancelled connect counts.
    fn environment(&self, since: Option<Timestamp>) -> Option<Environment> {
        self.to_remove
            .first()
            .map(|dropped| dropped.environment)
            .or_else(|| {
                let since = since?.as_millisecond();
                self.cancelled
                    .iter()
                    .filter(|connect| !connect.settled && connect.expires_at > since)
                    .find_map(|connect| Environment::of_link_token(&connect.link_token))
            })
    }

    /// Whether it knows what became of the cancelled connect whose link token is `link_token`.
    fn settled(&self, link_token: &Secret) -> bool {
        self.cancelled
            .iter()
            .any(|connect| connect.settled && connect.link_token.expose() == link_token.expose())
    }
}

/// A cancelled connect, as its row holds it. The times are in milliseconds.
struct CancelledConnect {
    link_token: Secret,
    url: Secret,
    created_at: i64,
    expires_at: i64,
    ended_at: i64,
    settled: bool,
}

/// Whether the database on `conn` holds the table `name`, which a database of an older engine can lack.
fn holds_table(conn: &Connection, name: &str) -> Result<bool, StorageError> {
    Ok(conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM sqlite_schema WHERE type = 'table' AND name = ?1)",
        [name],
        |row| row.get(0),
    )?)
}

/// Whether `conn` has the column `column` in the table `table`, which an engine with fewer upgrade steps does not make.
fn holds_column(conn: &Connection, table: &str, column: &str) -> Result<bool, StorageError> {
    Ok(conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM pragma_table_info(?1) WHERE name = ?2)",
        [table, column],
        |row| row.get(0),
    )?)
}

/// Reads the keys, the highest batch identifier, the open bank sign-in, the connections still to be removed, and the cancelled connects not set aside of the database at `path`, on a read-only connection.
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
    let last_batch = last_batch(&conn)?;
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
    // One upgrade step added this table and the column `settled`.
    let (to_remove, cancelled) = if holds_table(&conn, "connections_to_remove")? {
        let cancelled = conn
            .prepare(
                "SELECT link_token, url, created_at, expires_at, ended_at, settled FROM sign_in_sessions
                 WHERE kind = 'connect' AND state = 'cancelled' AND settled IN (0, 1) ORDER BY id",
            )?
            .query_map([], |row| {
                Ok(CancelledConnect {
                    link_token: Secret::new(row.get(0)?),
                    url: Secret::new(row.get(1)?),
                    created_at: row.get(2)?,
                    expires_at: row.get(3)?,
                    ended_at: row.get(4)?,
                    settled: row.get(5)?,
                })
            })?
            .collect::<Result<_, _>>()?;
        (Reader { conn: &conn }.connections_to_remove()?, cancelled)
    } else {
        (Vec::new(), Vec::new())
    };
    Ok(Carried {
        keys,
        last_batch,
        open_sign_in,
        to_remove,
        cancelled,
    })
}

/// Upgrades the restored copy at `file` with `steps` and carries forward what the replaced database held, then leaves write-ahead mode, so the copy is one file with no write-ahead file beside it. A bank sign-in open in the backup is cancelled and its token dropped: its result belonged to the database the backup was made from. It is set aside as well, so the engine never removes its connection at Plaid, which may be one the replaced database holds. Since when the bank's lists leave out an account is forgotten. Whether a cancelled connect is settled is then taken from the replaced database when that holds it and did not set it aside, as it knows what became of it since the backup.
fn prepare(
    file: &Path,
    carried: &Carried,
    now: Timestamp,
    steps: &[upgrade::Step],
) -> Result<(), StorageError> {
    let mut conn = connection::open(file, Role::Writer)?;
    upgrade_and_carry(&mut conn, carried, now, steps).map_err(|error| {
        // SQLite also calls the disk full when no batch identifier is left to give.
        if error.is_disk_full() && last_batch(&conn).is_ok_and(|last| last == i64::MAX) {
            no_batch_left()
        } else {
            error
        }
    })
}

fn no_batch_left() -> StorageError {
    StorageError::Internal("the restored copy has no batch identifier left".into())
}

/// The writes of [`prepare`] to the restored copy on `conn`.
fn upgrade_and_carry(
    conn: &mut Connection,
    carried: &Carried,
    now: Timestamp,
    steps: &[upgrade::Step],
) -> Result<(), StorageError> {
    // A batch identifier is never given twice (ADR-0003 decision 4, readiness finding S3), so this comes before the upgrade, a step of which can write a batch.
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute(
        "UPDATE sqlite_sequence SET seq = ?1 WHERE name = 'batches' AND coalesce(CAST(seq AS INTEGER), 0) < ?1",
        params![carried.last_batch],
    )?;
    tx.execute(
        "INSERT INTO sqlite_sequence (name, seq) SELECT 'batches', ?1
         WHERE NOT EXISTS (SELECT 1 FROM sqlite_sequence WHERE name = 'batches')",
        params![carried.last_batch],
    )?;
    tx.commit()?;
    if let upgrade::Outcome::Newer(newer) = upgrade::run(conn, steps)? {
        return Err(StorageError::Internal(
            format!("the backup is newer: {newer}").into(),
        ));
    }
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if holds_table(&tx, "sign_in_sessions")? {
        tx.execute(
            "UPDATE sign_in_sessions SET state = 'cancelled', settled = 2, ended_at = ?1, access_token = NULL, provider_item = NULL
             WHERE state IN ('waiting', 'answering')",
            params![now.as_millisecond()],
        )?;
    }
    // The lists that came after the backup are lost, and one of them can have named the account, so one new answer must not count beside an old one (ADR-0013 decision 8).
    if holds_column(&tx, "accounts", "unlisted_since")? {
        tx.execute("UPDATE accounts SET unlisted_since = NULL", [])?;
    }
    for connect in &carried.cancelled {
        let held = tx.execute(
            "UPDATE sign_in_sessions SET settled = ?2 WHERE link_token = ?1 AND state = 'cancelled'",
            params![connect.link_token.expose(), connect.settled],
        )?;
        if held == 0 && !connect.settled {
            tx.execute(
                "INSERT INTO sign_in_sessions (kind, link_token, url, created_at, expires_at, state, ended_at)
                 VALUES ('connect', ?1, ?2, ?3, ?4, 'cancelled', ?5)",
                params![
                    connect.link_token.expose(),
                    connect.url.expose(),
                    connect.created_at,
                    connect.expires_at,
                    connect.ended_at
                ],
            )?;
        }
    }
    for dropped in &carried.to_remove {
        tx.execute(
            KEEP_DROPPED,
            params![dropped.access_token.expose(), dropped.environment.as_str()],
        )?;
    }
    tx.commit()?;
    let batch = NewBatch {
        actor: Actor::Engine,
        operation: Operation::Restore,
        now,
    };
    journal::write_batch(conn, &batch, Mode::Save, |journal| {
        carried
            .keys
            .iter()
            .try_for_each(|key| journal.carry_key(key))
    })?;
    // When that batch took the last identifier, the restored database could save no change.
    if last_batch(conn)? == i64::MAX {
        return Err(no_batch_left());
    }
    conn.pragma_update(None, "journal_mode", "DELETE")?;
    Ok(())
}

/// Moves every change still in the write-ahead file of the database at `database` into the database file. The last connection to close does so too, but goes on without it when the disk is full or another program is using the database.
fn fold(database: &Path) -> Result<(), StorageError> {
    let conn = connection::open(database, Role::Writer)?;
    let (busy, written, moved): (i64, i64, i64) =
        conn.query_row("PRAGMA wal_checkpoint(FULL)", [], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })?;
    if busy != 0 || written != moved {
        return Err(StorageError::Internal(
            "another program is using the database, so the changes in its write-ahead file cannot be moved into it".into(),
        ));
    }
    Ok(())
}

/// The device and the number of the file at `path`, which tell it from any other file put in its place.
fn identity(path: &Path) -> std::io::Result<(u64, u64)> {
    fs::metadata(path).map(|file| (file.dev(), file.ino()))
}

/// Why [`replace`] did not put the prepared file in place.
#[derive(Debug)]
pub(super) enum NotReplaced {
    /// A step before the rename failed, so the rename was not tried.
    BeforeRename(StorageError),
    /// The rename failed.
    AtRename(StorageError),
}

/// Puts the prepared file `prepared` in place of the database at `database`: moves the changes of the write-ahead file into the database, as another program may have saved some since the restore began and the rename may fail; removes the write-ahead files, so the new file is never paired with them; and renames.
pub(super) fn replace(database: &Path, prepared: &Path) -> Result<(), NotReplaced> {
    fold(database).map_err(NotReplaced::BeforeRename)?;
    for suffix in ["-wal", "-shm"] {
        let mut name = database.as_os_str().to_owned();
        name.push(suffix);
        match fs::remove_file(PathBuf::from(name)) {
            Ok(()) => {}
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => {
                let error = StorageError::Internal(Box::new(error));
                return Err(NotReplaced::BeforeRename(error));
            }
        }
    }
    fs::rename(prepared, database)
        .map_err(|error| NotReplaced::AtRename(StorageError::Internal(Box::new(error))))
}

fn internal(error: std::io::Error) -> RestoreError {
    RestoreError::Storage(StorageError::Internal(Box::new(error)))
}

#[cfg(test)]
mod tests;
