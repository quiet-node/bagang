use super::{Runs, run, run_due};
use crate::storage::{
    Actor, DATABASE_FILE, Database, Job, JobRecord, KeyKind, Mode, NewBatch, Opened, Operation,
    open,
};
use jiff::{SignedDuration, Timestamp};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

fn at(minutes: i64) -> Timestamp {
    Timestamp::from_millisecond(1_765_000_000_000).unwrap() + SignedDuration::from_mins(minutes)
}

const DAY: i64 = 24 * 60;

struct Setup {
    dir: tempfile::TempDir,
    database: Arc<Database>,
    /// The scheduler's own memory of its runs, kept from one check to the next as the running scheduler keeps it.
    runs: tokio::sync::Mutex<Runs>,
}

impl Setup {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let Opened::Ready(database) = open(&dir.path().join(DATABASE_FILE)).unwrap() else {
            panic!("a new database is never newer");
        };
        Self {
            dir,
            database: Arc::new(database),
            runs: tokio::sync::Mutex::new(Runs::default()),
        }
    }

    fn backups(&self) -> PathBuf {
        self.dir.path().join("backups")
    }

    /// A backups folder on a disk that is not attached.
    fn unreachable(&self) -> PathBuf {
        self.dir.path().join("Volumes/backup-disk/bagang")
    }

    async fn job(&self, job: Job) -> Option<JobRecord> {
        self.database
            .read(move |reader| reader.job(job))
            .await
            .unwrap()
            .unwrap()
    }

    fn backup_count(&self) -> usize {
        std::fs::read_dir(self.backups()).map_or(0, |entries| entries.count())
    }
}

async fn check(setup: &Setup, backups: &Path, minute: i64) {
    let mut runs = setup.runs.lock().await;
    run_due(&setup.database, backups, &mut runs, at(minute)).await;
}

#[tokio::test]
async fn a_first_check_runs_every_job_and_records_it() {
    let setup = Setup::new();
    check(&setup, &setup.backups(), 0).await;
    assert_eq!(setup.backup_count(), 1);
    for job in [Job::Backup, Job::Optimize] {
        let record = setup.job(job).await.unwrap();
        assert!(record.last_ok, "{job:?}");
        assert_eq!(record.last_run_at, at(0));
        assert_eq!(record.next_try_at, at(DAY));
    }
}

#[tokio::test]
async fn a_job_runs_again_only_when_it_is_due() {
    let setup = Setup::new();
    check(&setup, &setup.backups(), 0).await;
    check(&setup, &setup.backups(), 1).await;
    check(&setup, &setup.backups(), DAY - 1).await;
    assert_eq!(setup.backup_count(), 1);
    check(&setup, &setup.backups(), DAY).await;
    assert_eq!(setup.backup_count(), 2);
    assert_eq!(setup.job(Job::Optimize).await.unwrap().last_run_at, at(DAY));
}

#[tokio::test]
async fn a_job_that_fell_due_during_sleep_runs_once_after_waking() {
    let setup = Setup::new();
    check(&setup, &setup.backups(), 0).await;
    check(&setup, &setup.backups(), 3 * DAY + 7).await;
    assert_eq!(setup.backup_count(), 2);
    check(&setup, &setup.backups(), 3 * DAY + 8).await;
    assert_eq!(setup.backup_count(), 2);
    assert_eq!(
        setup.job(Job::Backup).await.unwrap().next_try_at,
        at(4 * DAY + 7)
    );
}

#[tokio::test]
async fn a_last_run_in_the_future_counts_as_due() {
    let setup = Setup::new();
    check(&setup, &setup.backups(), DAY * 10).await;
    check(&setup, &setup.backups(), 0).await;
    assert_eq!(setup.backup_count(), 2);
    assert_eq!(setup.job(Job::Backup).await.unwrap().last_run_at, at(0));
}

#[tokio::test]
async fn a_failed_job_is_tried_again_15_minutes_after_it_failed_not_at_the_next_check() {
    let setup = Setup::new();
    let unreachable = setup.unreachable();
    check(&setup, &unreachable, 0).await;
    let record = setup.job(Job::Backup).await.unwrap();
    assert!(!record.last_ok);
    assert_eq!(record.next_try_at, at(15));
    assert!(
        setup.job(Job::Optimize).await.unwrap().last_ok,
        "a failure never stops the other jobs"
    );
    check(&setup, &setup.backups(), 1).await;
    check(&setup, &setup.backups(), 14).await;
    assert_eq!(setup.backup_count(), 0);
    check(&setup, &setup.backups(), 15).await;
    assert_eq!(setup.backup_count(), 1);
    let record = setup.job(Job::Backup).await.unwrap();
    assert!(record.last_ok);
    assert_eq!(record.last_failure.unwrap().at, at(0));
}

#[tokio::test]
async fn the_scheduler_checks_on_its_own_until_it_is_stopped() {
    let setup = Setup::new();
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let task = tokio::spawn(run(
        Arc::clone(&setup.database),
        setup.backups(),
        Duration::from_millis(10),
        async {
            let _ = stopped.await;
        },
    ));
    for _ in 0..500 {
        if setup.job(Job::Optimize).await.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    stop.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(10), task)
        .await
        .unwrap()
        .unwrap();
    assert!(setup.job(Job::Backup).await.unwrap().last_ok);
    assert!(setup.job(Job::Optimize).await.unwrap().last_ok);
    assert_eq!(setup.backup_count(), 1);
}

#[tokio::test]
async fn a_job_due_while_a_restore_runs_runs_only_after_the_restore_has_finished() {
    use crate::storage::testing;
    let setup = Setup::new();
    let saved = setup.dir.path().join("saved");
    let backup = setup.database.backup(&saved, at(0)).await.unwrap();
    // A key made after the backup, which the restore carries in, so the restore writes a batch.
    let batch = NewBatch {
        actor: Actor::Owner,
        operation: Operation::CreateKey,
        now: at(0),
    };
    setup
        .database
        .write(batch, Mode::Save, |journal| {
            journal.create_key("later", KeyKind::Full, &[1; 32])
        })
        .await
        .unwrap()
        .unwrap();
    let restoring = tokio::spawn({
        let database = Arc::clone(&setup.database);
        let backups = setup.backups();
        async move { database.restore(&backup, &backups, at(1)).await }
    });
    // The restore starts and holds the database until it has finished.
    tokio::task::yield_now().await;
    check(&setup, &setup.backups(), DAY).await;
    assert!(
        restoring.is_finished(),
        "the due job waited for the restore"
    );
    restoring.await.unwrap().unwrap();
    let daily: Vec<PathBuf> = std::fs::read_dir(setup.backups())
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            path.file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .starts_with("bagang-backup-")
        })
        .collect();
    assert_eq!(daily.len(), 1);
    let operations: Vec<String> = testing::batches(&daily[0])
        .into_iter()
        .map(|batch| batch.operation)
        .collect();
    assert_eq!(
        operations,
        ["restore"],
        "the job backed up the restored database"
    );
    assert_eq!(
        setup.job(Job::Backup).await.unwrap().last_run_at,
        at(DAY),
        "the job ran on the restored database"
    );
}

#[tokio::test]
async fn no_job_runs_while_the_database_is_newer_than_the_engine() {
    use crate::storage::NewerDatabase;
    let dir = tempfile::tempdir().unwrap();
    let newer = NewerDatabase { found: 2, known: 1 };
    let database = Database::waiting_for_restore(&dir.path().join(DATABASE_FILE), newer);
    let backups = dir.path().join("backups");
    run_due(&database, &backups, &mut Runs::default(), at(0)).await;
    assert!(!backups.exists());
}

#[tokio::test]
async fn a_run_that_could_not_be_recorded_is_not_repeated_before_its_next_try() {
    use crate::storage::testing;
    let setup = Setup::new();
    check(&setup, &setup.backups(), 0).await;
    // As when the write that records the run fails: the stored state still says the job never ran.
    testing::forget_jobs(&setup.dir.path().join(DATABASE_FILE));
    for minute in [1, 2, 15, DAY - 1] {
        check(&setup, &setup.backups(), minute).await;
    }
    assert_eq!(setup.backup_count(), 1);
    check(&setup, &setup.backups(), DAY).await;
    assert_eq!(setup.backup_count(), 2);
}

#[tokio::test]
async fn a_failed_run_that_could_not_be_recorded_is_tried_again_15_minutes_later() {
    use crate::storage::testing;
    let setup = Setup::new();
    check(&setup, &setup.unreachable(), 0).await;
    testing::forget_jobs(&setup.dir.path().join(DATABASE_FILE));
    check(&setup, &setup.backups(), 14).await;
    assert_eq!(setup.backup_count(), 0);
    check(&setup, &setup.backups(), 15).await;
    assert_eq!(setup.backup_count(), 1);
}
