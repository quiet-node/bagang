//! A backup, the check before a restore, and a restore on a disk that is full (issue #392).
//!
//! The tests that fill a disk mount a small one of their own (`SmallDisk`), which they do only on GitHub's Linux machine. All but one leave a little more room at each step until the command succeeds. That reaches the writes by SQLite and the check of the free space before the backup is copied; `tests/engine/disk_full.rs` fills the disk at each of the other writes.

use super::backup::{Kind, back_up};
use super::connection::{self, Role};
use super::testing::{StoredBatch, batches, entry_values, key_hashes, marked_folder};
use super::{
    Actor, DATABASE_FILE, Database, KeyKind, Mode, NewBatch, Opened, Operation, StorageError, open,
    upgrade,
};
use crate::ops::OpError;
use crate::testing::SmallDisk;
use jiff::Timestamp;
use std::collections::BTreeMap;
use std::fs;
use std::io::ErrorKind;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

/// How much more room each step leaves: one block of the small disk.
const STEP: usize = 4096;

fn now() -> Timestamp {
    Timestamp::from_millisecond(1_765_000_000_000).unwrap()
}

fn ready(path: &Path) -> Arc<Database> {
    match open(path).unwrap() {
        Opened::Ready(database) => Arc::new(database),
        Opened::Newer(newer) => panic!("{newer}"),
    }
}

/// Closes every connection, so the files can be removed and take no more room.
fn close(database: &Database) {
    database.readers.stop().unwrap();
    database.writer.stop().unwrap();
}

async fn create_keys(database: &Database, name: &'static str, count: u32) {
    let batch = NewBatch {
        actor: Actor::Owner,
        operation: Operation::CreateKey,
        now: now(),
    };
    database
        .write(batch, Mode::Save, move |journal| {
            (0..count).try_for_each(|number| {
                let mut hash = [0; 32];
                hash[..4].copy_from_slice(&number.to_be_bytes());
                hash[4] = name.as_bytes()[0];
                journal
                    .create_key(&format!("{name} {number}"), KeyKind::Full, &hash)
                    .map(drop)
            })
        })
        .await
        .unwrap()
        .unwrap();
}

/// The files each step starts from: a database whose newest changes are still in its write-ahead file, as a running server leaves it, and a backup made before those changes.
struct Start {
    database: Vec<u8>,
    write_ahead: Vec<u8>,
    backup: Vec<u8>,
}

impl Start {
    async fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(DATABASE_FILE);
        let database = ready(&file);
        create_keys(&database, "first", 1).await;
        let backup = back_up(&file, &dir.path().join("backups"), Kind::Daily, now()).unwrap();
        create_keys(&database, "later", 300).await;
        let start = Self {
            database: fs::read(&file).unwrap(),
            write_ahead: fs::read(dir.path().join(format!("{DATABASE_FILE}-wal"))).unwrap(),
            backup: fs::read(backup).unwrap(),
        };
        close(&database);
        start
    }

    /// The same files after the server stopped, which moves the changes in the write-ahead file into the database.
    fn stopped(self) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(DATABASE_FILE);
        let write_ahead = dir.path().join(format!("{DATABASE_FILE}-wal"));
        fs::write(&file, &self.database).unwrap();
        fs::write(&write_ahead, &self.write_ahead).unwrap();
        close(&ready(&file));
        assert!(!write_ahead.exists());
        Self {
            database: fs::read(&file).unwrap(),
            write_ahead: Vec::new(),
            backup: self.backup,
        }
    }
}

#[derive(Clone, Copy)]
enum Run {
    Backup,
    Check,
    Restore,
}

/// Where a command runs: its data folder, its backups folder, the backup it restores, and the folder that a refusal names.
struct Place {
    data: PathBuf,
    backups: PathBuf,
    backup: PathBuf,
    full: PathBuf,
}

/// A backup made earlier, which no refused command may touch.
const EARLIER: &str = "bagang-backup-20240101T000000.000Z.db";

/// Every file in `folder`, sorted, or none when it does not exist.
fn names(folder: &Path) -> Vec<String> {
    let Ok(entries) = fs::read_dir(folder) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

/// What the owner would lose: every batch, journal value and key of the database, the files of both folders, and the earlier backup in each.
#[derive(Debug, PartialEq, Eq)]
struct Held {
    batches: Vec<StoredBatch>,
    values: Vec<Option<String>>,
    keys: Vec<Vec<u8>>,
    files: [Vec<String>; 2],
    earlier: [Option<Vec<u8>>; 2],
}

impl Place {
    fn file(&self) -> PathBuf {
        self.data.join(DATABASE_FILE)
    }

    fn held(&self) -> Held {
        let file = self.file();
        Held {
            batches: batches(&file),
            values: entry_values(&file),
            keys: key_hashes(&file),
            files: [&self.data, &self.backups].map(|folder| names(folder)),
            earlier: [&self.data, &self.backups].map(|folder| fs::read(folder.join(EARLIER)).ok()),
        }
    }

    /// Runs the command. A failure is the answer of its operation, and the text of the error behind it, which tells which write failed.
    async fn run(&self, run: Run, database: &Arc<Database>) -> Result<(), (OpError, String)> {
        match run {
            Run::Backup => database
                .backup(&self.backups, now())
                .await
                .map(drop)
                .map_err(|error| (format!("{error:?}"), OpError::from(error))),
            Run::Check => database
                .lost_connections(&self.backup, None)
                .await
                .map(drop)
                .map_err(|error| (format!("{error:?}"), OpError::from(error))),
            Run::Restore => database
                .restore(&self.backup, &self.backups, None, &[], now())
                .await
                .map(drop)
                .map_err(|error| (format!("{error:?}"), OpError::from(error))),
        }
        .map_err(|(text, answer)| (answer, text))
    }

    /// Puts the files of `start` in place, with an earlier backup in each folder that can hold one.
    fn lay(&self, start: &Start) {
        for folder in [&self.backups, &self.data] {
            if folder.exists() {
                fs::remove_dir_all(folder).unwrap();
            }
        }
        for folder in [&self.data, &self.backups] {
            if folder.parent().unwrap().exists() {
                fs::create_dir(folder).unwrap();
                fs::write(folder.join(EARLIER), "an earlier backup").unwrap();
            }
        }
        fs::write(self.file(), &start.database).unwrap();
        fs::write(
            self.data.join(format!("{DATABASE_FILE}-wal")),
            &start.write_ahead,
        )
        .unwrap();
    }

    /// Runs the command from `start` with `least` bytes free on `disk`, then with one block more at a time until it succeeds. Each refusal must be a full disk, name the full folder, and leave everything as it was, and the command must succeed once there is room. Each entry of `expected` names one write by the start of its error and a text in it, and at least one refusal must have both, so that write was the one refused.
    async fn fill(
        &self,
        disk: &SmallDisk,
        start: &Start,
        run: Run,
        least: u64,
        expected: &[(&str, &str)],
    ) {
        // For each code and error: how many steps it refused, with the first and the last room it was seen at.
        let mut refused: BTreeMap<(&str, String), (u32, u64, u64)> = BTreeMap::new();
        let mut wrong = Vec::new();
        for free in (least..).step_by(STEP) {
            disk.clear();
            self.lay(start);
            let database = ready(&self.file());
            let before = self.held();
            disk.leave(free);
            let Err((answer, error)) = self.run(run, &database).await else {
                close(&database);
                break;
            };
            let named = format!(" {},", self.full.display());
            if answer.code() != "disk_full" || !answer.to_string().contains(&named) {
                wrong.push(format!("{free} bytes free: {answer}: {error}"));
            }
            let after = self.held();
            if after != before {
                wrong.push(format!(
                    "{free} bytes free: {:?} became {:?}: {error}",
                    before.files, after.files
                ));
            }
            let read = database.read(|reader| reader.keys(None, 1));
            let read = tokio::time::timeout(Duration::from_secs(10), read).await;
            assert!(
                matches!(read, Ok(Ok(Ok(_)))),
                "{free} bytes free: the database does not answer: {error}"
            );
            let seen = refused
                .entry((answer.code(), error))
                .or_insert((0, free, free));
            seen.0 += 1;
            seen.2 = free;
            if seen.0 == 1 {
                disk.clear();
                self.run(run, &database).await.unwrap();
            }
            close(&database);
        }
        for ((code, error), (steps, first, last)) in &refused {
            println!("{code}: {steps} steps from {first} to {last} bytes free: {error}");
        }
        assert!(
            wrong.is_empty(),
            "{} wrong, the first and the last: {:#?} {:#?}",
            wrong.len(),
            wrong.first(),
            wrong.last()
        );
        for (start, text) in expected {
            assert!(
                refused
                    .keys()
                    .any(|(_, error)| error.starts_with(start) && error.contains(text)),
                "no step refused the write {start:?} with {text:?}"
            );
        }
    }
}

/// The start of the error of a write that is not one of the backup a restore makes first.
const OWN: &str = "DiskFull";

/// The start of the error of the backup a restore makes first.
const FIRST_BACKUP: &str = "Backup(DiskFull";

/// The text of a refusal by the check of the free space before the backup is copied.
const NO_ROOM: &str = "no room";

/// The text of a write by SQLite that found the disk full.
const SQLITE_FULL: &str = "database or disk is full";

#[tokio::test]
async fn a_backup_on_a_full_disk_says_so() {
    let Some(disk) = SmallDisk::mount(16) else {
        return;
    };
    let data = disk.path().join("data");
    let place = Place {
        backups: data.join("backups"),
        backup: PathBuf::new(),
        full: data.join("backups"),
        data,
    };
    let start = Start::new().await;
    place
        .fill(&disk, &start, Run::Backup, 0, &[(OWN, SQLITE_FULL)])
        .await;
}

#[tokio::test]
async fn the_check_before_a_restore_on_a_full_disk_says_so() {
    let Some(disk) = SmallDisk::mount(16) else {
        return;
    };
    let start = Start::new().await;
    let elsewhere = tempfile::tempdir().unwrap();
    let place = Place {
        data: disk.path().join("data"),
        backups: elsewhere.path().join("backups"),
        backup: elsewhere.path().join("restored.db"),
        full: disk.path().join("data"),
    };
    fs::write(&place.backup, &start.backup).unwrap();
    place
        .fill(&disk, &start, Run::Check, 0, &[(OWN, NO_ROOM)])
        .await;
}

/// A restore whose data folder is on `disk`. Its backups folder cannot be reached, so the backup made first goes to the data folder too, which is then the full one.
fn restore_on(disk: &SmallDisk, elsewhere: &Path, start: &Start) -> Place {
    let place = Place {
        data: disk.path().join("data"),
        backups: elsewhere.join("missing/backups"),
        backup: elsewhere.join("restored.db"),
        full: disk.path().join("data"),
    };
    fs::write(&place.backup, &start.backup).unwrap();
    place
}

#[tokio::test]
async fn a_restore_on_a_full_data_disk_says_so() {
    let Some(disk) = SmallDisk::mount(16) else {
        return;
    };
    let start = Start::new().await;
    let elsewhere = tempfile::tempdir().unwrap();
    let place = restore_on(&disk, elsewhere.path(), &start);
    let expected = [(OWN, NO_ROOM), (OWN, SQLITE_FULL)];
    place.fill(&disk, &start, Run::Restore, 0, &expected).await;
}

#[tokio::test]
async fn a_restore_whose_upgrade_of_the_copy_fills_the_disk_says_so() {
    let Some(disk) = SmallDisk::mount(16) else {
        return;
    };
    let elsewhere = tempfile::tempdir().unwrap();
    let older = elsewhere.path().join("older.db");
    // The upgrade ends every duplicate mark and writes a journal entry for each. The check before the copy asks for room for the copy and for the size of the current database on top, and for this many marks the upgrade needs more than that on top of the copy.
    marked_folder(&older)
        .execute_batch(
            "WITH RECURSIVE marks (n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM marks WHERE n < 10000)
             INSERT INTO transactions (account_id, amount, posted_date, description, state, duplicate_of_id)
             SELECT 1, 100, '2026-12-03', 'C', 'posted', 1 FROM marks",
        )
        .unwrap();
    let backup = back_up(&older, &elsewhere.path().join("older"), Kind::Daily, now()).unwrap();
    let start = Start {
        backup: fs::read(backup).unwrap(),
        ..Start::new().await.stopped()
    };
    let place = restore_on(&disk, elsewhere.path(), &start);
    place.lay(&start);
    let database = ready(&place.file());
    let before = place.held();
    disk.leave((start.backup.len() + start.database.len()) as u64);
    let (answer, error) = place.run(Run::Restore, &database).await.unwrap_err();
    assert_eq!(answer.code(), "disk_full", "{error}");
    assert!(
        error.starts_with(OWN) && error.contains(SQLITE_FULL),
        "{error}"
    );
    assert_eq!(place.held(), before);

    // The restore's own steps by hand in the same room: the copy fits and opens, and its upgrade is the write that is refused.
    close(&database);
    let copy = place.data.join("copy.db");
    fs::write(&copy, &start.backup).unwrap();
    let mut conn = connection::open(&copy, Role::Writer).unwrap();
    let refused = upgrade::run(&mut conn, upgrade::STEPS).unwrap_err();
    assert!(refused.is_disk_full(), "{refused:?}");
    drop(conn);
    fs::remove_file(&copy).unwrap();

    disk.clear();
    let database = ready(&place.file());
    place.run(Run::Restore, &database).await.unwrap();
    close(&database);
}

#[tokio::test]
async fn the_backup_a_restore_makes_first_says_so_on_a_full_data_disk() {
    let Some(disk) = SmallDisk::mount(16) else {
        return;
    };
    // No write-ahead file is left to move into the database, which would need more room than this backup and then give it back.
    let start = Start::new().await.stopped();
    let elsewhere = tempfile::tempdir().unwrap();
    let place = restore_on(&disk, elsewhere.path(), &start);
    // One step before the check of the free space lets the copy through. It leaves room for this backup, and the keys carried over to the copy then take some of it.
    let least = (start.backup.len() + start.database.len() - STEP) as u64;
    let expected = [(OWN, NO_ROOM), (FIRST_BACKUP, SQLITE_FULL)];
    place
        .fill(&disk, &start, Run::Restore, least, &expected)
        .await;
}

#[tokio::test]
async fn a_restore_with_a_full_backups_disk_names_the_backups_folder() {
    // The data folder has a small disk of its own, which never fills up and answers faster than the machine's disk.
    let (Some(disk), Some(elsewhere)) = (SmallDisk::mount(16), SmallDisk::mount(16)) else {
        return;
    };
    let start = Start::new().await;
    let place = Place {
        data: elsewhere.path().join("data"),
        backups: disk.path().join("backups"),
        backup: elsewhere.path().join("restored.db"),
        full: disk.path().join("backups"),
    };
    fs::write(&place.backup, &start.backup).unwrap();
    place
        .fill(
            &disk,
            &start,
            Run::Restore,
            0,
            &[(FIRST_BACKUP, SQLITE_FULL)],
        )
        .await;
}

#[test]
#[cfg(target_os = "linux")]
fn a_write_that_the_system_refuses_for_want_of_room_is_a_full_disk() {
    use std::io::Write;
    // Every write to this device fails as one to a full disk does.
    let mut device = fs::OpenOptions::new()
        .write(true)
        .open("/dev/full")
        .unwrap();
    let error = device.write_all(b"a copy").unwrap_err();
    let error = StorageError::Internal(Box::new(error));
    assert!(error.is_disk_full(), "{error:?}");
}

#[test]
fn a_write_that_sqlite_refuses_for_want_of_room_is_a_full_disk() {
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    conn.execute_batch("CREATE TABLE t (x BLOB); PRAGMA max_page_count = 2;")
        .unwrap();
    let error = conn
        .execute("INSERT INTO t VALUES (zeroblob(100000))", [])
        .unwrap_err();
    let error = StorageError::from(error);
    assert!(error.is_disk_full(), "{error:?}");
}

#[test]
fn a_failure_with_another_cause_is_not_a_full_disk() {
    for kind in [
        ErrorKind::FileTooLarge,
        ErrorKind::QuotaExceeded,
        ErrorKind::PermissionDenied,
        ErrorKind::ReadOnlyFilesystem,
    ] {
        let error = StorageError::Internal(Box::new(std::io::Error::from(kind)));
        assert!(!error.is_disk_full(), "{error:?}");
    }
    let refused = rusqlite::Connection::open_in_memory()
        .unwrap()
        .execute_batch("not a statement")
        .unwrap_err();
    assert!(!StorageError::from(refused).is_disk_full());
    assert!(!StorageError::KeyNameTaken.is_disk_full());
}

#[tokio::test]
async fn a_backups_folder_without_permission_is_refused_as_one_that_cannot_be_reached() {
    let dir = tempfile::tempdir().unwrap();
    let database = ready(&dir.path().join(DATABASE_FILE));
    let backups = dir.path().join("backups");
    fs::create_dir(&backups).unwrap();
    fs::set_permissions(&backups, fs::Permissions::from_mode(0o500)).unwrap();
    let error = database.backup(&backups, now()).await.unwrap_err();
    assert_eq!(OpError::from(error).code(), "backups_unreachable");
}
