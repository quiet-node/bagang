use super::{BackupError, Kind, SafetyBackup, back_up, before_upgrade, remove_temporary};
use crate::storage::jobs::Job;
use crate::storage::testing;
use crate::storage::{
    Actor, DATABASE_FILE, Database, KeyKind, Mode, NewBatch, Opened, Operation, open,
};
use jiff::{SignedDuration, Timestamp};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

fn at(millis: i64) -> Timestamp {
    Timestamp::from_millisecond(1_765_000_000_000 + millis).unwrap()
}

fn ready(path: &Path) -> Database {
    match open(path).unwrap() {
        Opened::Ready(database) => database,
        Opened::Newer(newer) => panic!("{newer}"),
    }
}

fn create_key(database: &Database, name: &'static str, byte: u8) {
    let batch = NewBatch {
        actor: Actor::Owner,
        operation: Operation::CreateKey,
        now: at(0),
    };
    database
        .write(batch, Mode::Save, move |journal| {
            journal.create_key(name, KeyKind::Full, &[byte; 32])
        })
        .blocking_recv()
        .unwrap()
        .unwrap();
}

/// A data folder holding a database with one key, kept open so its change is still in the write-ahead file.
struct Setup {
    dir: tempfile::TempDir,
    database: Database,
}

impl Setup {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let database = ready(&dir.path().join(DATABASE_FILE));
        create_key(&database, "first", 1);
        Self { dir, database }
    }

    fn file(&self) -> PathBuf {
        self.dir.path().join(DATABASE_FILE)
    }

    fn backups(&self) -> PathBuf {
        self.dir.path().join("backups")
    }
}

fn names(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

fn mode(path: &Path) -> u32 {
    fs::metadata(path).unwrap().permissions().mode() & 0o777
}

#[test]
fn a_backup_is_a_checked_copy_for_the_owner_only_named_with_its_time() {
    let setup = Setup::new();
    let file = back_up(&setup.file(), &setup.backups(), Kind::Daily, at(123)).unwrap();
    assert_eq!(
        file,
        setup
            .backups()
            .join("bagang-backup-20251206T054640.123Z.db")
    );
    assert_eq!(
        names(&setup.backups()),
        ["bagang-backup-20251206T054640.123Z.db"]
    );
    assert_eq!(mode(&file), 0o600);
    assert_eq!(mode(&setup.backups()), 0o700);
    assert_eq!(testing::key_hashes(&file), [vec![1; 32]]);
    assert_eq!(testing::journal_mode(&file), "delete");
}

#[test]
fn a_backup_holds_every_change_saved_while_the_database_is_open() {
    let setup = Setup::new();
    create_key(&setup.database, "second", 2);
    let file = back_up(&setup.file(), &setup.backups(), Kind::Daily, at(0)).unwrap();
    assert_eq!(testing::key_hashes(&file), [vec![1; 32], vec![2; 32]]);
}

#[test]
fn the_oldest_of_14_daily_backups_is_removed_after_a_new_one_passes_its_check() {
    let setup = Setup::new();
    for millis in 0..14 {
        back_up(&setup.file(), &setup.backups(), Kind::Daily, at(millis)).unwrap();
    }
    assert_eq!(names(&setup.backups()).len(), 14);
    let oldest = names(&setup.backups())[0].clone();
    let newest = back_up(&setup.file(), &setup.backups(), Kind::Daily, at(14)).unwrap();
    let kept = names(&setup.backups());
    assert_eq!(kept.len(), 14);
    assert!(!kept.contains(&oldest), "{kept:?}");
    assert!(newest.exists());
}

#[test]
fn a_daily_backup_made_with_the_clock_behind_every_kept_backup_is_kept_and_the_oldest_other_removed()
 {
    let setup = Setup::new();
    for millis in 1000..1014 {
        back_up(&setup.file(), &setup.backups(), Kind::Daily, at(millis)).unwrap();
    }
    let oldest = names(&setup.backups())[0].clone();
    let newest = back_up(&setup.file(), &setup.backups(), Kind::Daily, at(0)).unwrap();
    let kept = names(&setup.backups());
    assert!(newest.exists(), "{kept:?}");
    assert_eq!(kept.len(), 14);
    assert!(!kept.contains(&oldest), "{kept:?}");
}

#[test]
fn a_backup_made_before_a_restore_with_the_clock_behind_every_kept_one_is_kept_and_the_oldest_other_removed()
 {
    let setup = Setup::new();
    for millis in 1000..1003 {
        back_up(
            &setup.file(),
            &setup.backups(),
            Kind::BeforeRestore,
            at(millis),
        )
        .unwrap();
    }
    let oldest = names(&setup.backups())[0].clone();
    let newest = back_up(&setup.file(), &setup.backups(), Kind::BeforeRestore, at(0)).unwrap();
    let kept = names(&setup.backups());
    assert!(newest.exists(), "{kept:?}");
    assert_eq!(kept.len(), 3);
    assert!(!kept.contains(&oldest), "{kept:?}");
}

#[test]
fn a_backup_made_before_an_upgrade_with_the_clock_behind_every_kept_one_is_kept_and_the_oldest_other_removed()
 {
    let setup = Setup::new();
    for millis in 1000..1003 {
        before_upgrade(
            &setup.file(),
            &setup.backups(),
            setup.dir.path(),
            (1, 2),
            at(millis),
        )
        .unwrap();
    }
    let oldest = names(&setup.backups())[0].clone();
    let newest = before_upgrade(
        &setup.file(),
        &setup.backups(),
        setup.dir.path(),
        (1, 2),
        at(0),
    )
    .unwrap();
    let kept = names(&setup.backups());
    assert!(newest.file.exists(), "{kept:?}");
    assert_eq!(kept.len(), 3);
    assert!(!kept.contains(&oldest), "{kept:?}");
}

#[test]
fn a_backup_that_fails_removes_no_earlier_backup_and_leaves_no_temporary_file() {
    let setup = Setup::new();
    for millis in 0..14 {
        back_up(&setup.file(), &setup.backups(), Kind::Daily, at(millis)).unwrap();
    }
    let before = names(&setup.backups());
    let missing = setup.dir.path().join("missing.db");
    let error = back_up(&missing, &setup.backups(), Kind::Daily, at(99)).unwrap_err();
    assert!(matches!(error, BackupError::Storage(_)), "{error}");
    assert_eq!(names(&setup.backups()), before);
}

#[test]
fn a_backups_folder_whose_parent_is_missing_cannot_be_reached_and_is_not_created() {
    let setup = Setup::new();
    let folder = setup.dir.path().join("Volumes/backup-disk/bagang");
    let error = back_up(&setup.file(), &folder, Kind::Daily, at(0)).unwrap_err();
    assert!(
        matches!(&error, BackupError::Unreachable { folder: named, .. } if *named == folder),
        "{error}"
    );
    assert!(error.to_string().contains("Volumes/backup-disk/bagang"));
    assert!(!setup.dir.path().join("Volumes").exists());
}

#[test]
fn a_backup_made_before_an_upgrade_is_named_with_both_versions_and_kept_apart() {
    let setup = Setup::new();
    for millis in 0..14 {
        back_up(&setup.file(), &setup.backups(), Kind::Daily, at(millis)).unwrap();
    }
    let made = before_upgrade(
        &setup.file(),
        &setup.backups(),
        setup.dir.path(),
        (1, 2),
        at(500),
    )
    .unwrap();
    let file = setup
        .backups()
        .join("bagang-before-upgrade-20251206T054640.500Z-v1-to-v2.db");
    assert_eq!(
        made,
        SafetyBackup {
            file: file.clone(),
            in_data_folder: false
        }
    );
    assert_eq!(mode(&file), 0o600);
    assert_eq!(testing::key_hashes(&file), [vec![1; 32]]);
    back_up(&setup.file(), &setup.backups(), Kind::Daily, at(600)).unwrap();
    assert!(
        file.exists(),
        "a daily backup never removes one made before an upgrade"
    );
    assert_eq!(names(&setup.backups()).len(), 15);
}

#[test]
fn a_new_backup_is_made_before_every_upgrade_and_the_last_3_are_kept() {
    let setup = Setup::new();
    let mut made = Vec::new();
    for millis in 0..4 {
        let backup = before_upgrade(
            &setup.file(),
            &setup.backups(),
            setup.dir.path(),
            (1, 2),
            at(millis),
        )
        .unwrap();
        assert!(!made.contains(&backup.file), "an earlier backup was reused");
        made.push(backup.file);
    }
    let kept: Vec<PathBuf> = names(&setup.backups())
        .into_iter()
        .map(|name| setup.backups().join(name))
        .collect();
    assert_eq!(kept, made[1..]);
}

#[test]
fn the_backup_before_an_upgrade_goes_to_the_data_folder_when_the_backups_folder_cannot_be_reached()
{
    let setup = Setup::new();
    let unreachable = setup.dir.path().join("Volumes/backup-disk/bagang");
    let made =
        before_upgrade(&setup.file(), &unreachable, setup.dir.path(), (1, 2), at(0)).unwrap();
    assert!(made.in_data_folder);
    assert_eq!(made.file.parent().unwrap(), setup.dir.path());
    assert_eq!(testing::key_hashes(&made.file), [vec![1; 32]]);
    assert_eq!(mode(&made.file), 0o600);
}

#[test]
fn the_backup_before_an_upgrade_fails_when_neither_folder_can_be_reached() {
    let setup = Setup::new();
    let unreachable = setup.dir.path().join("Volumes/backup-disk/bagang");
    let error =
        before_upgrade(&setup.file(), &unreachable, &unreachable, (1, 2), at(0)).unwrap_err();
    assert!(matches!(error, BackupError::Unreachable { .. }), "{error}");
}

#[test]
fn temporary_backup_files_are_removed_and_every_other_file_is_left() {
    let dir = tempfile::tempdir().unwrap();
    let keep = [
        "bagang-backup-20251206T054640.000Z.db",
        "bagang.db",
        "notes.db.tmp-1",
        "settings.json",
    ];
    let remove = [
        "bagang-backup-20251206T054640.000Z.db.tmp-0123456789abcdef",
        "bagang.db.tmp-0123456789abcdef",
    ];
    for name in keep.iter().chain(&remove) {
        fs::write(dir.path().join(name), b"x").unwrap();
    }
    remove_temporary(dir.path()).unwrap();
    assert_eq!(names(dir.path()), keep);
    remove_temporary(&dir.path().join("missing")).unwrap();
}

#[tokio::test]
async fn a_backup_through_the_database_is_recorded_as_a_run_of_the_backup_job() {
    let dir = tempfile::tempdir().unwrap();
    let database = ready(&dir.path().join(DATABASE_FILE));
    let backups = dir.path().join("backups");
    let file = database.backup(&backups, at(0)).await.unwrap();
    assert!(file.exists());
    let record = database
        .read(|reader| reader.job(Job::Backup))
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(record.last_ok);
    assert_eq!(record.last_ok_at, Some(at(0)));

    let unreachable = dir.path().join("Volumes/backup-disk/bagang");
    let later = at(0) + SignedDuration::from_hours(24);
    let error = database.backup(&unreachable, later).await.unwrap_err();
    let record = database
        .read(|reader| reader.job(Job::Backup))
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(!record.last_ok);
    assert_eq!(record.last_ok_at, Some(at(0)));
    let failure = record.last_failure.unwrap();
    assert_eq!(failure.at, later);
    assert_eq!(failure.reason, error.to_string());
}
