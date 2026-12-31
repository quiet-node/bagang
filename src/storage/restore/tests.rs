use super::{LostConnection, NotReplaced, RestoreError, fold, identity, replace};
use crate::plaid::Environment;
use crate::storage::backup::{Kind, back_up, before_upgrade};
use crate::storage::keys::Key;
use crate::storage::testing;
use crate::storage::{
    Account, AccountId, Actor, ConnectionId, DATABASE_FILE, Database, HistoryFilter, KeyId,
    KeyKind, Mode, NewBatch, NewerDatabase, Opened, Operation, SCHEMA_VERSION, StorageError, open,
    open_with, upgrade,
};
use jiff::{SignedDuration, Timestamp};
use rusqlite::Connection;
use rusqlite::types::Value;
use rustix::fs::{CWD, RenameFlags, renameat_with};
#[cfg(target_os = "linux")]
use std::collections::BTreeSet;
use std::fs;
#[cfg(target_os = "linux")]
use std::os::unix::fs::MetadataExt;
use std::os::unix::fs::{FileExt, PermissionsExt, symlink};
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::mpsc::{self, TryRecvError};
use std::time::{Duration, Instant};

fn at(minutes: i64) -> Timestamp {
    Timestamp::from_millisecond(1_765_000_000_000).unwrap() + SignedDuration::from_mins(minutes)
}

fn batch(operation: Operation, minute: i64) -> NewBatch {
    NewBatch {
        actor: Actor::Owner,
        operation,
        now: at(minute),
    }
}

async fn create_key(
    database: &Database,
    name: &'static str,
    byte: u8,
) -> Result<KeyId, StorageError> {
    database
        .write(batch(Operation::CreateKey, 0), Mode::Save, move |journal| {
            journal.create_key(name, KeyKind::Full, &[byte; 32])
        })
        .await
        .unwrap()
        .map(|(_, id)| id)
}

async fn remove_key(database: &Database, key: KeyId, minute: i64) {
    database
        .write(
            batch(Operation::RemoveKey, minute),
            Mode::Save,
            move |journal| journal.remove_key(key),
        )
        .await
        .unwrap()
        .unwrap();
}

async fn keys(database: &Database) -> Vec<Key> {
    database
        .read(|reader| reader.keys(None, 100))
        .await
        .unwrap()
        .unwrap()
}

/// A data folder with a database that holds the key `first`, and a checked backup of it made at minute 0 in a folder of its own.
struct Setup {
    dir: tempfile::TempDir,
    database: Arc<Database>,
    first: KeyId,
    backup: PathBuf,
}

impl Setup {
    async fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let Opened::Ready(database) = open(&dir.path().join(DATABASE_FILE)).unwrap() else {
            panic!("a new database is never newer");
        };
        let first = create_key(&database, "first", 1).await.unwrap();
        let backup = back_up(
            &dir.path().join(DATABASE_FILE),
            &dir.path().join("saved"),
            Kind::Daily,
            at(0),
        )
        .unwrap();
        Self {
            dir,
            database: Arc::new(database),
            first,
            backup,
        }
    }

    fn file(&self) -> PathBuf {
        self.dir.path().join(DATABASE_FILE)
    }

    fn backups(&self) -> PathBuf {
        self.dir.path().join("backups")
    }

    async fn restore(&self, backup: &Path) -> Result<super::Restored, RestoreError> {
        self.restore_accepting(backup, &[]).await
    }

    /// Restores `backup`, accepting the loss of the provider connections `accepted`.
    async fn restore_accepting(
        &self,
        backup: &Path,
        accepted: &[ConnectionId],
    ) -> Result<super::Restored, RestoreError> {
        self.database
            .restore(backup, &self.backups(), None, accepted, at(60))
            .await
    }
}

fn mode(path: &Path) -> u32 {
    fs::metadata(path).unwrap().permissions().mode() & 0o777
}

fn names(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

#[tokio::test]
async fn a_round_trip_finds_the_data_as_it_was_at_the_backup() {
    let setup = Setup::new().await;
    let second = create_key(&setup.database, "second", 2).await.unwrap();
    let restored = setup.restore(&setup.backup).await.unwrap();
    assert!(!restored.before_restore.in_data_folder);
    let keys = keys(&setup.database).await;
    assert_eq!(keys.len(), 2);
    assert_eq!((keys[0].id, keys[0].name.as_str()), (setup.first, "first"));
    assert_eq!(keys[0].removed_at, None, "a key of the backup stays active");
    assert_eq!((keys[1].id, keys[1].name.as_str()), (second, "second"));
    assert_eq!(
        keys[1].removed_at,
        Some(at(60)),
        "a key made after the backup is carried in as removed"
    );
    let operations: Vec<(String, String)> = testing::batches(&setup.file())
        .into_iter()
        .map(|batch| (batch.actor, batch.operation))
        .collect();
    assert_eq!(
        operations,
        [
            ("owner".to_owned(), "create_key".to_owned()),
            ("engine".to_owned(), "restore".to_owned()),
        ]
    );
}

#[tokio::test]
async fn a_restore_over_a_write_ahead_file_with_changes_not_yet_checkpointed_finds_exactly_the_backup()
 {
    let setup = Setup::new().await;
    for (name, byte) in [("second", 2), ("third", 3)] {
        create_key(&setup.database, name, byte).await.unwrap();
    }
    assert!(
        fs::metadata(setup.dir.path().join("bagang.db-wal"))
            .unwrap()
            .len()
            > 0
    );
    setup.restore(&setup.backup).await.unwrap();
    let active: Vec<String> = keys(&setup.database)
        .await
        .into_iter()
        .filter(|key| key.removed_at.is_none())
        .map(|key| key.name)
        .collect();
    assert_eq!(active, ["first"]);
    assert_eq!(testing::batch_ids(&setup.file()).len(), 2);
}

#[test]
fn the_new_file_is_never_paired_with_the_old_write_ahead_files() {
    let dir = tempfile::tempdir().unwrap();
    // A database whose last changes are only in its write-ahead file, as a crash leaves it.
    let live = dir.path().join("live");
    fs::create_dir(&live).unwrap();
    let conn = Connection::open(live.join(DATABASE_FILE)).unwrap();
    conn.execute_batch(
        "PRAGMA journal_mode = WAL; PRAGMA wal_autocheckpoint = 0;
         CREATE TABLE t (x INTEGER); INSERT INTO t VALUES (1), (2), (3);",
    )
    .unwrap();
    let folder = dir.path().join("data");
    fs::create_dir(&folder).unwrap();
    for name in ["bagang.db", "bagang.db-wal", "bagang.db-shm"] {
        fs::copy(live.join(name), folder.join(name)).unwrap();
    }
    drop(conn);
    assert!(fs::metadata(folder.join("bagang.db-wal")).unwrap().len() > 0);
    // The backup: the same table holding one other value.
    let saved = dir.path().join("saved.db");
    Connection::open(&saved)
        .unwrap()
        .execute_batch("CREATE TABLE t (x INTEGER); INSERT INTO t VALUES (42);")
        .unwrap();
    let prepared = folder.join("bagang.db.tmp-0123456789abcdef");
    fs::copy(&saved, &prepared).unwrap();

    replace(&folder.join(DATABASE_FILE), &prepared).unwrap();

    assert_eq!(names(&folder), ["bagang.db"]);
    let conn = Connection::open(folder.join(DATABASE_FILE)).unwrap();
    let values: Vec<i64> = conn
        .prepare("SELECT x FROM t ORDER BY x")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(values, [42]);
}

/// The numbers in the table `t` of the database at `file`.
fn numbers(file: &Path) -> Vec<i64> {
    Connection::open(file)
        .unwrap()
        .prepare("SELECT x FROM t ORDER BY x")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

/// A database at `file` that another program has open, with its changes only in the write-ahead file.
fn open_elsewhere(file: &Path) -> Connection {
    let other = Connection::open(file).unwrap();
    other
        .execute_batch(
            "PRAGMA journal_mode = WAL; PRAGMA wal_autocheckpoint = 0;
             CREATE TABLE t (x INTEGER); INSERT INTO t VALUES (1), (2);",
        )
        .unwrap();
    other
}

#[test]
fn a_change_another_program_saves_just_before_a_replacement_that_fails_is_kept() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join(DATABASE_FILE);
    let other = open_elsewhere(&file);
    fold(&file).unwrap();
    other.execute("INSERT INTO t VALUES (3)", []).unwrap();

    replace(&file, &dir.path().join("missing")).unwrap_err();

    assert_eq!(numbers(&file), [1, 2, 3]);
}

#[test]
fn the_new_file_is_never_paired_with_write_ahead_files_another_program_has_open() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join(DATABASE_FILE);
    let _other = open_elsewhere(&file);
    let prepared = dir.path().join("prepared");
    Connection::open(&prepared)
        .unwrap()
        .execute_batch("CREATE TABLE t (x INTEGER); INSERT INTO t VALUES (42);")
        .unwrap();

    replace(&file, &prepared).unwrap();

    assert_eq!(names(dir.path()), [DATABASE_FILE]);
    assert_eq!(numbers(&file), [42]);
}

/// A failed write of the kind `kind`.
fn failed(kind: std::io::ErrorKind) -> StorageError {
    StorageError::Internal(Box::new(std::io::Error::from(kind)))
}

#[tokio::test]
async fn only_a_full_disk_at_the_rename_removes_the_backup_the_restore_made() {
    use std::io::ErrorKind::{PermissionDenied, StorageFull};
    let setup = Setup::new().await;
    let database = setup.file();
    let current = identity(&database).unwrap();
    let other = identity(&setup.backup).unwrap();
    let folder = setup.dir.path().join("made");
    fs::create_dir(&folder).unwrap();
    let (made, earlier) = (folder.join("new.db"), folder.join("earlier.db"));
    fs::write(&earlier, "earlier").unwrap();
    let after = |error: NotReplaced, current| {
        fs::write(&made, "new").unwrap();
        let error = setup.database.not_replaced(error, current, &made);
        assert_eq!(fs::read(&earlier).unwrap(), b"earlier");
        (error, made.exists())
    };

    let (error, stays) = after(NotReplaced::AtRename(failed(StorageFull)), current);
    assert!(
        matches!(&error, RestoreError::DiskFull { left: None, .. }),
        "{error:?}"
    );
    assert!(!stays, "nothing was changed, so no new backup stays");

    for (error, current) in [
        (NotReplaced::BeforeRename(failed(StorageFull)), current),
        // Another file is in the place of the database.
        (NotReplaced::AtRename(failed(StorageFull)), other),
    ] {
        let (error, stays) = after(error, current);
        assert!(
            matches!(&error, RestoreError::DiskFull { left: Some(left), .. } if *left == made),
            "{error:?}"
        );
        assert!(stays, "in doubt the new backup stays");
    }

    for error in [
        NotReplaced::BeforeRename(failed(PermissionDenied)),
        NotReplaced::AtRename(failed(PermissionDenied)),
    ] {
        let (error, stays) = after(error, current);
        assert!(matches!(&error, RestoreError::Storage(_)), "{error:?}");
        assert!(stays, "any other failure leaves the new backup");
    }
}

#[tokio::test]
async fn a_new_backup_that_cannot_be_removed_after_a_full_disk_is_named() {
    let setup = Setup::new().await;
    let current = identity(&setup.file()).unwrap();
    // A folder in the place of the file: removing the file fails.
    let made = setup.dir.path().join("made");
    fs::create_dir(&made).unwrap();
    let full = NotReplaced::AtRename(failed(std::io::ErrorKind::StorageFull));
    let error = setup.database.not_replaced(full, current, &made);
    assert!(
        matches!(&error, RestoreError::DiskFull { left: Some(left), .. } if *left == made),
        "{error:?}"
    );
}

#[tokio::test]
async fn the_backup_made_by_the_restore_holds_a_change_saved_just_before_it() {
    let setup = Setup::new().await;
    create_key(&setup.database, "second", 2).await.unwrap();
    let restored = setup.restore(&setup.backup).await.unwrap();
    let file = restored.before_restore.file;
    assert_eq!(file.parent().unwrap(), setup.backups());
    let name = file.file_name().unwrap().to_str().unwrap();
    assert!(name.starts_with("bagang-before-restore-"), "{name}");
    assert_eq!(mode(&file), 0o600);
    assert_eq!(testing::key_hashes(&file), [vec![1; 32], vec![2; 32]]);
}

#[tokio::test]
async fn the_backup_made_by_the_restore_goes_to_the_data_folder_when_the_backups_folder_cannot_be_reached()
 {
    let setup = Setup::new().await;
    let unreachable = setup.dir.path().join("Volumes/backup-disk/bagang");
    let restored = setup
        .database
        .restore(&setup.backup, &unreachable, None, &[], at(60))
        .await
        .unwrap();
    assert!(restored.before_restore.in_data_folder);
    assert_eq!(
        restored.before_restore.file.parent().unwrap(),
        setup.dir.path()
    );
}

#[tokio::test]
async fn a_restore_that_cannot_remove_the_oldest_backup_made_by_a_restore_succeeds() {
    let setup = Setup::new().await;
    // A folder of that name, which is not removed as a file is.
    let oldest = setup
        .backups()
        .join("bagang-before-restore-20240101T000000.000Z.db");
    fs::create_dir_all(&oldest).unwrap();
    for day in [2, 3] {
        let name = format!("bagang-before-restore-2024010{day}T000000.000Z.db");
        fs::write(setup.backups().join(name), "").unwrap();
    }
    let restored = setup.restore(&setup.backup).await.unwrap();
    assert!(restored.before_restore.file.is_file());
    assert_eq!(names(&setup.backups()).len(), 4);
    assert!(oldest.is_dir());
}

#[tokio::test]
async fn a_key_removed_after_the_backup_stays_removed() {
    let setup = Setup::new().await;
    remove_key(&setup.database, setup.first, 30).await;
    setup.restore(&setup.backup).await.unwrap();
    let keys = keys(&setup.database).await;
    assert_eq!(keys.len(), 1);
    assert_eq!(keys[0].removed_at, Some(at(30)));
    let found = setup
        .database
        .read(|reader| reader.key_by_hash(&[1; 32]))
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(found.removed_at.is_some());
}

#[tokio::test]
async fn a_key_name_used_before_the_restore_is_never_given_again() {
    let setup = Setup::new().await;
    create_key(&setup.database, "second", 2).await.unwrap();
    setup.restore(&setup.backup).await.unwrap();
    let again = create_key(&setup.database, "second", 9).await;
    assert!(
        matches!(again, Err(StorageError::KeyNameTaken)),
        "{again:?}"
    );
    let carried = setup
        .database
        .read(|reader| reader.key_by_hash(&[2; 32]))
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(
        carried.removed_at.is_some(),
        "the carried key is refused as removed"
    );
}

#[tokio::test]
async fn a_batch_identifier_is_never_given_twice_after_a_restore() {
    let setup = Setup::new().await;
    for (name, byte) in [("second", 2), ("third", 3)] {
        create_key(&setup.database, name, byte).await.unwrap();
    }
    let before = *testing::batch_ids(&setup.file()).last().unwrap();
    setup.restore(&setup.backup).await.unwrap();
    create_key(&setup.database, "fourth", 4).await.unwrap();
    let ids = testing::batch_ids(&setup.file());
    assert_eq!(ids[0], 1);
    assert!(
        ids[1..].iter().all(|id| *id > before),
        "{ids:?} after {before}"
    );
}

#[tokio::test]
async fn the_restored_database_is_for_the_owner_only_and_serves_reads_and_writes() {
    let setup = Setup::new().await;
    setup.restore(&setup.backup).await.unwrap();
    assert_eq!(mode(&setup.file()), 0o600);
    assert!(
        names(setup.dir.path())
            .iter()
            .all(|name| !name.contains(".tmp-")),
        "{:?}",
        names(setup.dir.path())
    );
    create_key(&setup.database, "after", 7).await.unwrap();
    let names: Vec<String> = keys(&setup.database)
        .await
        .into_iter()
        .map(|key| key.name)
        .collect();
    assert_eq!(names, ["first", "after"]);
    assert_eq!(testing::user_version(&setup.file()), SCHEMA_VERSION);
}

#[tokio::test]
async fn a_backup_made_by_a_newer_engine_is_refused_and_nothing_changes() {
    let setup = Setup::new().await;
    create_key(&setup.database, "second", 2).await.unwrap();
    testing::set_user_version(&setup.backup, SCHEMA_VERSION + 1);
    let error = setup.restore(&setup.backup).await.unwrap_err();
    assert!(
        matches!(error, RestoreError::Newer { found, known } if found == SCHEMA_VERSION + 1 && known == SCHEMA_VERSION),
        "{error}"
    );
    assert_eq!(keys(&setup.database).await.len(), 2);
    assert!(
        !setup.backups().exists(),
        "no backup is made before a refusal"
    );
}

#[tokio::test]
async fn a_file_that_is_not_a_backup_made_by_the_engine_is_refused() {
    let setup = Setup::new().await;
    let text = setup.dir.path().join("notes.txt");
    fs::write(&text, "not a database").unwrap();
    let empty = setup.dir.path().join("empty.db");
    Connection::open(&empty)
        .unwrap()
        .execute_batch("CREATE TABLE t (x INTEGER);")
        .unwrap();
    let live_copy = setup.dir.path().join("copy.db");
    fs::copy(setup.file(), &live_copy).unwrap();
    for file in [
        setup.dir.path().join("missing.db"),
        text,
        empty,
        live_copy,
        PathBuf::from("saved/relative.db"),
    ] {
        let error = setup.restore(&file).await.unwrap_err();
        assert!(
            matches!(&error, RestoreError::NotABackup { file: named, .. } if *named == file),
            "{file:?}: {error}"
        );
    }
    assert_eq!(keys(&setup.database).await.len(), 1);
}

/// Makes a named pipe at `path` that no program opens for writing.
fn make_pipe(path: &Path) {
    let made = Command::new("mkfifo").arg(path).status().unwrap();
    assert!(made.success());
}

/// How long an operation on a named pipe may run before it counts as waiting for a writer.
const WRITER_LIMIT: Duration = Duration::from_secs(10);

/// How long a test may go on with a path that is swapped all the time.
const SWAPS_LIMIT: Duration = Duration::from_secs(60);

/// The answer of `work`, which is given `path`. When `work` still waits for a writer of the named pipe there after `WRITER_LIMIT`, the pipe gets one, so the waiting thread ends, and the test fails.
async fn without_a_writer<T>(path: &Path, work: impl Future<Output = T>) -> T {
    match tokio::time::timeout(WRITER_LIMIT, work).await {
        Ok(answer) => answer,
        Err(_) => {
            // Open for both, which never waits for another program.
            let pipe = fs::OpenOptions::new().read(true).write(true).open(path);
            panic!("{path:?} was opened and waited for a writer: {pipe:?}");
        }
    }
}

/// Asserts that the check before a restore of `file`, and the restore itself, are refused because it is not a regular file, without waiting for a writer and with nothing left beside the database.
async fn assert_refused_as_not_a_regular_file(setup: &Setup, file: &Path) {
    let refused = |error: &RestoreError| matches!(error, RestoreError::NotABackup { file: named, reason } if named == file && *reason == "it is not a regular file");
    let before = names(setup.dir.path());
    let error = without_a_writer(file, setup.lost_connections(file, None))
        .await
        .unwrap_err();
    assert!(refused(&error), "the check of {file:?}: {error}");
    let error = without_a_writer(file, setup.restore(file))
        .await
        .unwrap_err();
    assert!(refused(&error), "the restore of {file:?}: {error}");
    assert_eq!(names(setup.dir.path()), before, "{file:?}");
}

/// The header of a SQLite database of `pages` pages of 4096 bytes, whose byte 19, the read version, is `read_version`: 2 in write-ahead mode, else 1.
fn header(pages: u32, read_version: u8) -> [u8; 100] {
    let mut header = [0; 100];
    header[..16].copy_from_slice(b"SQLite format 3\0");
    header[16..18].copy_from_slice(&4096_u16.to_be_bytes());
    header[18..20].fill(read_version);
    // SQLite reads no database without these three values.
    header[21..24].copy_from_slice(&[64, 32, 32]);
    header[28..32].copy_from_slice(&pages.to_be_bytes());
    header
}

/// A database of one empty page that states its true length, so it is copied and then refused, as it holds no schema of the engine.
fn empty_page(read_version: u8) -> Vec<u8> {
    let mut page = header(1, read_version).to_vec();
    page.resize(4096, 0);
    page
}

/// Work that a thread of its own repeats until this is stopped or dropped, or until the work answers false.
struct Repeated {
    running: Option<mpsc::Sender<()>>,
    thread: Option<std::thread::JoinHandle<bool>>,
}

impl Repeated {
    fn start(mut work: impl FnMut() -> bool + Send + 'static) -> Self {
        let (running, ended) = mpsc::channel::<()>();
        let thread = std::thread::spawn(move || {
            while ended.try_recv() == Err(TryRecvError::Empty) {
                if !work() {
                    return false;
                }
            }
            true
        });
        Self {
            running: Some(running),
            thread: Some(thread),
        }
    }

    /// Ends the thread and asserts that the work never failed.
    fn stop(mut self) {
        drop(self.running.take());
        let thread = self.thread.take().unwrap();
        assert!(thread.join().unwrap(), "the repeated work failed");
    }
}

/// Swaps the files at `one` and `other` over and over.
fn keep_swapping(one: &Path, other: &Path) -> Repeated {
    let (one, other) = (one.to_path_buf(), other.to_path_buf());
    Repeated::start(move || renameat_with(CWD, &one, CWD, &other, RenameFlags::EXCHANGE).is_ok())
}

#[tokio::test]
async fn a_pipe_a_folder_a_device_or_a_socket_is_refused_and_a_backup_and_a_restore_still_work() {
    let setup = Setup::new().await;
    create_key(&setup.database, "second", 2).await.unwrap();
    let kept = fs::read(&setup.backup).unwrap();
    let pipe = setup.dir.path().join("pipe");
    make_pipe(&pipe);
    let socket = setup.dir.path().join("socket");
    let _listener = UnixListener::bind(&socket).unwrap();
    for file in [
        pipe,
        setup.dir.path().join("saved"),
        PathBuf::from("/dev/null"),
        socket,
    ] {
        assert_refused_as_not_a_regular_file(&setup, &file).await;
    }
    let held = keys(&setup.database).await;
    assert_eq!(held.len(), 2);
    assert_eq!(
        held[1].removed_at, None,
        "a key made after the backup stays active, as nothing was restored"
    );
    assert_eq!(fs::read(&setup.backup).unwrap(), kept);
    assert!(
        !setup.backups().exists(),
        "no backup is made before a refusal"
    );

    let made = setup
        .database
        .backup(&setup.backups(), at(30))
        .await
        .unwrap();
    assert!(made.exists());
    setup.restore(&setup.backup).await.unwrap();
    assert!(keys(&setup.database).await[1].removed_at.is_some());
}

#[tokio::test]
async fn a_path_swapped_during_the_check_is_judged_by_the_file_that_was_opened() {
    let setup = Setup::new().await;
    let elsewhere = tempfile::tempdir().unwrap();
    let (path, other, pipe) = (
        elsewhere.path().join("backup"),
        elsewhere.path().join("other"),
        elsewhere.path().join("pipe"),
    );
    make_pipe(&pipe);
    // Each file has a refusal of its own, which shows that this file was read and not the pipe. The first is refused by its header, and the second only once it is copied.
    for (content, expected, times) in [
        (empty_page(2), "it is a live database, not a backup", 5000),
        (empty_page(1), "it holds no schema of this engine", 500),
    ] {
        fs::write(&path, content).unwrap();
        // A second name of the pipe, so `pipe` still names it while the swaps go on.
        fs::hard_link(&pipe, &other).unwrap();
        let started = Instant::now();
        let swaps = keep_swapping(&path, &other);
        let (mut read, mut refused) = (0, 0);
        // A type read from the path and not from the open file is wrong only when a swap falls between the two, about once in a thousand checks.
        while read < times || refused < times {
            assert!(started.elapsed() < SWAPS_LIMIT, "the checks took too long");
            let error = without_a_writer(&pipe, setup.lost_connections(&path, None))
                .await
                .unwrap_err();
            match error {
                RestoreError::NotABackup { reason, .. } if reason == expected => read += 1,
                RestoreError::NotABackup {
                    reason: "it is not a regular file",
                    ..
                } => refused += 1,
                error => panic!("{error}"),
            }
        }
        swaps.stop();
        fs::remove_file(&path).unwrap();
        fs::remove_file(&other).unwrap();
    }
}

#[tokio::test]
async fn a_backup_changed_while_it_is_copied_is_judged_by_the_copy() {
    let setup = Setup::new().await;
    let elsewhere = tempfile::tempdir().unwrap();
    let path = elsewhere.path().join("backup");
    fs::write(&path, empty_page(1)).unwrap();
    let file = fs::OpenOptions::new().write(true).open(&path).unwrap();
    let changes = Repeated::start(move || {
        [1, 2].into_iter().all(|version| {
            // Without the pause this thread would hold the file most of the time.
            std::thread::sleep(Duration::from_micros(50));
            file.write_all_at(&[version; 2], 18).is_ok()
        })
    });
    let before = (names(setup.dir.path()), names(elsewhere.path()));
    let started = Instant::now();
    let (mut live, mut copied) = (0, 0);
    while live < 300 || copied < 300 {
        assert!(started.elapsed() < SWAPS_LIMIT, "the checks took too long");
        match setup.lost_connections(&path, None).await.unwrap_err() {
            RestoreError::NotABackup {
                reason: "it is a live database, not a backup",
                ..
            } => live += 1,
            RestoreError::NotABackup {
                reason: "it holds no schema of this engine",
                ..
            } => copied += 1,
            error => panic!("{error}"),
        }
        // SQLite leaves two more files beside a copy in write-ahead mode.
        let after = (names(setup.dir.path()), names(elsewhere.path()));
        assert_eq!(after, before);
    }
    changes.stop();
}

#[tokio::test]
async fn the_check_before_a_restore_reads_its_own_copy_and_never_a_file_beside_the_backup() {
    let setup = Setup::new().await;
    let mut beside = setup.backup.clone().into_os_string();
    beside.push("-journal");
    let beside = PathBuf::from(beside);
    // SQLite opens the file of this name when it reads the backup where it is.
    make_pipe(&beside);
    let before = names(setup.dir.path());
    let lost = without_a_writer(&beside, setup.lost_connections(&setup.backup, None))
        .await
        .unwrap();
    assert_eq!(lost, []);
    assert_eq!(names(setup.dir.path()), before, "the copy is removed");
    without_a_writer(&beside, setup.restore(&setup.backup))
        .await
        .unwrap();
}

#[tokio::test]
async fn a_refused_file_leaves_nothing_beside_the_database() {
    let setup = Setup::new().await;
    let elsewhere = tempfile::tempdir().unwrap();
    let text = elsewhere.path().join("notes.txt");
    // Longer than the header of a database.
    fs::write(&text, "not a database".repeat(10)).unwrap();
    // SQLite makes two more files beside a database in write-ahead mode when it reads it.
    let live = elsewhere.path().join("live.db");
    let conn = Connection::open(&live).unwrap();
    conn.execute_batch("PRAGMA journal_mode = WAL; CREATE TABLE t (x INTEGER);")
        .unwrap();
    let before = names(setup.dir.path());
    for (file, expected) in [
        (&text, "it is not a database"),
        (&live, "it is a live database, not a backup"),
    ] {
        for refused in [
            setup.lost_connections(file, None).await.map(|_| ()),
            setup.restore(file).await.map(|_| ()),
        ] {
            assert!(
                matches!(refused, Err(RestoreError::NotABackup { reason, .. }) if reason == expected),
                "{file:?}"
            );
            assert_eq!(names(setup.dir.path()), before, "{file:?}");
        }
    }
}

/// Names the folder of the files that `a_copy_that_does_not_fit_is_a_failure_that_changes_nothing` makes, in the process it starts.
const LARGE_FILES: &str = "BAGANG_TEST_LARGE_FILES";

#[tokio::test]
async fn a_copy_that_does_not_fit_is_a_failure_that_changes_nothing() {
    // Both are sparse, so they take no room themselves.
    let files = [
        // 8 TiB, more than the disk has free.
        ("larger-than-the-disk", 1 << 31, "disk_full", "no room"),
        // 256 MiB, more than the process started below may write to one file. That limit stops the copy partway, and is not a full disk.
        (
            "larger-than-the-limit",
            1 << 16,
            "internal",
            "File too large",
        ),
    ];
    let Some(folder) = std::env::var_os(LARGE_FILES) else {
        let folder = tempfile::tempdir().unwrap();
        for (name, pages, ..) in files {
            let path = folder.path().join(name);
            fs::write(&path, header(pages, 1)).unwrap();
            let file = fs::OpenOptions::new().write(true).open(&path).unwrap();
            file.set_len(u64::from(pages) * 4096).unwrap();
        }
        // The limit counts blocks of 512 bytes, or of 1024 in some shells. With its signal ignored, a write over it fails and does not end the process.
        let run = Command::new("sh")
            .args(["-c", r#"trap '' XFSZ; ulimit -f 131072; exec "$0" "$@""#])
            .arg(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "storage::restore::tests::a_copy_that_does_not_fit_is_a_failure_that_changes_nothing",
            ])
            .env(LARGE_FILES, folder.path())
            .output()
            .unwrap();
        let printed = String::from_utf8_lossy(&run.stdout);
        assert!(
            run.status.success() && printed.contains("1 passed"),
            "{printed}"
        );
        return;
    };
    let setup = Setup::new().await;
    let (file, stored) = (setup.file(), keys(&setup.database).await);
    let (before, content) = (names(setup.dir.path()), fs::read(&file).unwrap());
    for (name, _, code, expected) in files {
        let large = Path::new(&folder).join(name);
        for failed in [
            setup.lost_connections(&large, None).await.map(|_| ()),
            setup.restore(&large).await.map(|_| ()),
        ] {
            let shown = format!("{failed:?}");
            assert!(shown.contains(expected), "{name}: {shown}");
            let answer = crate::ops::OpError::from(failed.unwrap_err());
            assert_eq!(answer.code(), code, "{name}: {shown}");
            assert_eq!(
                answer
                    .to_string()
                    .contains(&*setup.dir.path().to_string_lossy()),
                code == "disk_full",
                "a full disk is named by its folder: {answer}"
            );
            assert_eq!(names(setup.dir.path()), before, "{name}");
        }
    }
    assert_eq!(fs::read(&file).unwrap(), content);
    assert_eq!(keys(&setup.database).await, stored);
}

#[tokio::test]
async fn a_file_that_is_not_as_long_as_its_header_states_is_refused() {
    let setup = Setup::new().await;
    let content = fs::read(&setup.backup).unwrap();
    let longer = setup.dir.path().join("longer.db");
    fs::write(&longer, [&content[..], &[0; 4096]].concat()).unwrap();
    let shorter = setup.dir.path().join("shorter.db");
    fs::write(&shorter, &content[..content.len() - 4096]).unwrap();
    let before = names(setup.dir.path());
    for file in [&longer, &shorter] {
        for refused in [
            setup.lost_connections(file, None).await.map(|_| ()),
            setup.restore(file).await.map(|_| ()),
        ] {
            assert!(
                matches!(refused, Err(RestoreError::NotABackup { reason, .. }) if reason == "its size is not the size it states"),
                "{file:?}: {refused:?}"
            );
            assert_eq!(names(setup.dir.path()), before, "{file:?}");
        }
    }
}

#[tokio::test]
async fn a_page_size_of_65536_is_read_from_the_header() {
    let setup = Setup::new().await;
    let path = setup.dir.path().join("large-pages.db");
    let mut page = empty_page(1);
    page[16..18].copy_from_slice(&[0, 1]);
    page.resize(65536, 0);
    fs::write(&path, page).unwrap();
    let error = setup.lost_connections(&path, None).await.unwrap_err();
    assert!(
        matches!(&error, RestoreError::NotABackup { reason, .. } if *reason == "it holds no schema of this engine"),
        "{error}"
    );
}

#[test]
fn a_check_waits_its_turn_without_a_thread_and_keeps_it_as_a_backup_does() {
    // One thread for work that blocks, so a check that held it while it waits would stop everything.
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .max_blocking_threads(1)
        .build()
        .unwrap();
    runtime.block_on(async {
        let setup = Setup::new().await;
        let maintenance = &setup.database.maintenance;
        let running = maintenance.lock().await;
        let mut check = Box::pin(setup.lost_connections(&setup.backup, None));
        let early = tokio::time::timeout(Duration::from_millis(500), &mut check).await;
        assert!(early.is_err(), "two copies at once: {early:?}");
        let other = tokio::task::spawn_blocking(|| ());
        let ended = tokio::time::timeout(Duration::from_secs(10), other).await;
        assert!(ended.is_ok(), "the waiting check holds the thread");

        // With the thread busy, the check gets its turn and its work cannot start yet.
        let (busy, freed) = mpsc::channel::<()>();
        let blocked = tokio::task::spawn_blocking(move || freed.recv());
        drop(running);
        let early = tokio::time::timeout(Duration::from_millis(500), &mut check).await;
        assert!(early.is_err(), "{early:?}");
        drop(check);
        assert!(
            maintenance.try_lock().is_err(),
            "the work of a caller that went away still has its turn"
        );
        drop(busy);
        assert!(blocked.await.unwrap().is_err());
        drop(maintenance.lock().await);

        // A backup keeps its turn in the same way.
        let (busy, freed) = mpsc::channel::<()>();
        let blocked = tokio::task::spawn_blocking(move || freed.recv());
        let folder = setup.backups();
        let mut backup = Box::pin(setup.database.backup(&folder, at(1)));
        let early = tokio::time::timeout(Duration::from_millis(500), &mut backup).await;
        assert!(early.is_err(), "{early:?}");
        drop(backup);
        assert!(
            maintenance.try_lock().is_err(),
            "the backup of a caller that went away still has its turn"
        );
        drop(busy);
        assert!(blocked.await.unwrap().is_err());
        drop(maintenance.lock().await);
    });
}

/// The locks this process holds on the file at `path`. The kernel hands out its list in parts, and a lock is missing from one reading when another test releases locks between two parts, so many readings are put together. A lock that is lost is in none of them.
#[cfg(target_os = "linux")]
fn locks_on(path: &Path) -> BTreeSet<String> {
    let process = std::process::id().to_string();
    let inode = format!(":{}", fs::metadata(path).unwrap().ino());
    let readings: String = (0..50)
        .map(|_| fs::read_to_string("/proc/locks").unwrap())
        .collect();
    readings
        .lines()
        .filter(|line| {
            let fields: Vec<&str> = line.split_whitespace().collect();
            fields.contains(&process.as_str()) && fields.iter().any(|field| field.ends_with(&inode))
        })
        .map(|line| line.split_once(':').unwrap().1.to_owned())
        .collect()
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn the_live_database_is_refused_as_a_backup_and_keeps_its_locks() {
    let setup = Setup::new().await;
    let file = setup.file();
    let link = setup.dir.path().join("link");
    symlink(&file, &link).unwrap();
    let mut shared = file.clone().into_os_string();
    shared.push("-shm");
    let shared = PathBuf::from(shared);
    let held = || (locks_on(&file), locks_on(&shared));
    let before = held();
    assert!(!before.0.is_empty() && !before.1.is_empty(), "{before:?}");
    let refused = |error: &RestoreError| matches!(error, RestoreError::NotABackup { reason, .. } if *reason == "it is a live database, not a backup");
    for named in [&file, &link, &shared] {
        let error = setup.lost_connections(named, None).await.unwrap_err();
        assert!(refused(&error), "the check of {named:?}: {error}");
        assert_eq!(held(), before, "after the check of {named:?}");
        let error = setup.restore(named).await.unwrap_err();
        assert!(refused(&error), "the restore of {named:?}: {error}");
        assert_eq!(held(), before, "after the restore of {named:?}");
    }
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_path_swapped_for_the_live_database_leaves_its_locks() {
    let setup = Setup::new().await;
    let file = setup.file();
    let mut shared = file.clone().into_os_string();
    shared.push("-shm");
    let shared = PathBuf::from(shared);
    let held = || (locks_on(&file), locks_on(&shared));
    let before = held();
    let started = Instant::now();
    for live in [&file, &shared] {
        let elsewhere = tempfile::tempdir().unwrap();
        let (path, link) = (
            elsewhere.path().join("backup"),
            elsewhere.path().join("link"),
        );
        fs::write(&path, "not a database").unwrap();
        symlink(live, &link).unwrap();
        let swaps = keep_swapping(&path, &link);
        let (mut read, mut live_refused) = (0, 0);
        // A swap falls between the look at the path and the opening of the file about once in thirty calls.
        for _ in 0..500 {
            assert!(started.elapsed() < SWAPS_LIMIT, "the calls took too long");
            for refused in [
                setup.lost_connections(&path, None).await.map(|_| ()),
                setup.restore(&path).await.map(|_| ()),
            ] {
                match refused {
                    Err(RestoreError::NotABackup {
                        reason: "it is not a database",
                        ..
                    }) => read += 1,
                    Err(RestoreError::NotABackup {
                        reason: "it is a live database, not a backup",
                        ..
                    }) => live_refused += 1,
                    other => panic!("{other:?}"),
                }
            }
        }
        swaps.stop();
        assert!(read > 0 && live_refused > 0, "{read} and {live_refused}");
        assert_eq!(held(), before, "after the swaps with {live:?}");
    }
}

#[tokio::test]
async fn a_symbolic_link_is_judged_by_the_file_it_names() {
    let setup = Setup::new().await;
    create_key(&setup.database, "second", 2).await.unwrap();
    let pipe = setup.dir.path().join("pipe");
    make_pipe(&pipe);
    let to_pipe = setup.dir.path().join("to-pipe");
    symlink(&pipe, &to_pipe).unwrap();
    assert_refused_as_not_a_regular_file(&setup, &to_pipe).await;

    let to_backup = setup.dir.path().join("to-backup");
    symlink(&setup.backup, &to_backup).unwrap();
    assert_eq!(setup.lost_connections(&to_backup, None).await.unwrap(), []);
    setup.restore(&to_backup).await.unwrap();
    assert!(keys(&setup.database).await[1].removed_at.is_some());
}

/// Every object of the schema of the database on `conn`, as `sqlite_schema` records it: type, name, table, and SQL text.
fn schema_rows(conn: &Connection) -> Vec<(String, String, String, Option<String>)> {
    conn.prepare("SELECT type, name, tbl_name, sql FROM sqlite_schema ORDER BY type, name")
        .unwrap()
        .query_map([], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

/// A copy of the setup's backup, named `name`, whose schema `sql` changed, as anyone holding the file could change it with `sqlite3`.
fn tampered(setup: &Setup, name: &str, sql: &str) -> PathBuf {
    let file = setup.dir.path().join(name);
    fs::copy(&setup.backup, &file).unwrap();
    let conn = Connection::open(&file).unwrap();
    let before = schema_rows(&conn);
    conn.execute_batch(sql).unwrap();
    drop(conn);
    assert_ne!(
        schema_rows(&Connection::open(&file).unwrap()),
        before,
        "{sql} changed no schema"
    );
    file
}

/// Asserts that the restore of `file`, and its check, are refused because the file's schema is not the engine's, and that the database holds the keys `first` and `second` as it did and made no backup.
async fn assert_refused_as_not_the_engines_schema(setup: &Setup, file: &Path) {
    let refused = |error: &RestoreError| matches!(error, RestoreError::NotABackup { file: named, reason } if named == file && *reason == "its schema is not this engine's");
    let error = setup.restore(file).await.unwrap_err();
    assert!(refused(&error), "{file:?}: {error}");
    let error = setup.lost_connections(file, None).await.unwrap_err();
    assert!(refused(&error), "{file:?}: {error}");
    let names: Vec<String> = keys(&setup.database)
        .await
        .into_iter()
        .map(|key| key.name)
        .collect();
    assert_eq!(names, ["first", "second"], "{file:?}");
    assert!(
        !setup.backups().exists(),
        "no backup is made before a refusal"
    );
}

#[tokio::test]
async fn a_backup_with_a_planted_trigger_is_refused_and_nothing_changes() {
    let setup = Setup::new().await;
    create_key(&setup.database, "second", 2).await.unwrap();
    let planted = [
        "CREATE TRIGGER planted AFTER INSERT ON keys BEGIN SELECT 1; END;",
        // Named as a table SQLite itself makes, and written straight into the schema table, since SQLite refuses that name otherwise.
        "PRAGMA writable_schema = ON;
         INSERT INTO sqlite_schema (type, name, tbl_name, rootpage, sql) VALUES ('trigger', 'sqlite_stat1', 'keys', 0,
             'CREATE TRIGGER sqlite_stat1 AFTER INSERT ON keys BEGIN SELECT 1; END');",
    ];
    for (n, sql) in planted.into_iter().enumerate() {
        let file = tampered(&setup, &format!("trigger-{n}.db"), sql);
        assert_refused_as_not_the_engines_schema(&setup, &file).await;
    }
    create_key(&setup.database, "after-refusal", 3)
        .await
        .unwrap();
    assert_eq!(keys(&setup.database).await.len(), 3);
}

#[tokio::test]
async fn a_backup_with_a_planted_index_view_or_table_is_refused_and_nothing_changes() {
    let setup = Setup::new().await;
    create_key(&setup.database, "second", 2).await.unwrap();
    for (what, sql) in [
        ("index", "CREATE INDEX planted ON keys (removed_at);"),
        ("view", "CREATE VIEW planted AS SELECT id, name FROM keys;"),
        ("table", "CREATE TABLE planted (x INTEGER);"),
    ] {
        let file = tampered(&setup, &format!("{what}.db"), sql);
        assert_refused_as_not_the_engines_schema(&setup, &file).await;
    }
    create_key(&setup.database, "after-refusal", 3)
        .await
        .unwrap();
}

#[tokio::test]
async fn a_backup_with_a_changed_or_missing_object_of_the_engine_is_refused_and_nothing_changes() {
    let setup = Setup::new().await;
    create_key(&setup.database, "second", 2).await.unwrap();
    for (what, sql) in [
        ("added-column", "ALTER TABLE keys ADD COLUMN planted TEXT;"),
        (
            "dropped-check",
            "PRAGMA writable_schema = ON;
             UPDATE sqlite_schema SET sql = replace(sql, ' CHECK (length(hash) = 32)', '') WHERE name = 'keys';",
        ),
        (
            "disarmed-trigger",
            "DROP TRIGGER journal_entries_are_never_updated;
             CREATE TRIGGER journal_entries_are_never_updated BEFORE UPDATE ON journal_entries WHEN 0
             BEGIN SELECT RAISE(ABORT, 'journal entries are never updated'); END;",
        ),
        (
            "missing-trigger",
            "DROP TRIGGER journal_entries_are_never_deleted;",
        ),
        ("missing-index", "DROP INDEX journal_entries_by_batch;"),
    ] {
        let file = tampered(&setup, &format!("{what}.db"), sql);
        assert_refused_as_not_the_engines_schema(&setup, &file).await;
    }
    create_key(&setup.database, "after-refusal", 3)
        .await
        .unwrap();
}

/// Ways to leave a database without a batch identifier to give.
const NO_BATCH_LEFT: [&str; 3] = [
    "UPDATE sqlite_sequence SET seq = 9223372036854775807 WHERE name = 'batches'",
    "UPDATE sqlite_sequence SET seq = 1e19 WHERE name = 'batches'",
    // SQLite goes on from the highest identifier in the table when that is above the sequence.
    "INSERT INTO batches (id, created_at, actor, operation) VALUES (9223372036854775807, 0, 'owner', 'create_key');
     UPDATE sqlite_sequence SET seq = 1 WHERE name = 'batches'",
];

/// Runs `sql` on the database at `file`.
fn damage(file: &Path, sql: &str) {
    Connection::open(file).unwrap().execute_batch(sql).unwrap();
}

/// Leaves `left` batch identifiers to give in the database at `file`.
fn leave_batches(file: &Path, left: i64) {
    let seq = i64::MAX - left;
    damage(
        file,
        &format!("UPDATE sqlite_sequence SET seq = {seq} WHERE name = 'batches'"),
    );
}

/// Every row of every table of the database at `file`, without the statistics SQLite keeps for itself.
fn content(file: &Path) -> Vec<(String, Vec<Vec<Value>>)> {
    let conn = Connection::open(file).unwrap();
    let tables: Vec<String> = conn
        .prepare("SELECT name FROM sqlite_schema WHERE type = 'table' AND name NOT LIKE 'sqlite_stat%' ORDER BY name")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    tables
        .into_iter()
        .map(|table| {
            let mut statement = conn.prepare(&format!("SELECT * FROM {table}")).unwrap();
            let columns = statement.column_count();
            let rows = statement
                .query_map([], |row| {
                    (0..columns).map(|column| row.get(column)).collect()
                })
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap();
            (table, rows)
        })
        .collect()
}

/// Checks that a backup of the database as it is now, made after one more change, is restored.
async fn assert_its_own_backup_is_restored(setup: &Setup, sql: &str) {
    create_key(&setup.database, "after", 3).await.unwrap();
    let own = setup.back_up_now("own", 4);
    let restored = setup.restore(&own).await;
    assert!(restored.is_ok(), "{sql}: {restored:?}");
    create_key(&setup.database, "last", 5).await.unwrap();
}

/// Checks that a restore of `backup` fails for the lack of a batch identifier, not as a full disk, and changes nothing.
async fn assert_no_batch_is_no_full_disk(setup: &Setup, backup: &Path, what: &str) {
    let before = (content(&setup.file()), names(setup.dir.path()));
    let restored = setup.restore(backup).await;
    let Err(error) = restored else {
        panic!("{what}: {restored:?}");
    };
    assert!(
        matches!(&error, RestoreError::Storage(source) if !source.is_disk_full()),
        "{what}: {error:?}"
    );
    assert!(
        format!("{error:?}").contains("the restored copy has no batch identifier left"),
        "{what}: {error:?}"
    );
    let after = (content(&setup.file()), names(setup.dir.path()));
    assert_eq!(after, before, "{what}");
    assert!(
        !setup.backups().exists(),
        "{what}: no backup is made before the failure"
    );
}

#[tokio::test]
async fn a_restore_with_no_batch_identifier_left_for_its_own_batch_changes_nothing_and_blames_no_full_disk()
 {
    for sql in NO_BATCH_LEFT {
        for in_backup in [true, false] {
            let setup = Setup::new().await;
            // The restore writes a batch of its own for a key made after the backup.
            create_key(&setup.database, "second", 2).await.unwrap();
            let damaged = if in_backup {
                setup.backup.clone()
            } else {
                setup.file()
            };
            damage(&damaged, sql);
            assert_no_batch_is_no_full_disk(&setup, &setup.backup, &format!("{in_backup}: {sql}"))
                .await;
        }
    }
}

#[tokio::test]
async fn an_upgrade_step_without_a_batch_identifier_to_give_changes_nothing_and_blames_no_full_disk()
 {
    // With one left, the step that ends the duplicate marks takes it, and the restore's own batch finds none. With two left, the restore's own batch takes the last.
    for left in 0..=2 {
        let setup = Setup::new().await;
        let older = setup.dir.path().join("older.db");
        drop(testing::marked_folder(&older));
        let backup = back_up(&older, &setup.dir.path().join("older"), Kind::Daily, at(1)).unwrap();
        leave_batches(&backup, left);
        assert_no_batch_is_no_full_disk(&setup, &backup, &format!("{left} left")).await;
    }
}

#[tokio::test]
async fn a_restore_whose_own_batch_takes_the_last_identifier_stops_and_the_database_still_saves_a_change()
 {
    for in_backup in [true, false] {
        let setup = Setup::new().await;
        // The restore writes a batch of its own for a key made after the backup.
        create_key(&setup.database, "second", 2).await.unwrap();
        let short = if in_backup {
            setup.backup.clone()
        } else {
            setup.file()
        };
        leave_batches(&short, 1);
        let what = format!("in the backup: {in_backup}");
        assert_no_batch_is_no_full_disk(&setup, &setup.backup, &what).await;
        create_key(&setup.database, "after", 3).await.unwrap();
    }
}

#[tokio::test]
async fn a_restore_that_leaves_a_batch_identifier_works_and_one_more_change_is_saved() {
    // The restore takes one identifier when it has a key to carry, and none when it has not.
    for (key_to_carry, left) in [(true, 2), (false, 1)] {
        for in_backup in [true, false] {
            let setup = Setup::new().await;
            if key_to_carry {
                create_key(&setup.database, "second", 2).await.unwrap();
            }
            let short = if in_backup {
                setup.backup.clone()
            } else {
                setup.file()
            };
            leave_batches(&short, left);
            let what = format!("{left} left, in the backup: {in_backup}");
            let restored = setup.restore(&setup.backup).await;
            assert!(restored.is_ok(), "{what}: {restored:?}");
            let change = create_key(&setup.database, "after", 3).await;
            assert!(change.is_ok(), "{what}: {change:?}");
        }
    }
}

#[tokio::test]
async fn a_restore_with_no_key_to_carry_and_no_batch_identifier_left_changes_nothing_and_blames_no_full_disk()
 {
    // The restore opens its own batch before it knows whether the batch will hold a change.
    for sql in NO_BATCH_LEFT {
        let setup = Setup::new().await;
        damage(&setup.backup, sql);
        assert_no_batch_is_no_full_disk(&setup, &setup.backup, sql).await;
    }
}

#[tokio::test]
async fn a_backup_with_a_high_or_unreadable_last_batch_identifier_is_restored_and_so_is_the_next_backup()
 {
    for sql in [
        "UPDATE sqlite_sequence SET seq = 4611686018427387903 WHERE name = 'batches'",
        "UPDATE sqlite_sequence SET seq = 9223372036854775797 WHERE name = 'batches'",
        "UPDATE sqlite_sequence SET seq = 'many' WHERE name = 'batches'",
        "UPDATE sqlite_sequence SET seq = NULL WHERE name = 'batches'",
    ] {
        let setup = Setup::new().await;
        damage(&setup.backup, sql);
        let restored = setup.restore(&setup.backup).await;
        assert!(restored.is_ok(), "{sql}: {restored:?}");
        assert_its_own_backup_is_restored(&setup, sql).await;
    }
}

#[tokio::test]
async fn a_backup_whose_sequence_is_not_a_number_never_brings_a_used_batch_identifier_back() {
    for seq in ["'many'", "NULL"] {
        let setup = Setup::new().await;
        damage(
            &setup.backup,
            &format!("UPDATE sqlite_sequence SET seq = {seq} WHERE name = 'batches'"),
        );
        for (name, minute) in [("second", 3), ("third", 4)] {
            create_key(&setup.database, name, minute).await.unwrap();
        }
        let highest = || -> i64 {
            Connection::open(setup.file())
                .unwrap()
                .query_row("SELECT max(id) FROM batches", [], |row| row.get(0))
                .unwrap()
        };
        let used = highest();
        let restored = setup.restore(&setup.backup).await;
        assert!(restored.is_ok(), "{seq}: {restored:?}");
        assert_eq!(highest(), used + 1, "{seq}: the restore's own batch");
        create_key(&setup.database, "after", 5).await.unwrap();
        assert_eq!(highest(), used + 2, "{seq}");
    }
}

#[tokio::test]
async fn the_upgrade_of_an_older_backup_never_gives_a_batch_identifier_the_replaced_database_used()
{
    let setup = Setup::new().await;
    let older = setup.dir.path().join("older.db");
    drop(testing::marked_folder(&older));
    let backup = back_up(&older, &setup.dir.path().join("older"), Kind::Daily, at(1)).unwrap();
    let in_backup = testing::batch_ids(&backup);
    let names = [
        "b", "c", "d", "e", "f", "g", "h", "i", "j", "k", "l", "m", "n", "o",
    ];
    for (name, byte) in names.into_iter().zip(2..) {
        create_key(&setup.database, name, byte).await.unwrap();
    }
    let used = *testing::batch_ids(&setup.file()).last().unwrap();
    assert!(used > *in_backup.last().unwrap() + 1, "{used}");

    setup.restore(&backup).await.unwrap();

    let (kept, given): (Vec<_>, Vec<_>) = testing::batch_ids(&setup.file())
        .into_iter()
        .zip(testing::batches(&setup.file()))
        .map(|(id, batch)| (id, batch.operation))
        .partition(|(id, _)| in_backup.contains(id));
    assert_eq!(kept.len(), in_backup.len());
    assert_eq!(
        given,
        [
            (used + 1, "end_duplicate_marks".to_owned()),
            (used + 2, "restore".to_owned())
        ]
    );
}

#[tokio::test]
async fn a_change_after_the_restore_of_the_oldest_schema_gets_a_batch_identifier_never_used_before()
{
    let setup = Setup::new().await;
    for (name, byte) in [("second", 2), ("third", 3)] {
        create_key(&setup.database, name, byte).await.unwrap();
    }
    let used = testing::batch_ids(&setup.file());
    // It never gave a batch identifier, so SQLite keeps no sequence for it yet.
    let oldest = setup.dir.path().join("oldest.db");
    let mut conn = Connection::open(&oldest).unwrap();
    upgrade::run(&mut conn, &upgrade::STEPS[..1]).unwrap();
    drop(conn);
    let backup = back_up(
        &oldest,
        &setup.dir.path().join("oldest"),
        Kind::Daily,
        at(1),
    )
    .unwrap();

    setup.restore(&backup).await.unwrap();
    create_key(&setup.database, "after", 4).await.unwrap();

    let highest = *used.last().unwrap();
    assert_eq!(
        testing::batch_ids(&setup.file()),
        [highest + 1, highest + 2],
        "the restore's own batch and the change after it"
    );
}

#[tokio::test]
async fn a_restore_over_a_database_with_a_high_batch_identifier_leaves_one_whose_backups_are_restored()
 {
    for sql in [
        "UPDATE sqlite_sequence SET seq = 4611686018427387904 WHERE name = 'batches'",
        "INSERT INTO batches (id, created_at, actor, operation) VALUES (4611686018427387904, 0, 'owner', 'create_key')",
    ] {
        let setup = Setup::new().await;
        damage(&setup.file(), sql);
        let restored = setup.restore(&setup.backup).await;
        assert!(restored.is_ok(), "{sql}: {restored:?}");
        assert_its_own_backup_is_restored(&setup, sql).await;
    }
}

#[tokio::test]
async fn the_backup_is_checked_with_its_schema_untrusted() {
    let setup = Setup::new().await;
    let checked = setup.database.check(&setup.backup, None).unwrap();
    let trusted: i64 = checked
        .pragma_query_value(None, "trusted_schema", |row| row.get(0))
        .unwrap();
    assert_eq!(trusted, 0);
}

#[tokio::test]
async fn a_backup_swapped_while_the_restore_waits_for_queued_jobs_is_never_put_in_place() {
    let setup = Setup::new().await;
    let swapped = tampered(
        &setup,
        "swapped.db",
        "CREATE TRIGGER planted AFTER INSERT ON keys BEGIN SELECT 1; END;",
    );
    // A read job that holds its reader thread until released, so the restore waits for it after its check.
    let (started, running) = std::sync::mpsc::channel();
    let (release, released) = std::sync::mpsc::channel::<()>();
    let held = setup.database.read(move |_| {
        started.send(()).unwrap();
        released.recv().unwrap();
    });
    running.recv().unwrap();
    let restoring = tokio::spawn({
        let database = Arc::clone(&setup.database);
        let (backup, backups) = (setup.backup.clone(), setup.backups());
        async move { database.restore(&backup, &backups, None, &[], at(60)).await }
    });
    // Once the restore has checked the backup and begun to stop the readers, a new read waits in the queue.
    while !restoring.is_finished() {
        let probe = setup.database.read(|_| ());
        if tokio::time::timeout(std::time::Duration::from_millis(250), probe)
            .await
            .is_err()
        {
            break;
        }
    }
    fs::rename(&swapped, &setup.backup).unwrap();
    release.send(()).unwrap();
    held.await.unwrap();
    let outcome = restoring.await.unwrap();
    let planted: Vec<String> = Connection::open(setup.file())
        .unwrap()
        .prepare("SELECT name FROM sqlite_schema WHERE type = 'trigger' AND name = 'planted'")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert!(
        planted.is_empty(),
        "the restore put in place a file it never checked: {outcome:?}"
    );
}

/// Copies the stored database of the release `release` from `tests/upgrades` into `folder`, and returns the copy.
fn stored_database(release: &str, folder: &Path) -> PathBuf {
    let stored = folder.join(format!("{release}.sqlite3"));
    fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("tests/upgrades/{release}.sqlite3")),
        &stored,
    )
    .unwrap();
    stored
}

#[tokio::test]
async fn a_backup_of_every_schema_version_the_engine_knows_restores() {
    let setup = Setup::new().await;
    for release in ["v0.0.1", "v0.0.2"] {
        let stored = stored_database(release, setup.dir.path());
        let backup = back_up(&stored, &setup.dir.path().join(release), Kind::Daily, at(1)).unwrap();
        setup.restore(&backup).await.unwrap();
    }
    // The stored database of the first release, upgraded one step at a time as each release would, and opened so SQLite's statistics tables are made.
    let upgraded = stored_database("v0.0.1", setup.dir.path());
    for reached in 1..=upgrade::STEPS.len() {
        let steps = &upgrade::STEPS[..reached];
        let Opened::Ready(database) = open_with(&upgraded, steps).unwrap() else {
            panic!("the engine knows the stored database");
        };
        drop(database);
        let version = upgrade::newest(steps);
        let backup = back_up(
            &upgraded,
            &setup.dir.path().join(format!("version-{version}")),
            Kind::Daily,
            at(2),
        )
        .unwrap();
        assert_eq!(testing::user_version(&backup), version);
        setup.restore(&backup).await.unwrap();
        assert_eq!(testing::user_version(&setup.file()), SCHEMA_VERSION);
    }
}

/// A backup made while the owner could still mark a duplicate restores: its marks end, and history shows the owner's old batches beside the entries that ended the marks.
#[tokio::test]
async fn a_backup_that_holds_duplicate_marks_restores_with_its_marks_ended_and_its_history_readable()
 {
    let setup = Setup::new().await;
    let older = setup.dir.path().join("older.db");
    drop(testing::marked_folder(&older));
    let backup = back_up(&older, &setup.dir.path().join("older"), Kind::Daily, at(1)).unwrap();
    setup.restore(&backup).await.unwrap();
    let counted: Vec<i64> = testing::transactions(&setup.file())
        .into_iter()
        .filter(|transaction| transaction.counted)
        .map(|transaction| transaction.id.0)
        .collect();
    assert_eq!(counted, [1, 2, 3, 6]);
    let marks = setup
        .database
        .read(|reader| reader.history(&HistoryFilter::default(), None, 100))
        .await
        .unwrap()
        .unwrap()
        .into_iter()
        .filter(|entry| entry.field.as_deref() == Some("duplicate_of"))
        .map(|entry| (entry.batch.0, entry.operation, entry.old, entry.new))
        .collect::<Vec<_>>();
    let ended = |of: i64| {
        (
            13,
            "end_duplicate_marks".to_owned(),
            Some(of.into()),
            None::<serde_json::Value>,
        )
    };
    let marked = |batch: i64, of: i64| (batch, "mark_duplicate".to_owned(), None, Some(of.into()));
    let separated = |batch: i64| (batch, "separate_purchases".to_owned(), Some(1.into()), None);
    assert_eq!(
        marks,
        [
            ended(1),
            ended(1),
            ended(1),
            ended(2),
            ended(1),
            (12, "undo".to_owned(), None, Some(1.into())),
            separated(11),
            marked(10, 1),
            marked(8, 1),
            marked(7, 1),
            marked(6, 1),
            marked(5, 2),
            separated(4),
            marked(3, 1),
        ]
    );
}

#[tokio::test]
async fn a_database_newer_than_the_engine_waits_for_a_restore_and_is_backed_up_first() {
    let setup = Setup::new().await;
    let path = setup.file();
    let Setup {
        dir,
        database,
        backup,
        ..
    } = setup;
    drop(Arc::into_inner(database).unwrap());
    testing::set_user_version(&path, 99);
    let newer = NewerDatabase {
        found: 99,
        known: SCHEMA_VERSION,
    };
    let database = Arc::new(Database::waiting_for_restore(&path, newer));
    assert_eq!(database.newer(), Some(newer));
    let refused = database.read(|_| ()).await;
    assert!(
        refused.is_err(),
        "a job is dropped while the database waits"
    );
    let restored = database
        .restore(&backup, &dir.path().join("backups"), None, &[], at(60))
        .await
        .unwrap();
    assert_eq!(database.newer(), None);
    assert_eq!(testing::user_version(&restored.before_restore.file), 99);
    let names: Vec<String> = keys(&database)
        .await
        .into_iter()
        .map(|key| key.name)
        .collect();
    assert_eq!(names, ["first"]);
}

#[tokio::test]
async fn a_restore_that_fails_after_the_connections_closed_leaves_the_database_serving_as_it_was() {
    let setup = Setup::new().await;
    create_key(&setup.database, "second", 2).await.unwrap();
    let broken = backup_whose_upgrade_fails(&setup);
    let error = setup.restore(&broken).await.unwrap_err();
    assert!(
        matches!(
            error,
            RestoreError::Storage(StorageError::UpgradeViolation { .. })
        ),
        "{error}"
    );
    let names: Vec<String> = keys(&setup.database)
        .await
        .into_iter()
        .map(|key| key.name)
        .collect();
    assert_eq!(names, ["first", "second"]);
    create_key(&setup.database, "third", 3).await.unwrap();
    assert!(
        names_in(setup.dir.path())
            .iter()
            .all(|name| !name.contains(".tmp-")),
        "the temporary copy is removed"
    );
}

/// A backup of the stored database of `v0.0.1` that passes the backup check and holds a key naming a batch it lacks, so the upgrade of its copy fails its foreign key check after the connections closed.
fn backup_whose_upgrade_fails(setup: &Setup) -> PathBuf {
    let stored = stored_database("v0.0.1", setup.dir.path());
    let backup = back_up(
        &stored,
        &setup.dir.path().join("broken"),
        Kind::Daily,
        at(1),
    )
    .unwrap();
    Connection::open(&backup)
        .unwrap()
        .execute_batch(
            "PRAGMA foreign_keys = OFF;
             INSERT INTO keys (name, kind, hash, created_batch_id) VALUES ('orphan', 'full', zeroblob(32), 999);",
        )
        .unwrap();
    backup
}

fn names_in(folder: &Path) -> Vec<String> {
    names(folder)
}

/// A list that came after the backup can have named the account, and the restore loses it.
#[tokio::test]
async fn a_restore_forgets_since_when_the_lists_leave_out_an_account() {
    let setup = Setup::new().await;
    let file = setup.file();
    let connection = testing::add_connection(&file, "item-1", "sentinel-access-token");
    let account = testing::add_account(&file, connection, "account-1");
    testing::set_left_out(&file, connection, account, at(0), at(5));
    let saved = setup.dir.path().join("left-out");
    let backup = back_up(&file, &saved, Kind::Daily, at(6)).unwrap();
    setup.restore(&backup).await.unwrap();
    assert_eq!(testing::list_times(&file, account).0, None);
}

#[tokio::test]
async fn restoring_the_same_backup_twice_leaves_the_same_keys() {
    let setup = Setup::new().await;
    create_key(&setup.database, "second", 2).await.unwrap();
    setup.restore(&setup.backup).await.unwrap();
    let once = keys(&setup.database).await;
    setup.restore(&setup.backup).await.unwrap();
    let twice = keys(&setup.database).await;
    let state = |keys: &[Key]| -> Vec<(KeyId, String, Option<Timestamp>)> {
        keys.iter()
            .map(|key| (key.id, key.name.clone(), key.removed_at))
            .collect()
    };
    assert_eq!(state(&once), state(&twice));
}

#[tokio::test]
async fn the_oldest_backup_made_by_a_restore_can_itself_be_restored() {
    let setup = Setup::new().await;
    for minute in 1..=3 {
        setup
            .database
            .restore(&setup.backup, &setup.backups(), None, &[], at(minute))
            .await
            .unwrap();
    }
    let made: Vec<String> = names(&setup.backups());
    assert_eq!(made.len(), 3, "{made:?}");
    let oldest = setup.backups().join(&made[0]);
    setup
        .database
        .restore(&oldest, &setup.backups(), None, &[], at(4))
        .await
        .unwrap();
    assert_eq!(names(&setup.backups()).len(), 3);
    let active: Vec<String> = keys(&setup.database)
        .await
        .into_iter()
        .filter(|key| key.removed_at.is_none())
        .map(|key| key.name)
        .collect();
    assert_eq!(active, ["first"]);
}

#[tokio::test]
async fn a_restore_that_fails_removes_no_backup_made_before_an_earlier_restore() {
    let setup = Setup::new().await;
    for minute in 1..=3 {
        setup
            .database
            .restore(&setup.backup, &setup.backups(), None, &[], at(minute))
            .await
            .unwrap();
    }
    let before = names(&setup.backups());
    let broken = backup_whose_upgrade_fails(&setup);
    let error = setup.restore(&broken).await.unwrap_err();
    assert!(matches!(error, RestoreError::Storage(_)), "{error}");
    assert_eq!(names(&setup.backups()), before);
}

/// A downgrade (ADR-0017 decision 11). This engine backs up the stored database of `v0.0.1` and upgrades it, and a change is saved after the upgrade. An engine that knows only the schema of `v0.0.1` refuses the upgraded database with both versions, restores the backup made before the upgrade, and finds every change written under `v0.0.1`.
#[tokio::test]
async fn a_downgrade_restores_the_backup_made_before_the_upgrade_with_every_change_of_the_older_release()
 {
    let dir = tempfile::tempdir().unwrap();
    // Read from a copy, so the stored database is never opened for writing.
    let stored = dir.path().join("v0.0.1.sqlite3");
    fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/upgrades/v0.0.1.sqlite3"),
        &stored,
    )
    .unwrap();
    let older_steps = &upgrade::STEPS[..1];
    let older = upgrade::newest(older_steps);
    assert_eq!(testing::user_version(&stored), older);
    assert!(older < SCHEMA_VERSION);

    let file = dir.path().join(DATABASE_FILE);
    let backups = dir.path().join("backups");
    fs::copy(&stored, &file).unwrap();
    let before =
        before_upgrade(&file, &backups, dir.path(), (older, SCHEMA_VERSION), at(0)).unwrap();
    let Opened::Ready(upgraded) = open(&file).unwrap() else {
        panic!("this engine knows the stored database");
    };
    create_key(&upgraded, "after-upgrade", 9).await.unwrap();
    drop(upgraded);
    assert_eq!(testing::user_version(&file), SCHEMA_VERSION);

    let upgraded_bytes = fs::read(&file).unwrap();
    let Opened::Newer(newer) = open_with(&file, older_steps).unwrap() else {
        panic!("the older engine opened the upgraded database");
    };
    assert_eq!(
        newer,
        NewerDatabase {
            found: SCHEMA_VERSION,
            known: older
        }
    );
    assert_eq!(
        fs::read(&file).unwrap(),
        upgraded_bytes,
        "the older engine changed the upgraded database"
    );

    let database = Arc::new(Database::waiting(&file, newer, older_steps));
    database
        .restore(&before.file, &backups, None, &[], at(60))
        .await
        .unwrap();
    assert_eq!(database.newer(), None);
    let restored: Vec<(String, bool)> = keys(&database)
        .await
        .into_iter()
        .map(|key| (key.name, key.removed_at.is_some()))
        .collect();
    assert_eq!(
        restored,
        [
            ("sorter-agent".to_owned(), false),
            ("reader-agent".to_owned(), true),
            ("full-agent".to_owned(), false),
            ("category-agent".to_owned(), false),
            ("after-upgrade".to_owned(), true),
        ]
    );
    drop(database);
    assert_eq!(testing::user_version(&file), older);
    assert_eq!(
        testing::category_requests(&file),
        testing::category_requests(&stored)
    );
    let entries = testing::entry_values(&file);
    let written = testing::entry_values(&stored);
    assert_eq!(written.len(), 7);
    assert_eq!(entries[..written.len()], written[..]);
}

/// Starts a connect sign-in on `database`, as the connect command does, and returns it.
async fn start_sign_in(database: &Database) -> crate::storage::SignIn {
    let new = crate::storage::NewSignIn {
        kind: crate::storage::SignInKind::Connect,
        link_token: crate::secret::Secret::new("sentinel-link-token".to_owned()),
        url: crate::secret::Secret::new("https://hosted.plaid.example/sentinel".to_owned()),
        expires_at: at(30),
        now: at(1),
    };
    database.start_sign_in(new).await.unwrap().unwrap().0
}

async fn answered(database: &Database, id: crate::storage::SignInId) {
    let held = crate::storage::HeldConnection {
        access_token: crate::secret::Secret::new("sentinel-access-token".to_owned()),
        provider_item: "item-new".to_owned(),
    };
    assert!(database.sign_in_answered(id, held).await.unwrap().unwrap());
}

#[tokio::test]
async fn a_restore_is_refused_while_a_sign_in_waits_or_is_answered_and_the_database_serves_on() {
    for answering in [false, true] {
        let setup = Setup::new().await;
        let session = start_sign_in(&setup.database).await;
        if answering {
            answered(&setup.database, session.id).await;
        }
        let error = setup.restore(&setup.backup).await.unwrap_err();
        assert!(
            matches!(error, RestoreError::SignInWaiting { id } if id == session.id),
            "{error}"
        );
        assert!(!error.to_string().contains("sentinel"), "{error}");
        assert!(
            !setup.backups().exists() || names(&setup.backups()).is_empty(),
            "a refused restore backs nothing up"
        );
        create_key(&setup.database, "after-refusal", 2)
            .await
            .unwrap();
        assert_eq!(keys(&setup.database).await.len(), 2);
        let expected = vec![(
            if answering { "answering" } else { "waiting" }.to_owned(),
            answering,
        )];
        assert_eq!(testing::sign_ins(&setup.file()), expected);
    }
}

#[tokio::test]
async fn a_restore_runs_again_once_the_sign_in_is_cancelled() {
    let setup = Setup::new().await;
    let session = start_sign_in(&setup.database).await;
    setup
        .database
        .end_sign_in(session.id, crate::storage::Ending::Cancelled, at(2))
        .await
        .unwrap()
        .unwrap();
    setup.restore(&setup.backup).await.unwrap();
    assert_eq!(keys(&setup.database).await.len(), 1);
}

#[tokio::test]
async fn a_sign_in_open_in_the_backup_is_cancelled_in_the_restored_database() {
    for answering in [false, true] {
        let setup = Setup::new().await;
        let session = start_sign_in(&setup.database).await;
        if answering {
            answered(&setup.database, session.id).await;
        }
        let backup = back_up(
            &setup.file(),
            &setup.dir.path().join("with-sign-in"),
            Kind::Daily,
            at(3),
        )
        .unwrap();
        setup
            .database
            .end_sign_in(session.id, crate::storage::Ending::Expired, at(4))
            .await
            .unwrap()
            .unwrap();
        setup.restore(&backup).await.unwrap();
        assert_eq!(
            testing::sign_ins(&setup.file()),
            [("cancelled".to_owned(), false)]
        );
        let open = setup
            .database
            .read(|reader| reader.open_sign_in())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(open, None);
    }
}

#[tokio::test]
async fn a_connection_still_to_be_removed_at_plaid_is_carried_into_the_restored_database() {
    let setup = Setup::new().await;
    let keep = |token: &str| {
        Connection::open(setup.file())
            .unwrap()
            .execute(
                "INSERT INTO connections_to_remove (access_token, environment) VALUES (?1, 'production')",
                [token],
            )
            .unwrap();
    };
    keep("sentinel-in-both");
    let backup = back_up(
        &setup.file(),
        &setup.dir.path().join("with-removal"),
        Kind::Daily,
        at(3),
    )
    .unwrap();
    keep("sentinel-after-the-backup");
    setup.restore(&backup).await.unwrap();
    let kept: Vec<String> = Connection::open(setup.file())
        .unwrap()
        .prepare("SELECT access_token || ' ' || environment FROM connections_to_remove ORDER BY access_token")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(
        kept,
        [
            "sentinel-after-the-backup production",
            "sentinel-in-both production"
        ]
    );
}

#[tokio::test]
async fn a_backup_with_a_connection_to_remove_in_another_environment_is_refused_while_keys_are_stored()
 {
    let setup = Setup::new().await;
    Connection::open(setup.file())
        .unwrap()
        .execute_batch("INSERT INTO connections_to_remove (access_token, environment) VALUES ('sentinel-token', 'sandbox')")
        .unwrap();
    let backup = setup.back_up_now("to-remove", 3);
    let backups = setup.backups();
    let restore = |keys| {
        setup
            .database
            .restore(&backup, &backups, Some(keys), &[], at(60))
    };
    let error = restore(Environment::Production).await.unwrap_err();
    assert!(
        matches!(
            error,
            RestoreError::EnvironmentMismatch {
                backup: Environment::Sandbox,
                keys: Environment::Production
            }
        ),
        "{error}"
    );
    assert!(!error.to_string().contains("sentinel"), "{error}");
    restore(Environment::Sandbox).await.unwrap();
}

/// Connects the provider item `item`, made in `environment`, with one account named `name`, as a finished connect sign-in stores it, and returns the connection and its account.
async fn connect(
    database: &Database,
    item: &str,
    environment: Environment,
    name: &str,
) -> (ConnectionId, AccountId) {
    let session = start_sign_in(database).await;
    let held = crate::storage::HeldConnection {
        access_token: crate::secret::Secret::new("sentinel-access-token".to_owned()),
        provider_item: item.to_owned(),
    };
    assert!(
        database
            .sign_in_answered(session.id, held)
            .await
            .unwrap()
            .unwrap()
    );
    let account = crate::storage::NewAccount {
        provider_account: format!("{item}-account"),
        name: name.to_owned(),
        institution: Some("First Platypus Bank".to_owned()),
        last_four: Some("1234".to_owned()),
        reopen: None,
    };
    let connected = database
        .finish_connect(session.id, environment, vec![account], at(2))
        .await
        .unwrap()
        .unwrap();
    (connected.connection, connected.accounts[0])
}

/// The connection `id` with its one open account, named `name`, as the check names it.
fn lost(id: ConnectionId, account: AccountId, name: &str) -> LostConnection {
    LostConnection {
        id,
        accounts: vec![Account {
            id: account,
            name: name.to_owned(),
            institution: Some("First Platypus Bank".to_owned()),
            last_four: Some("1234".to_owned()),
            closed: false,
        }],
    }
}

impl Setup {
    /// A checked backup of the database as it is now, in a folder of its own.
    fn back_up_now(&self, folder: &str, minute: i64) -> PathBuf {
        back_up(
            &self.file(),
            &self.dir.path().join(folder),
            Kind::Daily,
            at(minute),
        )
        .unwrap()
    }

    async fn lost_connections(
        &self,
        backup: &Path,
        keys: Option<Environment>,
    ) -> Result<Vec<LostConnection>, RestoreError> {
        self.database.lost_connections(backup, keys).await
    }
}

#[tokio::test]
async fn a_backup_made_in_another_plaid_environment_is_refused_while_keys_are_stored_and_nothing_changes()
 {
    let setup = Setup::new().await;
    connect(&setup.database, "item-a", Environment::Sandbox, "Checking").await;
    let backup = setup.back_up_now("sandbox", 3);
    let error = setup
        .database
        .restore(
            &backup,
            &setup.backups(),
            Some(Environment::Production),
            &[],
            at(60),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(
            error,
            RestoreError::EnvironmentMismatch {
                backup: Environment::Sandbox,
                keys: Environment::Production
            }
        ),
        "{error}"
    );
    assert!(!error.to_string().contains("sentinel"), "{error}");
    assert!(
        !setup.backups().exists() || names(&setup.backups()).is_empty(),
        "a refused restore backs nothing up"
    );
    let checked = setup
        .lost_connections(&backup, Some(Environment::Production))
        .await
        .unwrap_err();
    assert!(
        matches!(checked, RestoreError::EnvironmentMismatch { .. }),
        "{checked}"
    );
    create_key(&setup.database, "after-refusal", 2)
        .await
        .unwrap();
    assert_eq!(keys(&setup.database).await.len(), 2);
}

#[tokio::test]
async fn a_backup_is_restored_under_keys_of_its_own_environment_or_with_no_keys_stored() {
    for keys_stored in [Some(Environment::Sandbox), None] {
        let setup = Setup::new().await;
        connect(&setup.database, "item-a", Environment::Sandbox, "Checking").await;
        let backup = setup.back_up_now("sandbox", 3);
        create_key(&setup.database, "later", 2).await.unwrap();
        setup
            .database
            .restore(&backup, &setup.backups(), keys_stored, &[], at(60))
            .await
            .unwrap();
        let active = keys(&setup.database)
            .await
            .into_iter()
            .filter(|key| key.removed_at.is_none())
            .count();
        assert_eq!(active, 1, "{keys_stored:?}");
    }
}

#[tokio::test]
async fn a_backup_with_no_provider_connection_is_restored_under_keys_of_either_environment() {
    for environment in [Environment::Sandbox, Environment::Production] {
        let setup = Setup::new().await;
        setup
            .database
            .restore(
                &setup.backup,
                &setup.backups(),
                Some(environment),
                &[],
                at(60),
            )
            .await
            .unwrap();
    }
}

#[tokio::test]
async fn the_check_names_each_connection_made_after_the_backup_and_changes_nothing() {
    let setup = Setup::new().await;
    connect(&setup.database, "item-a", Environment::Sandbox, "Checking").await;
    let backup = setup.back_up_now("with-a", 3);
    let (b, b_account) = connect(&setup.database, "item-b", Environment::Sandbox, "Savings").await;
    let (c, c_account) = connect(&setup.database, "item-c", Environment::Sandbox, "Card").await;
    let before = fs::read(setup.file()).unwrap();
    let named = setup
        .lost_connections(&backup, Some(Environment::Sandbox))
        .await
        .unwrap();
    assert_eq!(
        named,
        [lost(b, b_account, "Savings"), lost(c, c_account, "Card")]
    );
    let json = serde_json::to_string(&named).unwrap();
    assert!(!json.contains("sentinel"), "{json}");
    assert!(!json.contains("item-"), "{json}");
    assert_eq!(fs::read(setup.file()).unwrap(), before);
    assert!(!setup.backups().exists(), "the check backs nothing up");
    assert_eq!(
        setup.lost_connections(&backup, None).await.unwrap().len(),
        2
    );
    let none = setup
        .lost_connections(&setup.back_up_now("now", 4), None)
        .await
        .unwrap();
    assert_eq!(none, []);
}

#[tokio::test]
async fn a_connection_whose_identifier_the_backup_gives_another_provider_item_is_named() {
    let setup = Setup::new().await;
    let (x, _) = connect(&setup.database, "item-x", Environment::Sandbox, "Checking").await;
    let with_x = setup.back_up_now("with-x", 3);
    setup.restore_accepting(&setup.backup, &[x]).await.unwrap();
    let (y, y_account) = connect(&setup.database, "item-y", Environment::Sandbox, "Savings").await;
    assert_eq!(
        y, x,
        "the restored database gives item-y the identifier item-x has in the backup"
    );
    let named = setup.lost_connections(&with_x, None).await.unwrap();
    assert_eq!(named, [lost(y, y_account, "Savings")]);
}

#[tokio::test]
async fn the_check_refuses_what_the_restore_refuses() {
    let setup = Setup::new().await;
    let notes = setup.dir.path().join("notes.txt");
    fs::write(&notes, "text").unwrap();
    let error = setup.lost_connections(&notes, None).await.unwrap_err();
    assert!(matches!(error, RestoreError::NotABackup { .. }), "{error}");
    let session = start_sign_in(&setup.database).await;
    let error = setup
        .lost_connections(&setup.backup, None)
        .await
        .unwrap_err();
    assert!(
        matches!(error, RestoreError::SignInWaiting { id } if id == session.id),
        "{error}"
    );
}

#[tokio::test]
async fn a_backup_older_than_provider_connections_names_every_connection_and_passes_any_keys() {
    let setup = Setup::new().await;
    let (a, a_account) = connect(&setup.database, "item-a", Environment::Sandbox, "Checking").await;
    let stored = setup.dir.path().join("v0.0.1.sqlite3");
    fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/upgrades/v0.0.1.sqlite3"),
        &stored,
    )
    .unwrap();
    let old = back_up(&stored, &setup.dir.path().join("old"), Kind::Daily, at(3)).unwrap();
    let named = setup
        .lost_connections(&old, Some(Environment::Production))
        .await
        .unwrap();
    assert_eq!(named, [lost(a, a_account, "Checking")]);
}

#[tokio::test]
async fn a_database_newer_than_the_engine_is_checked_before_its_restore() {
    let setup = Setup::new().await;
    let (a, a_account) = connect(&setup.database, "item-a", Environment::Sandbox, "Checking").await;
    let path = setup.file();
    let Setup {
        dir,
        database,
        backup,
        ..
    } = setup;
    drop(Arc::into_inner(database).unwrap());
    testing::set_user_version(&path, 99);
    let newer = NewerDatabase {
        found: 99,
        known: SCHEMA_VERSION,
    };
    let database = Arc::new(Database::waiting_for_restore(&path, newer));
    let named = database
        .lost_connections(&backup, Some(Environment::Production))
        .await
        .unwrap();
    assert_eq!(named, [lost(a, a_account, "Checking")]);
    database
        .restore(
            &backup,
            &dir.path().join("backups"),
            Some(Environment::Production),
            &[a],
            at(60),
        )
        .await
        .unwrap();
    assert_eq!(database.newer(), None);
}

#[tokio::test]
async fn a_restore_that_would_lose_a_connection_it_does_not_accept_is_refused_and_the_database_serves_on()
 {
    let setup = Setup::new().await;
    let (a, a_account) = connect(&setup.database, "item-a", Environment::Sandbox, "Checking").await;
    let error = setup.restore(&setup.backup).await.unwrap_err();
    assert!(
        matches!(&error, RestoreError::LosesConnections { connections } if *connections == [a]),
        "{error}"
    );
    let message = error.to_string();
    assert!(!message.contains("sentinel"), "{message}");
    assert!(!message.contains("item-"), "{message}");
    assert!(
        !setup.backups().exists() || names(&setup.backups()).is_empty(),
        "a refused restore backs nothing up"
    );
    assert_eq!(
        setup.lost_connections(&setup.backup, None).await.unwrap(),
        [lost(a, a_account, "Checking")],
        "the connection is still held"
    );
    create_key(&setup.database, "after-refusal", 2)
        .await
        .unwrap();
    assert_eq!(keys(&setup.database).await.len(), 2);
}

#[tokio::test]
async fn a_restore_that_accepts_every_connection_it_loses_runs() {
    let setup = Setup::new().await;
    let (a, _) = connect(&setup.database, "item-a", Environment::Sandbox, "Checking").await;
    let (b, _) = connect(&setup.database, "item-b", Environment::Sandbox, "Savings").await;
    setup
        .restore_accepting(&setup.backup, &[b, a])
        .await
        .unwrap();
    assert_eq!(
        setup.lost_connections(&setup.backup, None).await.unwrap(),
        []
    );
}

#[tokio::test]
async fn a_connection_made_after_the_owner_accepted_the_list_refuses_the_restore() {
    let setup = Setup::new().await;
    let (a, _) = connect(&setup.database, "item-a", Environment::Sandbox, "Checking").await;
    let (b, _) = connect(&setup.database, "item-b", Environment::Sandbox, "Savings").await;
    let error = setup
        .restore_accepting(&setup.backup, &[a])
        .await
        .unwrap_err();
    assert!(
        matches!(&error, RestoreError::LosesConnections { connections } if *connections == [b]),
        "{error}"
    );
    assert_eq!(
        setup
            .lost_connections(&setup.backup, None)
            .await
            .unwrap()
            .len(),
        2
    );
}

#[tokio::test]
async fn a_restore_that_loses_no_connection_needs_no_acceptance_and_ignores_one_given() {
    let setup = Setup::new().await;
    connect(&setup.database, "item-a", Environment::Sandbox, "Checking").await;
    let with_a = setup.back_up_now("with-a", 3);
    setup.restore(&with_a).await.unwrap();
    setup
        .restore_accepting(&with_a, &[ConnectionId(99)])
        .await
        .unwrap();
}

/// Removes the connection `connection` at the owner's command, as `bagang bank remove` does once Plaid removed its item.
async fn remove_connection(database: &Database, connection: ConnectionId, minute: i64) {
    assert!(
        database
            .remove_connection(connection, at(minute))
            .await
            .unwrap()
            .unwrap()
    );
}

#[tokio::test]
async fn a_connection_already_removed_is_not_lost_and_its_restore_needs_no_acceptance() {
    let setup = Setup::new().await;
    let (a, _) = connect(&setup.database, "item-a", Environment::Sandbox, "Checking").await;
    remove_connection(&setup.database, a, 3).await;
    assert_eq!(
        setup.lost_connections(&setup.backup, None).await.unwrap(),
        []
    );
    setup.restore(&setup.backup).await.unwrap();
}

#[tokio::test]
async fn only_a_connection_not_removed_is_lost_and_must_be_accepted() {
    let setup = Setup::new().await;
    let (a, _) = connect(&setup.database, "item-a", Environment::Sandbox, "Checking").await;
    let (b, b_account) = connect(&setup.database, "item-b", Environment::Sandbox, "Savings").await;
    remove_connection(&setup.database, a, 3).await;
    assert_eq!(
        setup.lost_connections(&setup.backup, None).await.unwrap(),
        [lost(b, b_account, "Savings")]
    );
    let error = setup.restore(&setup.backup).await.unwrap_err();
    assert!(
        matches!(&error, RestoreError::LosesConnections { connections } if *connections == [b]),
        "{error}"
    );
    setup.restore_accepting(&setup.backup, &[b]).await.unwrap();
}

/// Stores a cancelled connect that is not settled, whose link token is of `environment`.
fn cancelled_connect(setup: &Setup, environment: Environment) {
    Connection::open(setup.file())
        .unwrap()
        .execute(
            "INSERT INTO sign_in_sessions (kind, link_token, url, created_at, expires_at, state, ended_at)
             VALUES ('connect', ?1, 'https://hosted.plaid.example/link/sentinel', ?2, ?3, 'cancelled', ?2)",
            rusqlite::params![
                format!("link-{}-sentinel", environment.as_str()),
                at(1).as_millisecond(),
                at(30).as_millisecond()
            ],
        )
        .unwrap();
}

/// Stores a connection of the Sandbox still to be removed at Plaid.
fn connection_to_remove(setup: &Setup) {
    Connection::open(setup.file())
        .unwrap()
        .execute_batch("INSERT INTO connections_to_remove (access_token, environment) VALUES ('sentinel-token', 'sandbox')")
        .unwrap();
}

/// Checks that `error` refuses a backup of `backup` where `other` belongs, and names no secret.
fn assert_environments(error: &RestoreError, backup: Environment, other: Environment) {
    assert!(
        matches!(error, RestoreError::EnvironmentMismatch { backup: found, keys } if *found == backup && *keys == other),
        "{error}"
    );
    assert!(!error.to_string().contains("sentinel"), "{error}");
    // The message names every cause, as a cancelled sign-in alone can refuse a backup.
    assert!(
        error.to_string().contains("cancelled bank sign-in"),
        "{error}"
    );
}

#[tokio::test]
async fn with_no_keys_stored_a_backup_of_another_environment_than_what_the_restore_carries_is_refused()
 {
    let source = Setup::new().await;
    connect(
        &source.database,
        "item-a",
        Environment::Production,
        "Checking",
    )
    .await;
    let backup = source.back_up_now("production", 3);
    for carries in [connection_to_remove as fn(&Setup), |setup: &Setup| {
        cancelled_connect(setup, Environment::Sandbox);
    }] {
        let setup = Setup::new().await;
        carries(&setup);
        let refused = setup.restore(&backup).await.unwrap_err();
        assert_environments(&refused, Environment::Production, Environment::Sandbox);
        assert!(!setup.backups().exists());
        assert_eq!(keys(&setup.database).await.len(), 1);
    }
    let setup = Setup::new().await;
    connection_to_remove(&setup);
    let checked = setup.lost_connections(&backup, None).await.unwrap_err();
    assert_environments(&checked, Environment::Production, Environment::Sandbox);
}

#[tokio::test]
async fn a_backup_with_a_cancelled_connect_of_another_environment_is_refused_while_keys_are_stored()
{
    let source = Setup::new().await;
    cancelled_connect(&source, Environment::Production);
    let backup = source.back_up_now("cancelled", 3);
    let setup = Setup::new().await;
    let error = setup
        .restore_with(&backup, Environment::Sandbox, at(60))
        .await
        .unwrap_err();
    assert_environments(&error, Environment::Production, Environment::Sandbox);
    setup
        .restore_with(&backup, Environment::Production, at(60))
        .await
        .unwrap();
}

/// The minute at which Plaid no longer keeps the result of `cancelled_connect`: its address expires at minute 30, and the result is kept for six hours after that.
const KEPT: i64 = 30 + 6 * 60;

#[tokio::test]
async fn a_cancelled_connect_whose_result_plaid_no_longer_keeps_holds_back_no_backup() {
    let source = Setup::new().await;
    cancelled_connect(&source, Environment::Production);
    let backup = source.back_up_now("cancelled", 3);
    let setup = Setup::new().await;
    let error = setup
        .restore_with(&backup, Environment::Sandbox, at(KEPT - 1))
        .await
        .unwrap_err();
    assert_environments(&error, Environment::Production, Environment::Sandbox);
    // The check knows no time, so it leaves the cancelled connect to the restore.
    setup
        .lost_connections(&backup, Some(Environment::Sandbox))
        .await
        .unwrap();
    setup
        .restore_with(&backup, Environment::Sandbox, at(KEPT))
        .await
        .unwrap();
}

#[tokio::test]
async fn a_cancelled_connect_the_replaced_database_settled_holds_back_no_backup() {
    let source = Setup::new().await;
    cancelled_connect(&source, Environment::Production);
    let backup = source.back_up_now("cancelled", 3);
    let setup = Setup::new().await;
    cancelled_connect(&setup, Environment::Production);
    settle(&setup);
    setup
        .restore_with(&backup, Environment::Sandbox, at(60))
        .await
        .unwrap();
}

#[tokio::test]
async fn with_no_keys_stored_a_cancelled_connect_that_can_make_no_connection_holds_back_no_backup()
{
    let source = Setup::new().await;
    connect(
        &source.database,
        "item-a",
        Environment::Production,
        "Checking",
    )
    .await;
    let backup = source.back_up_now("production", 3);
    for (settled, minute) in [(true, 60), (false, KEPT)] {
        let setup = Setup::new().await;
        cancelled_connect(&setup, Environment::Sandbox);
        if settled {
            settle(&setup);
        }
        setup.lost_connections(&backup, None).await.unwrap();
        setup
            .database
            .restore(&backup, &setup.backups(), None, &[], at(minute))
            .await
            .unwrap();
    }
}

/// Settles the cancelled connects of `setup`, as the engine does once it knows what became of them.
fn settle(setup: &Setup) {
    Connection::open(setup.file())
        .unwrap()
        .execute("UPDATE sign_in_sessions SET settled = 1", [])
        .unwrap();
}

impl Setup {
    /// Restores `backup` at `now`, with keys of `environment` stored.
    async fn restore_with(
        &self,
        backup: &Path,
        environment: Environment,
        now: Timestamp,
    ) -> Result<super::Restored, RestoreError> {
        self.database
            .restore(backup, &self.backups(), Some(environment), &[], now)
            .await
    }
}

#[tokio::test]
async fn a_backup_made_before_the_connections_to_remove_is_refused_under_keys_of_another_environment()
 {
    let setup = Setup::new().await;
    let older = setup.dir.path().join("older.sqlite3");
    let before = upgrade::STEPS.partition_point(|step| step.version < 17);
    let Opened::Ready(database) = open_with(&older, &upgrade::STEPS[..before]).unwrap() else {
        panic!("a new database is never newer");
    };
    drop(database);
    testing::add_connection(&older, "item-a", "sentinel-access-token");
    let backup = back_up(&older, &setup.dir.path().join("older"), Kind::Daily, at(3)).unwrap();
    let error = setup
        .lost_connections(&backup, Some(Environment::Production))
        .await
        .unwrap_err();
    assert_environments(&error, Environment::Sandbox, Environment::Production);
}

/// How long a test below waits for work that is about to end, so work that never ends fails the test and does not hang it.
const TURN_LIMIT: Duration = Duration::from_secs(60);

/// A runtime with one thread for work that blocks, so that work runs in the order it was started.
fn one_blocking_thread() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .max_blocking_threads(1)
        .build()
        .unwrap()
}

/// Lets `work` run until it has to wait, and tells whether it had to.
async fn has_to_wait(work: &mut (impl Future + Unpin)) -> bool {
    tokio::time::timeout(Duration::ZERO, work).await.is_err()
}

#[test]
fn a_restore_keeps_its_turn_until_its_work_ends_when_its_caller_goes_away() {
    one_blocking_thread().block_on(async {
        let setup = Setup::new().await;
        create_key(&setup.database, "second", 2).await.unwrap();
        let maintenance = &setup.database.maintenance;
        let copying = || {
            names(setup.dir.path())
                .iter()
                .any(|name| name.contains(".tmp-"))
        };

        // With the thread busy, the restore gets its turn and its work cannot begin yet.
        let (busy, freed) = mpsc::channel::<()>();
        let blocked = tokio::task::spawn_blocking(move || freed.recv());
        let mut restore = Box::pin(setup.restore(&setup.backup));
        assert!(has_to_wait(&mut restore).await);
        drop(restore);
        assert!(
            maintenance.try_lock().is_err(),
            "a restore that has not begun still has its turn"
        );

        // A restore waits for the reads that run before it replaces the file, so this one stops it after it made its copy.
        let (reading, ended) = mpsc::channel::<()>();
        let read = setup.database.read(move |_| ended.recv());
        drop(busy);
        assert!(blocked.await.unwrap().is_err());
        let started = Instant::now();
        while !copying() {
            assert!(started.elapsed() < TURN_LIMIT, "the restore never began");
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        assert!(
            maintenance.try_lock().is_err(),
            "a restore in the middle of its work still has its turn"
        );

        drop(reading);
        assert!(read.await.unwrap().is_err());
        let turn = tokio::time::timeout(TURN_LIMIT, maintenance.lock()).await;
        assert!(turn.is_ok(), "the turn is free once the work has ended");
        assert!(!copying(), "the turn is free only once the work has ended");
        let removed: Vec<_> = keys(&setup.database)
            .await
            .into_iter()
            .map(|key| key.removed_at)
            .collect();
        assert_eq!(removed, [None, Some(at(60))], "the backup is restored");
    });
}

#[test]
fn a_check_a_backup_and_a_restore_that_wait_run_normally_once_their_turn_comes() {
    one_blocking_thread().block_on(async {
        let setup = Setup::new().await;
        let folder = setup.backups();
        let before = names(setup.dir.path());
        let running = setup.database.maintenance.lock().await;
        let mut check = Box::pin(setup.lost_connections(&setup.backup, None));
        let mut backup = Box::pin(setup.database.backup(&folder, at(1)));
        let mut restore = Box::pin(setup.restore(&setup.backup));
        assert!(has_to_wait(&mut check).await);
        assert!(has_to_wait(&mut backup).await);
        assert!(has_to_wait(&mut restore).await);

        // Work that began without its turn is on the one thread before this, so it has ended when this ends.
        let after = tokio::task::spawn_blocking(|| ());
        let ended = tokio::time::timeout(TURN_LIMIT, after).await;
        assert!(ended.is_ok(), "work that waits holds the thread");
        assert!(has_to_wait(&mut check).await, "a check took no turn");
        assert!(has_to_wait(&mut backup).await, "a backup took no turn");
        assert!(has_to_wait(&mut restore).await, "a restore took no turn");
        assert_eq!(names(setup.dir.path()), before, "work took no turn");

        // Turns come in the order they were asked for.
        drop(running);
        assert_eq!(check.await.unwrap(), []);
        assert!(backup.await.unwrap().starts_with(&folder));
        let restored = restore.await.unwrap().before_restore;
        assert!(!restored.in_data_folder);
        assert_eq!(names(&folder).len(), 2, "one backup each");
    });
}
