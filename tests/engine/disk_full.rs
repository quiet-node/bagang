//! A backup, the check before a restore, and a restore, with the disk full at one chosen write (issue #392). `nospace.c` makes that write fail in the server these tests start. The tests that fill a real disk are in `src/storage/disk_full_tests.rs`.

use crate::common::{
    Folders, Response, Server, VERSION, create_key, logs, newest_schema_version, owner, point_at,
    set_mode, status, stdout, wait_until,
};
use rusqlite::types::Value;
use rusqlite::{Connection, OpenFlags};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Debug;
use std::fs;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

/// The one write that finds the disk full: the call and the pattern of its path.
type Fault = (&'static str, &'static str);

/// The library made of `nospace.c`, and the file that turns it on, in a folder of their own.
struct Disk {
    folder: tempfile::TempDir,
}

impl Disk {
    fn new() -> Self {
        let folder = tempfile::tempdir().unwrap();
        let built = Command::new("cc")
            .args(["-shared", "-fPIC", "-Wall", "-Wextra", "-Werror", "-o"])
            .arg(folder.path().join("nospace.so"))
            .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/engine/nospace.c"))
            .output()
            .unwrap();
        assert!(built.status.success(), "{built:?}");
        Self { folder }
    }

    fn switch(&self) -> PathBuf {
        self.folder.path().join("on")
    }

    /// A `bagang serve` whose write `fault` can find the disk full.
    fn serve(&self, folders: &Folders, (call, path): Fault) -> Command {
        let mut serve = folders.command(&["serve"]);
        serve
            .env("LD_PRELOAD", self.folder.path().join("nospace.so"))
            .env("NOSPACE_ON", self.switch())
            .env("NOSPACE_CALL", call)
            .env("NOSPACE_PATH", path);
        serve
    }

    fn fill(&self) {
        fs::write(self.switch(), "").unwrap();
    }

    /// Gives the room back, and checks that the write was refused meanwhile.
    fn free(&self) {
        let refused = fs::read_to_string(self.switch()).unwrap();
        fs::remove_file(self.switch()).unwrap();
        assert!(!refused.is_empty(), "the chosen write never came");
    }
}

/// What the owner would lose: every row of every table that holds the owner's records, and every backup by its path.
struct Held {
    rows: BTreeMap<String, Vec<Vec<Value>>>,
    backups: BTreeMap<PathBuf, Vec<u8>>,
}

fn held(folders: &Folders) -> Held {
    let conn = Connection::open_with_flags(
        folders.data.join("bagang.db"),
        OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    let tables: Vec<String> = conn
        // Two kinds of table are left out, as neither holds a record of the owner and both change when a backup or restore is refused: the engine records each run of a job in `scheduled_jobs`, a failed backup too, and SQLite renews its statistics in the `sqlite_*` tables when the database is opened again.
        .prepare(
            "SELECT name FROM sqlite_schema
             WHERE type = 'table' AND name <> 'scheduled_jobs' AND name NOT GLOB 'sqlite_*'",
        )
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    let rows = tables.into_iter().map(|table| {
        let mut all = conn.prepare(&format!("SELECT * FROM {table}")).unwrap();
        let columns = all.column_count();
        let rows = all
            .query_map([], |row| (0..columns).map(|at| row.get(at)).collect())
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        (table, rows)
    });
    // A partial copy has the name of a backup or of the database with more after it, so it is one of these files too.
    let backups = [folders.data.clone(), folders.data.join("backups")]
        .iter()
        .filter_map(|folder| fs::read_dir(folder).ok())
        .flatten()
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            let name = path.file_name().unwrap().to_str().unwrap();
            name.starts_with("bagang")
                && !["bagang.db", "bagang.db-wal", "bagang.db-shm"].contains(&name)
        })
        .map(|path| (path.clone(), fs::read(path).unwrap()))
        .collect();
    Held {
        rows: rows.collect(),
        backups,
    }
}

/// Checks that `after` holds what `before` held, and names each table or backup that changed.
#[track_caller]
fn assert_same<K: Ord + Debug, V: PartialEq>(after: &BTreeMap<K, V>, before: &BTreeMap<K, V>) {
    let changed: BTreeSet<&K> = after
        .keys()
        .chain(before.keys())
        .filter(|key| after.get(key) != before.get(key))
        .collect();
    assert!(changed.is_empty(), "changed: {changed:?}");
}

/// The names of the backups that three earlier restores made, as many as are kept.
const EARLIER: [&str; 3] = [
    "bagang-before-restore-20240101T000000.000Z.db",
    "bagang-before-restore-20240102T000000.000Z.db",
    "bagang-before-restore-20240103T000000.000Z.db",
];

/// A server with an earlier daily backup, the backups three earlier restores made, a backup to restore outside its folders, and three keys created since, which only the write-ahead file of the database holds.
struct Setup {
    disk: Disk,
    folders: Folders,
    server: Server,
    backup: PathBuf,
}

impl Setup {
    fn new(fault: Fault) -> Self {
        Self::with(|disk, folders| disk.serve(folders, fault))
    }

    fn with(serve: impl Fn(&Disk, &Folders) -> Command) -> Self {
        let (disk, folders) = (Disk::new(), Folders::new());
        let server = Server::spawn(serve(&disk, &folders));
        point_at(&folders, &server);
        // The scheduler records its backup in the database, so it must be done before the rows are compared.
        assert!(wait_until(
            || status(&folders)["backups"]["last_backup_at"].is_string()
        ));
        let made = ask(&folders, "backup", "{}");
        let made: serde_json::Value = serde_json::from_str(&made.body).unwrap();
        let backup = folders.home.path().join("restored.db");
        fs::copy(made["data"]["file"].as_str().unwrap(), &backup).unwrap();
        for name in EARLIER {
            fs::write(folders.data.join("backups").join(name), name).unwrap();
        }
        for name in ["first", "second", "third"] {
            create_key(&folders, name, "full");
        }
        Self {
            disk,
            folders,
            server,
            backup,
        }
    }

    /// The request of a command that takes a backup.
    fn file(&self) -> String {
        serde_json::json!({ "file": self.backup }).to_string()
    }

    /// Another program that reads the database as it is now, so the changes made after this call cannot all be moved out of the write-ahead file while it reads.
    fn reader(&self) -> Connection {
        let conn = Connection::open_with_flags(
            self.folders.data.join("bagang.db"),
            OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .unwrap();
        conn.execute_batch("BEGIN; SELECT * FROM batches;").unwrap();
        create_key(&self.folders, "fourth", "full");
        conn
    }

    /// Checks that the server answers a read and saves a change.
    fn assert_serves(&self) {
        let listed = self.folders.run(&["key", "list"]);
        assert!(stdout(&listed).contains("third"), "{listed:?}");
        create_key(&self.folders, "after", "full");
    }
}

/// The text of a request over the owner socket.
fn request(operation: &str, body: &str) -> String {
    format!(
        "POST /owner/{operation} HTTP/1.1\r\nBagang-Version: {VERSION}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

/// Asks the engine itself, as the command-line tool checks a backup before it asks for the restore.
fn ask(folders: &Folders, operation: &str, body: &str) -> Response {
    owner(&folders.socket(), &request(operation, body))
}

/// Checks that `answer` names `folder` as the full one and says what to do.
fn assert_disk_full(answer: &Response, folder: &Path) {
    let error: serde_json::Value = serde_json::from_str(&answer.body).unwrap();
    let error = &error["error"];
    assert_eq!(
        (answer.status, error["code"].as_str()),
        (507, Some("disk_full")),
        "{answer:?}"
    );
    let named = format!(" {},", folder.display());
    assert!(
        error["message"].as_str().unwrap().contains(&named),
        "{answer:?}"
    );
    assert!(
        error["hint"].as_str().unwrap().contains("free space"),
        "{answer:?}"
    );
}

/// Runs `operation` with the disk full at the write `fault`, which is in the backups folder or else in the data folder. It must be refused, change nothing, and leave a server that serves on, and it must go through once there is room.
fn refuses(operation: &str, fault: Fault) {
    let setup = Setup::new(fault);
    let (data, backups) = (&setup.folders.data, setup.folders.data.join("backups"));
    let full = if fault.1.contains("/backups") {
        &backups
    } else {
        data
    };
    if fault.0 == "mkdir" {
        fs::remove_dir_all(&backups).unwrap();
    }
    let body = if operation == "backup" {
        "{}".to_owned()
    } else {
        setup.file()
    };
    let before = held(&setup.folders);

    setup.disk.fill();
    let answer = ask(&setup.folders, operation, &body);
    assert_disk_full(&answer, full);
    let logged = logs(&setup.folders);
    assert!(
        logged.lines().any(|line| {
            line.contains("the disk is full")
                && (line.contains("No space left on device")
                    || line.contains("database or disk is full"))
        }),
        "the log gives the reason: {logged}"
    );
    let after = held(&setup.folders);
    assert_same(&after.rows, &before.rows);
    assert_same(&after.backups, &before.backups);
    setup.assert_serves();
    setup.disk.free();

    let answer = ask(&setup.folders, operation, &body);
    assert_eq!(answer.status, 200, "{answer:?}");
    if operation == "restore" {
        let kept = held(&setup.folders).backups;
        let kept = kept.keys().filter(|path| is_before_restore(path)).count();
        // An emptied folder holds only the backup of this restore.
        assert_eq!(kept, if fault.0 == "mkdir" { 1 } else { EARLIER.len() });
    }
}

fn is_before_restore(path: &Path) -> bool {
    let name = path.file_name().unwrap().to_str().unwrap();
    name.starts_with("bagang-before-restore-") && !name.contains(".tmp-")
}

/// The rename that puts the restored database in place.
const RESTORED: Fault = ("rename", "*/data/bagang.db");

#[test]
fn a_backup_says_the_disk_is_full_when_its_folder_cannot_be_created() {
    refuses("backup", ("mkdir", "*/data/backups"));
}

#[test]
fn a_backup_says_the_disk_is_full_when_its_copy_cannot_be_created() {
    refuses("backup", ("create", "*/backups/bagang-backup-*.tmp-*"));
}

#[test]
fn a_backup_says_the_disk_is_full_when_its_copy_cannot_be_written() {
    refuses("backup", ("write", "*/backups/bagang-backup-*.tmp-*"));
}

#[test]
fn a_backup_says_the_disk_is_full_when_its_copy_cannot_be_synced() {
    refuses("backup", ("sync", "*/backups/bagang-backup-*.tmp-*"));
}

#[test]
fn a_backup_says_the_disk_is_full_when_its_copy_cannot_be_renamed() {
    refuses("backup", ("rename", "*/backups/bagang-backup-*.db"));
}

#[test]
fn a_backup_says_the_disk_is_full_when_its_folder_cannot_be_synced() {
    refuses("backup", ("sync", "*/data/backups"));
}

#[test]
fn a_backup_that_cannot_be_removed_after_its_folder_cannot_be_synced_is_named() {
    let setup = Setup::with(|disk, folders| {
        let mut serve = disk.serve(folders, ("sync", "*/data/backups"));
        serve.env("NOSPACE_KEEP", "*/backups/bagang-backup-*.db");
        serve
    });
    let before = held(&setup.folders);
    setup.disk.fill();
    let answer = ask(&setup.folders, "backup", "{}");
    assert_disk_full(&answer, &setup.folders.data.join("backups"));
    let after = held(&setup.folders);
    assert_same(&after.rows, &before.rows);
    let made: Vec<&PathBuf> = after
        .backups
        .keys()
        .filter(|path| !before.backups.contains_key(*path))
        .collect();
    let [made] = made[..] else {
        panic!("one new backup stays: {made:?}");
    };
    let stays = format!("the backup it made stays: {}", made.display());
    assert!(answer.body.contains(&stays), "{answer:?}");
    let logged = logs(&setup.folders);
    assert!(logged.contains("could not be removed"), "{logged}");
    setup.disk.free();
}

#[test]
fn the_check_before_a_restore_says_the_disk_is_full_when_its_copy_cannot_be_created() {
    refuses("check_restore", ("create", "*/data/bagang.db.tmp-*"));
}

#[test]
fn the_check_before_a_restore_says_the_disk_is_full_when_its_copy_cannot_be_written() {
    refuses("check_restore", ("write", "*/data/bagang.db.tmp-*"));
}

#[test]
fn a_restore_says_the_disk_is_full_when_its_copy_cannot_be_created() {
    refuses("restore", ("create", "*/data/bagang.db.tmp-*"));
}

#[test]
fn a_restore_says_the_disk_is_full_when_its_copy_cannot_be_written() {
    refuses("restore", ("write", "*/data/bagang.db.tmp-*"));
}

#[test]
fn a_restore_says_the_disk_is_full_when_its_copy_cannot_be_prepared() {
    refuses("restore", ("write", "*/data/bagang.db.tmp-*-wal"));
}

#[test]
fn a_restore_says_the_disk_is_full_when_its_copy_cannot_be_synced() {
    refuses("restore", ("sync", "*/data/bagang.db.tmp-*"));
}

#[test]
fn a_restore_says_the_disk_is_full_when_its_copy_cannot_be_put_in_place() {
    refuses("restore", RESTORED);
}

#[test]
fn a_restore_says_the_disk_is_full_when_the_folder_of_its_first_backup_cannot_be_created() {
    refuses("restore", ("mkdir", "*/data/backups"));
}

#[test]
fn a_restore_says_the_disk_is_full_when_its_first_backup_cannot_be_created() {
    refuses(
        "restore",
        ("create", "*/backups/bagang-before-restore-*.tmp-*"),
    );
}

#[test]
fn a_restore_says_the_disk_is_full_when_its_first_backup_cannot_be_written() {
    refuses(
        "restore",
        ("write", "*/backups/bagang-before-restore-*.tmp-*"),
    );
}

#[test]
fn a_restore_says_the_disk_is_full_when_its_first_backup_cannot_be_synced() {
    refuses(
        "restore",
        ("sync", "*/backups/bagang-before-restore-*.tmp-*"),
    );
}

#[test]
fn a_restore_says_the_disk_is_full_when_its_first_backup_cannot_be_renamed() {
    refuses(
        "restore",
        ("rename", "*/backups/bagang-before-restore-*.db"),
    );
}

#[test]
fn a_restore_says_the_disk_is_full_when_the_folder_of_its_first_backup_cannot_be_synced() {
    refuses("restore", ("sync", "*/data/backups"));
}

#[test]
fn restores_stopped_by_a_full_disk_take_no_place_among_the_backups_kept() {
    let setup = Setup::new(RESTORED);
    let before = held(&setup.folders);
    setup.disk.fill();
    for _ in 0..EARLIER.len() {
        let answer = ask(&setup.folders, "restore", &setup.file());
        assert_disk_full(&answer, &setup.folders.data);
        assert_same(&held(&setup.folders).backups, &before.backups);
    }
    setup.disk.free();

    let answer = ask(&setup.folders, "restore", &setup.file());
    assert_eq!(answer.status, 200, "{answer:?}");
    let kept: Vec<PathBuf> = held(&setup.folders)
        .backups
        .into_keys()
        .filter(|path| is_before_restore(path))
        .collect();
    let earlier = EARLIER.map(|name| setup.folders.data.join("backups").join(name));
    assert_eq!(kept.len(), EARLIER.len());
    assert_eq!(kept[..2], earlier[1..], "the newest earlier ones are kept");
}

#[test]
fn a_restore_says_the_disk_is_full_when_the_write_ahead_file_cannot_be_moved_into_the_database() {
    refuses("restore", ("write", "*/data/bagang.db"));
}

/// How long another program goes on reading after a restore began: long enough for the server to close its connections while it reads.
const READS_ON: Duration = Duration::from_secs(2);

#[test]
fn a_restore_refused_at_its_last_step_keeps_the_changes_in_the_write_ahead_file() {
    let setup = Setup::new(RESTORED);
    let reader = setup.reader();
    let before = held(&setup.folders);
    setup.disk.fill();
    let reading = std::thread::spawn(move || {
        std::thread::sleep(READS_ON);
        drop(reader);
    });
    let answer = ask(&setup.folders, "restore", &setup.file());
    reading.join().unwrap();
    assert_same(&held(&setup.folders).rows, &before.rows);
    assert_disk_full(&answer, &setup.folders.data);
    setup.assert_serves();
    setup.disk.free();
}

#[test]
fn a_restore_ended_at_its_last_step_keeps_the_changes_in_the_write_ahead_file() {
    let setup = Setup::with(|disk, folders| {
        let mut serve = disk.serve(folders, RESTORED);
        serve.env("NOSPACE_KILL", "1");
        serve
    });
    let reader = setup.reader();
    let before = held(&setup.folders);
    setup.disk.fill();
    let reading = std::thread::spawn(move || {
        std::thread::sleep(READS_ON);
        drop(reader);
    });
    let mut asked = UnixStream::connect(setup.folders.socket()).unwrap();
    asked
        .write_all(request("restore", &setup.file()).as_bytes())
        .unwrap();
    // The server ends without an answer.
    let _ = asked.read_to_end(&mut Vec::new());
    reading.join().unwrap();
    let Setup {
        disk,
        folders,
        server,
        ..
    } = setup;
    assert_eq!(server.stop().signal(), Some(9));
    disk.free();

    let _server = Server::start(&folders);
    assert_same(&held(&folders).rows, &before.rows);
}

#[test]
fn a_restore_is_refused_while_another_program_holds_changes_in_the_write_ahead_file() {
    let setup = Setup::with(|_, folders| folders.command(&["serve"]));
    let reader = setup.reader();
    let before = held(&setup.folders);
    let answer = ask(&setup.folders, "restore", &setup.file());
    assert_eq!(answer.status, 500, "{answer:?}");
    let after = held(&setup.folders);
    assert_same(&after.rows, &before.rows);
    assert_same(&after.backups, &before.backups);
    setup.assert_serves();
    assert!(
        logs(&setup.folders).contains("another program is using the database"),
        "the log gives the reason"
    );

    drop(reader);
    let answer = ask(&setup.folders, "restore", &setup.file());
    assert_eq!(answer.status, 200, "{answer:?}");
}

#[test]
fn an_upgrade_backs_up_to_the_data_folder_when_the_backups_folder_cannot_be_created_for_want_of_room()
 {
    let (disk, folders) = (Disk::new(), Folders::new());
    let copy = folders.data.join("bagang.db");
    let oldest = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/upgrades/v0.0.1.sqlite3");
    fs::copy(oldest, &copy).unwrap();
    set_mode(&copy, 0o600);
    disk.fill();
    let _server = Server::spawn(disk.serve(&folders, ("mkdir", "*/data/backups")));
    let made: Vec<String> = held(&folders)
        .backups
        .into_keys()
        .map(|path| path.file_name().unwrap().to_str().unwrap().to_owned())
        .collect();
    let version = format!("-to-v{}.db", newest_schema_version());
    assert!(
        matches!(made.as_slice(), [one] if one.starts_with("bagang-before-upgrade-") && one.ends_with(&version)),
        "{made:?}"
    );
    disk.free();
}
