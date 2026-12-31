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
    run_due(&setup.database, backups, None, &mut runs, at(minute)).await;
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
        Arc::new(crate::plaid::Bank::default()),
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
        async move { database.restore(&backup, &backups, None, &[], at(1)).await }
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
    run_due(&database, &backups, None, &mut Runs::default(), at(0)).await;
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

#[tokio::test]
async fn a_run_after_the_clock_was_set_back_that_could_not_be_recorded_is_not_repeated() {
    let setup = Setup::new();
    check(&setup, &setup.backups(), 1000).await;
    execute(
        &setup.dir.path().join(DATABASE_FILE),
        "CREATE TRIGGER test_fail_record BEFORE UPDATE ON scheduled_jobs
         BEGIN SELECT RAISE(ABORT, 'injected failure'); END;",
    );
    check(&setup, &setup.backups(), 0).await;
    assert_eq!(setup.backup_count(), 2);
    for minute in [1, 2, 15] {
        check(&setup, &setup.backups(), minute).await;
    }
    assert_eq!(setup.backup_count(), 2);
}

#[tokio::test]
async fn an_owners_backup_that_failed_after_the_daily_one_is_tried_again_15_minutes_later() {
    let setup = Setup::new();
    check(&setup, &setup.backups(), 0).await;
    let failed = setup.database.backup(&setup.unreachable(), at(60)).await;
    assert!(failed.is_err());
    check(&setup, &setup.backups(), 74).await;
    assert_eq!(setup.backup_count(), 1);
    check(&setup, &setup.backups(), 75).await;
    assert_eq!(setup.backup_count(), 2);
}

// The bank poll (ADR-0013 decision 8, ADR-0023 decision 12).

/// Checks once at `minute` with a Plaid client pointed at a stand-in that answers with `replies`.
async fn check_with_bank(setup: &Setup, replies: Vec<crate::plaid::tests::Reply>, minute: i64) {
    let fake = crate::plaid::tests::serve(replies).await;
    let client = fake.client();
    let mut runs = setup.runs.lock().await;
    run_due(
        &setup.database,
        &setup.backups(),
        Some(&client),
        &mut runs,
        at(minute),
    )
    .await;
}

fn sync_page() -> crate::plaid::tests::Reply {
    crate::plaid::tests::Reply::ok(crate::plaid::tests::fixture("sync/first_loading.json"))
}

fn complete_page() -> crate::plaid::tests::Reply {
    crate::plaid::tests::Reply::ok(crate::plaid::tests::fixture("sync/history_complete.json"))
}

/// The answer to the state read that follows each sync.
fn item_page() -> crate::plaid::tests::Reply {
    crate::plaid::tests::Reply::ok(crate::plaid::tests::fixture("item_get_healthy.json"))
}

/// The answer to the account list read that follows each state read.
fn list_page() -> crate::plaid::tests::Reply {
    crate::plaid::tests::Reply::ok(crate::plaid::tests::fixture("accounts_get.json"))
}

#[tokio::test]
async fn the_bank_poll_runs_every_4_hours_and_a_failed_poll_again_after_15_minutes() {
    use crate::plaid::tests::Reply;
    use crate::storage::testing;
    let setup = Setup::new();
    let path = setup.dir.path().join(DATABASE_FILE);
    let connection = testing::add_connection(&path, "item-1", "sentinel-access-token");
    testing::add_account(&path, connection, "account-checking-1");

    check_with_bank(&setup, vec![Reply::status(500, "{}")], 0).await;
    let record = setup.job(Job::BankPoll).await.unwrap();
    assert!(!record.last_ok);
    assert_eq!(record.next_try_at, at(15));
    assert!(record.last_failure.unwrap().reason.contains("1 of 1"));

    check_with_bank(&setup, vec![], 14).await;
    assert!(
        testing::transactions(&path).is_empty(),
        "not tried before 15 minutes"
    );

    check_with_bank(&setup, vec![complete_page()], 15).await;
    assert_eq!(testing::transactions(&path).len(), 2);
    let record = setup.job(Job::BankPoll).await.unwrap();
    assert!(record.last_ok);
    assert_eq!(record.next_try_at, at(15 + 4 * 60));

    check_with_bank(&setup, vec![], 15 + 4 * 60 - 1).await;
    assert_eq!(setup.job(Job::BankPoll).await.unwrap().last_run_at, at(15));
    check_with_bank(&setup, vec![complete_page()], 15 + 4 * 60).await;
    assert_eq!(
        setup.job(Job::BankPoll).await.unwrap().last_run_at,
        at(15 + 4 * 60)
    );
    assert_eq!(testing::transactions(&path).len(), 2);
}

#[tokio::test]
async fn a_poll_made_due_by_a_connect_runs_at_the_next_check_not_4_hours_after_the_empty_poll() {
    use crate::storage::testing;
    let setup = Setup::new();
    let path = setup.dir.path().join(DATABASE_FILE);
    check_with_bank(&setup, vec![], 0).await;
    assert_eq!(
        setup.job(Job::BankPoll).await.unwrap().next_try_at,
        at(4 * 60)
    );
    let connection = testing::add_connection(&path, "item-1", "sentinel-access-token");
    testing::add_account(&path, connection, "account-checking-1");
    check_with_bank(&setup, vec![complete_page()], 1).await;
    assert!(testing::transactions(&path).is_empty(), "not due yet");
    make_poll_due(&path);
    check_with_bank(&setup, vec![complete_page()], 2).await;
    assert_eq!(testing::transactions(&path).len(), 2);
    assert_eq!(
        setup.job(Job::BankPoll).await.unwrap().next_try_at,
        at(2 + 4 * 60)
    );
}

#[tokio::test]
async fn a_poll_that_finds_history_loading_is_repeated_2_minutes_later_until_it_is_complete() {
    use crate::storage::testing;
    let setup = Setup::new();
    let path = setup.dir.path().join(DATABASE_FILE);
    let connection = testing::add_connection(&path, "item-1", "sentinel-access-token");
    testing::add_account(&path, connection, "account-checking-1");

    check_with_bank(&setup, vec![sync_page()], 0).await;
    assert_eq!(testing::transactions(&path).len(), 1);
    let record = setup.job(Job::BankPoll).await.unwrap();
    assert!(record.last_ok);
    assert_eq!(record.next_try_at, at(2), "the history is still loading");

    check_with_bank(&setup, vec![], 1).await;
    assert_eq!(setup.job(Job::BankPoll).await.unwrap().last_run_at, at(0));

    check_with_bank(&setup, vec![sync_page()], 2).await;
    assert_eq!(setup.job(Job::BankPoll).await.unwrap().next_try_at, at(4));

    check_with_bank(&setup, vec![complete_page()], 4).await;
    assert_eq!(testing::transactions(&path).len(), 3);
    assert_eq!(
        setup.job(Job::BankPoll).await.unwrap().next_try_at,
        at(4 + 4 * 60),
        "the history is complete"
    );
}

#[tokio::test]
async fn a_loading_connection_is_read_again_after_2_minutes_and_a_failed_one_still_after_15() {
    use crate::plaid::tests::Reply;
    use crate::storage::testing;
    let setup = Setup::new();
    let path = setup.dir.path().join(DATABASE_FILE);
    for (item, token) in [
        ("item-1", "sentinel-loading-token"),
        ("item-2", "sentinel-failed-token"),
    ] {
        let connection = testing::add_connection(&path, item, token);
        testing::add_account(&path, connection, "account-checking-1");
    }
    // The first connection's fetch, then the reads of its state and its account list, then the second connection's fetch.
    let replies = vec![
        sync_page(),
        item_page(),
        list_page(),
        Reply::status(500, "{}"),
    ];
    check_with_bank(&setup, replies, 0).await;
    let record = setup.job(Job::BankPoll).await.unwrap();
    assert!(!record.last_ok);
    assert_eq!(record.next_try_at, at(2), "the loading connection is first");
    let tokens = check_with_bank_tokens(&setup, vec![complete_page()], 2).await;
    assert_eq!(tokens, ["sentinel-loading-token"]);
    assert_eq!(setup.job(Job::BankPoll).await.unwrap().next_try_at, at(15));
    let tokens = check_with_bank_tokens(&setup, vec![complete_page()], 15).await;
    assert_eq!(tokens, ["sentinel-failed-token"]);
}

#[tokio::test]
async fn a_loading_connection_never_makes_a_complete_one_be_read_again() {
    use crate::storage::testing;
    let setup = Setup::new();
    let path = setup.dir.path().join(DATABASE_FILE);
    for (item, token) in [
        ("item-1", "sentinel-loading-token"),
        ("item-2", "sentinel-complete-token"),
    ] {
        let connection = testing::add_connection(&path, item, token);
        testing::add_account(&path, connection, "account-checking-1");
    }
    // The first connection's fetch, then the reads of its state and its account list, then the second connection's fetch.
    let replies = vec![sync_page(), item_page(), list_page(), complete_page()];
    check_with_bank(&setup, replies, 0).await;
    let record = setup.job(Job::BankPoll).await.unwrap();
    assert!(record.last_ok);
    assert_eq!(record.next_try_at, at(2), "the loading connection is first");
    let tokens = check_with_bank_tokens(&setup, vec![complete_page()], 2).await;
    assert_eq!(tokens, ["sentinel-loading-token"]);
    assert_eq!(
        setup.job(Job::BankPoll).await.unwrap().next_try_at,
        at(4 * 60),
        "the connection with a complete history is due 4 hours after its sync"
    );
}

#[tokio::test]
async fn without_a_plaid_client_the_bank_poll_never_runs() {
    let setup = Setup::new();
    check(&setup, &setup.backups(), 0).await;
    assert_eq!(setup.job(Job::BankPoll).await, None);
}

#[tokio::test]
async fn a_poll_with_no_connection_succeeds() {
    let setup = Setup::new();
    check_with_bank(&setup, vec![], 0).await;
    assert!(setup.job(Job::BankPoll).await.unwrap().last_ok);
}

#[tokio::test]
async fn keys_stored_while_the_scheduler_runs_turn_the_bank_poll_on() {
    let setup = Setup::new();
    let bank = Arc::new(crate::plaid::Bank::default());
    let fake = crate::plaid::tests::serve(vec![]).await;
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let task = tokio::spawn(run(
        Arc::clone(&setup.database),
        setup.backups(),
        Arc::clone(&bank),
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
    assert!(setup.job(Job::BankPoll).await.is_none(), "no keys, no poll");
    bank.replace(fake.client());
    for _ in 0..500 {
        if setup.job(Job::BankPoll).await.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(setup.job(Job::BankPoll).await.unwrap().last_ok);
    stop.send(()).unwrap();
    task.await.unwrap();
}

/// Checks once at `minute` as [`check_with_bank`] does, and returns the access token of each request the bank received.
async fn check_with_bank_tokens(
    setup: &Setup,
    replies: Vec<crate::plaid::tests::Reply>,
    minute: i64,
) -> Vec<String> {
    let fake = crate::plaid::tests::serve(replies).await;
    let client = fake.client();
    let mut runs = setup.runs.lock().await;
    run_due(
        &setup.database,
        &setup.backups(),
        Some(&client),
        &mut runs,
        at(minute),
    )
    .await;
    drop(runs);
    fake.requests()
        .into_iter()
        .map(|request| request.body["access_token"].as_str().unwrap().to_owned())
        .collect()
}

#[tokio::test]
async fn a_failed_connection_is_not_tried_again_by_a_poll_made_due_less_than_15_minutes_later() {
    use crate::plaid::tests::Reply;
    use crate::storage::testing;
    let setup = Setup::new();
    let path = setup.dir.path().join(DATABASE_FILE);
    let first = testing::add_connection(&path, "item-1", "sentinel-first-token");
    testing::add_account(&path, first, "account-checking-1");
    check_with_bank(&setup, vec![Reply::status(500, "{}")], 0).await;
    let second = testing::add_connection(&path, "item-2", "sentinel-second-token");
    testing::add_account(&path, second, "account-checking-1");
    make_poll_due(&path);
    let tokens = check_with_bank_tokens(&setup, vec![complete_page()], 2).await;
    assert_eq!(tokens, ["sentinel-second-token"]);
}

#[tokio::test]
async fn a_healthy_connection_is_synced_4_hours_after_its_sync_though_a_poll_ran_early() {
    use crate::storage::testing;
    let setup = Setup::new();
    let path = setup.dir.path().join(DATABASE_FILE);
    let first = testing::add_connection(&path, "item-1", "sentinel-first-token");
    testing::add_account(&path, first, "account-checking-1");
    check_with_bank(&setup, vec![complete_page()], 0).await;
    let second = testing::add_connection(&path, "item-2", "sentinel-second-token");
    testing::add_account(&path, second, "account-checking-1");
    make_poll_due(&path);
    let tokens = check_with_bank_tokens(&setup, vec![complete_page()], 101).await;
    assert_eq!(tokens, ["sentinel-second-token"]);
    assert_eq!(
        setup.job(Job::BankPoll).await.unwrap().next_try_at,
        at(4 * 60),
        "the next poll is when the first connection is due"
    );
    let tokens = check_with_bank_tokens(&setup, vec![complete_page()], 4 * 60).await;
    assert_eq!(tokens, ["sentinel-first-token"]);
}

#[tokio::test]
async fn a_failed_connection_is_tried_again_15_minutes_after_its_own_failure_though_another_failed_later()
 {
    use crate::plaid::tests::Reply;
    use crate::storage::testing;
    let setup = Setup::new();
    let path = setup.dir.path().join(DATABASE_FILE);
    let first = testing::add_connection(&path, "item-1", "sentinel-first-token");
    testing::add_account(&path, first, "account-checking-1");
    check_with_bank(&setup, vec![Reply::status(500, "{}")], 0).await;
    let second = testing::add_connection(&path, "item-2", "sentinel-second-token");
    testing::add_account(&path, second, "account-checking-1");
    make_poll_due(&path);
    let tokens = check_with_bank_tokens(&setup, vec![Reply::status(500, "{}")], 5).await;
    assert_eq!(tokens, ["sentinel-second-token"]);
    assert_eq!(
        setup.job(Job::BankPoll).await.unwrap().next_try_at,
        at(15),
        "the next poll is when the first connection is due"
    );
    let tokens = check_with_bank_tokens(&setup, vec![complete_page()], 15).await;
    assert_eq!(tokens, ["sentinel-first-token"]);
}

#[tokio::test]
async fn a_failed_sync_that_could_not_be_recorded_is_tried_again_15_minutes_later() {
    use crate::plaid::tests::Reply;
    use crate::storage::testing;
    let setup = Setup::new();
    let path = setup.dir.path().join(DATABASE_FILE);
    let connection = testing::add_connection(&path, "item-1", "sentinel-access-token");
    testing::add_account(&path, connection, "account-checking-1");
    // The stored state still says the connection never synced, which on its own makes it due at once.
    rusqlite::Connection::open(&path)
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER test_fail_sync_error BEFORE UPDATE OF last_error ON provider_connections
             BEGIN SELECT RAISE(ABORT, 'injected failure'); END;",
        )
        .unwrap();
    check_with_bank(&setup, vec![Reply::status(500, "{}")], 0).await;
    assert_eq!(testing::connection(&path, connection).last_error, None);
    assert_eq!(setup.job(Job::BankPoll).await.unwrap().next_try_at, at(15));
}

/// Runs `sql` on the database as another connection would.
fn execute(path: &Path, sql: &str) {
    rusqlite::Connection::open(path)
        .unwrap()
        .execute_batch(sql)
        .unwrap();
}

/// Makes the stored bank poll due, as the finish of a connect or a repair does.
fn make_poll_due(path: &Path) {
    execute(
        path,
        "UPDATE scheduled_jobs SET next_try_at = last_run_at WHERE name = 'bank_poll'",
    );
}

#[tokio::test]
async fn a_bank_connected_while_the_poll_runs_is_read_at_the_next_check() {
    use crate::storage::testing;
    let setup = Setup::new();
    let path = setup.dir.path().join(DATABASE_FILE);
    let first = testing::add_connection(&path, "item-1", "sentinel-first-token");
    testing::add_account(&path, first, "account-checking-1");
    // The connect is saved while the poll syncs the first bank.
    execute(
        &path,
        "CREATE TRIGGER test_connect AFTER UPDATE OF last_ok_at ON provider_connections WHEN NEW.provider_item = 'item-1'
         BEGIN
             INSERT INTO provider_connections (environment, provider_item, access_token, created_batch_id)
             VALUES ('sandbox', 'item-2', 'sentinel-second-token', NEW.created_batch_id);
         END;",
    );
    let tokens = check_with_bank_tokens(&setup, vec![complete_page()], 0).await;
    assert_eq!(tokens, ["sentinel-first-token"]);
    let tokens = check_with_bank_tokens(&setup, vec![complete_page()], 1).await;
    assert_eq!(tokens, ["sentinel-second-token"]);
}

#[tokio::test]
async fn a_connection_repaired_after_it_failed_in_the_running_poll_is_read_at_the_next_check() {
    use crate::plaid::tests::Reply;
    use crate::storage::testing;
    let setup = Setup::new();
    let path = setup.dir.path().join(DATABASE_FILE);
    let connection = testing::add_connection(&path, "item-1", "sentinel-access-token");
    testing::add_account(&path, connection, "account-checking-1");
    // The repair is saved right after the poll records the failure, 1 second after the poll began.
    execute(
        &path,
        &format!(
            "CREATE TRIGGER test_repair AFTER UPDATE OF last_error ON provider_connections WHEN NEW.last_error IS NOT NULL
             BEGIN
                 UPDATE provider_connections SET repaired_at = {}, repair_needed_at = NULL, last_error = NULL, last_failed_at = NULL
                 WHERE id = NEW.id;
             END;",
            at(0).as_millisecond() + 1000
        ),
    );
    check_with_bank(&setup, vec![Reply::status(500, "{}")], 0).await;
    let tokens = check_with_bank_tokens(&setup, vec![complete_page()], 1).await;
    assert_eq!(tokens, ["sentinel-access-token"]);
}

/// Saves the owner's repair of `repaired` 1 second after the poll at minute `minute` began, while that poll saves the sync of `synced`.
fn repair_during_the_poll(path: &Path, synced: &str, repaired: &str, minute: i64) {
    execute(
        path,
        &format!(
            "CREATE TRIGGER test_repair AFTER UPDATE OF last_ok_at ON provider_connections WHEN NEW.provider_item = '{synced}' AND NEW.last_ok_at = {}
             BEGIN
                 UPDATE provider_connections SET repaired_at = {} WHERE provider_item = '{repaired}';
             END;",
            at(minute).as_millisecond(),
            at(minute).as_millisecond() + 1000
        ),
    );
}

#[tokio::test]
async fn a_connection_repaired_while_the_poll_syncs_it_is_read_at_the_next_check() {
    use crate::storage::testing;
    let setup = Setup::new();
    let path = setup.dir.path().join(DATABASE_FILE);
    let connection = testing::add_connection(&path, "item-1", "sentinel-access-token");
    testing::add_account(&path, connection, "account-checking-1");
    repair_during_the_poll(&path, "item-1", "item-1", 0);
    check_with_bank(&setup, vec![complete_page()], 0).await;
    let tokens = check_with_bank_tokens(&setup, vec![complete_page()], 1).await;
    assert_eq!(tokens, ["sentinel-access-token"]);
    let tokens = check_with_bank_tokens(&setup, vec![complete_page()], 2).await;
    assert_eq!(tokens, [""; 0], "the repair was read");
}

#[tokio::test]
async fn a_connection_repaired_while_the_poll_syncs_another_is_read_at_the_next_check() {
    use crate::storage::testing;
    let setup = Setup::new();
    let path = setup.dir.path().join(DATABASE_FILE);
    let first = testing::add_connection(&path, "item-1", "sentinel-first-token");
    testing::add_account(&path, first, "account-checking-1");
    check_with_bank(&setup, vec![complete_page()], 0).await;
    let second = testing::add_connection(&path, "item-2", "sentinel-second-token");
    testing::add_account(&path, second, "account-checking-1");
    make_poll_due(&path);
    repair_during_the_poll(&path, "item-2", "item-1", 5);
    let tokens = check_with_bank_tokens(&setup, vec![complete_page()], 5).await;
    assert_eq!(tokens, ["sentinel-second-token"]);
    let tokens = check_with_bank_tokens(&setup, vec![complete_page()], 6).await;
    assert_eq!(tokens, ["sentinel-first-token"]);
}

#[tokio::test]
async fn a_failed_connection_is_tried_again_15_minutes_after_its_failure_though_a_later_poll_could_not_be_recorded()
 {
    use crate::plaid::tests::Reply;
    use crate::storage::testing;
    let setup = Setup::new();
    let path = setup.dir.path().join(DATABASE_FILE);
    let first = testing::add_connection(&path, "item-1", "sentinel-first-token");
    testing::add_account(&path, first, "account-checking-1");
    check_with_bank(&setup, vec![Reply::status(500, "{}")], 0).await;
    let second = testing::add_connection(&path, "item-2", "sentinel-second-token");
    testing::add_account(&path, second, "account-checking-1");
    make_poll_due(&path);
    execute(
        &path,
        "CREATE TRIGGER test_fail_record BEFORE UPDATE ON scheduled_jobs
         BEGIN SELECT RAISE(ABORT, 'injected failure'); END;",
    );
    let tokens = check_with_bank_tokens(&setup, vec![complete_page()], 5).await;
    assert_eq!(tokens, ["sentinel-second-token"]);
    let tokens = check_with_bank_tokens(&setup, vec![complete_page()], 15).await;
    assert_eq!(tokens, ["sentinel-first-token"]);
}

#[tokio::test]
async fn a_bank_connected_after_a_restore_is_read_at_the_next_check() {
    use crate::storage::testing;
    let setup = Setup::new();
    let path = setup.dir.path().join(DATABASE_FILE);
    check_with_bank(&setup, vec![], 1000).await;
    // The restored database holds an older run than the one the scheduler remembers.
    execute(
        &path,
        &format!(
            "UPDATE scheduled_jobs SET last_run_at = {}, next_try_at = {} WHERE name = 'bank_poll'",
            at(0).as_millisecond(),
            at(4 * 60).as_millisecond()
        ),
    );
    let connection = testing::add_connection(&path, "item-1", "sentinel-access-token");
    testing::add_account(&path, connection, "account-checking-1");
    make_poll_due(&path);
    let tokens = check_with_bank_tokens(&setup, vec![complete_page()], 1002).await;
    assert_eq!(tokens, ["sentinel-access-token"]);
}

#[tokio::test]
async fn a_bank_connected_after_a_restore_of_a_backup_with_no_poll_is_read_at_the_next_check() {
    use crate::storage::testing;
    let setup = Setup::new();
    let path = setup.dir.path().join(DATABASE_FILE);
    check_with_bank(&setup, vec![], 0).await;
    // The restored database was backed up before the first poll.
    testing::forget_jobs(&path);
    let connection = testing::add_connection(&path, "item-1", "sentinel-access-token");
    testing::add_account(&path, connection, "account-checking-1");
    make_poll_due(&path);
    let tokens = check_with_bank_tokens(&setup, vec![complete_page()], 2).await;
    assert_eq!(tokens, ["sentinel-access-token"]);
}

#[tokio::test]
async fn a_bank_connected_while_the_poll_waits_to_save_its_run_is_read_at_the_next_check() {
    use crate::storage::testing;
    let setup = Setup::new();
    let path = setup.dir.path().join(DATABASE_FILE);
    let first = testing::add_connection(&path, "item-1", "sentinel-first-token");
    testing::add_account(&path, first, "account-checking-1");
    check_with_bank_tokens(&setup, vec![complete_page()], 0).await;
    make_poll_due(&path);
    // The connect holds the write lock while the poll, which has nothing to sync, ends and waits to save its run.
    let connect = rusqlite::Connection::open(&path).unwrap();
    connect
        .execute_batch(
            "BEGIN IMMEDIATE;
             INSERT INTO provider_connections (environment, provider_item, access_token, created_batch_id)
             SELECT 'sandbox', 'item-2', 'sentinel-second-token', max(id) FROM batches;",
        )
        .unwrap();
    let (tokens, ()) = tokio::join!(check_with_bank_tokens(&setup, vec![], 1), async {
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        connect.execute_batch("COMMIT").unwrap();
    });
    assert!(tokens.is_empty());
    let tokens = check_with_bank_tokens(&setup, vec![complete_page()], 2).await;
    assert_eq!(tokens, ["sentinel-second-token"]);
}

/// Makes every later write of the bank poll's run fail. A connect or a repair can still make the poll due.
fn fail_to_record_the_poll(path: &Path) {
    execute(
        path,
        "CREATE TRIGGER test_fail_first_record BEFORE INSERT ON scheduled_jobs WHEN NEW.name = 'bank_poll'
         BEGIN SELECT RAISE(ABORT, 'injected failure'); END;
         CREATE TRIGGER test_fail_record BEFORE UPDATE OF last_run_at ON scheduled_jobs WHEN NEW.name = 'bank_poll'
         BEGIN SELECT RAISE(ABORT, 'injected failure'); END;",
    );
}

#[tokio::test]
async fn a_bank_connected_after_a_poll_that_could_not_be_recorded_is_read_at_the_next_check() {
    use crate::storage::testing;
    let setup = Setup::new();
    let path = setup.dir.path().join(DATABASE_FILE);
    check_with_bank(&setup, vec![], 0).await;
    fail_to_record_the_poll(&path);
    check_with_bank(&setup, vec![], 4 * 60).await;
    assert_eq!(setup.job(Job::BankPoll).await.unwrap().last_run_at, at(0));
    let connection = testing::add_connection(&path, "item-1", "sentinel-access-token");
    testing::add_account(&path, connection, "account-checking-1");
    make_poll_due(&path);
    let tokens = check_with_bank_tokens(&setup, vec![complete_page()], 4 * 60 + 1).await;
    assert_eq!(tokens, ["sentinel-access-token"]);
}

#[tokio::test]
async fn a_poll_that_could_save_nothing_is_not_repeated_before_15_minutes() {
    use crate::plaid::tests::Reply;
    use crate::storage::testing;
    let setup = Setup::new();
    let path = setup.dir.path().join(DATABASE_FILE);
    let connection = testing::add_connection(&path, "item-1", "sentinel-access-token");
    testing::add_account(&path, connection, "account-checking-1");
    fail_to_record_the_poll(&path);
    execute(
        &path,
        "CREATE TRIGGER test_fail_sync_error BEFORE UPDATE OF last_error ON provider_connections
         BEGIN SELECT RAISE(ABORT, 'injected failure'); END;",
    );
    for (minute, tokens) in [
        (0, vec!["sentinel-access-token"]),
        (1, vec![]),
        (14, vec![]),
        (15, vec!["sentinel-access-token"]),
    ] {
        let failed = vec![Reply::status(500, "{}")];
        let sent = check_with_bank_tokens(&setup, failed, minute).await;
        assert_eq!(sent, tokens, "at minute {minute}");
    }
    assert_eq!(setup.job(Job::BankPoll).await, None);
    assert_eq!(testing::connection(&path, connection).last_error, None);
}

#[tokio::test]
async fn a_connection_that_waits_for_a_repair_brings_no_poll_forward() {
    use crate::plaid::tests::{Reply, fixture};
    use crate::storage::testing;
    let setup = Setup::new();
    let path = setup.dir.path().join(DATABASE_FILE);
    let connection = testing::add_connection(&path, "item-1", "sentinel-access-token");
    testing::add_account(&path, connection, "account-checking-1");
    let login_required = Reply::status(400, fixture("error_item_login_required.json"));
    check_with_bank(&setup, vec![login_required], 0).await;
    let record = setup.job(Job::BankPoll).await.unwrap();
    assert!(!record.last_ok);
    assert_eq!(record.next_try_at, at(4 * 60));
}

#[tokio::test]
async fn a_bank_connected_after_a_first_poll_that_could_not_be_recorded_is_read_at_the_next_check()
{
    use crate::storage::testing;
    let setup = Setup::new();
    let path = setup.dir.path().join(DATABASE_FILE);
    fail_to_record_the_poll(&path);
    check_with_bank(&setup, vec![], 0).await;
    assert_eq!(setup.job(Job::BankPoll).await, None);
    let connection = testing::add_connection(&path, "item-1", "sentinel-access-token");
    testing::add_account(&path, connection, "account-checking-1");
    make_poll_due(&path);
    let tokens = check_with_bank_tokens(&setup, vec![complete_page()], 2).await;
    assert_eq!(tokens, ["sentinel-access-token"]);
    let tokens = check_with_bank_tokens(&setup, vec![complete_page()], 3).await;
    assert_eq!(tokens, [""; 0], "a bank that was read is not read again");
}

/// A stored bookmark that is not text, so the connections cannot be read.
const UNREADABLE: &str = "UPDATE provider_connections SET cursor = CAST(x'ff' AS TEXT)";

#[tokio::test]
async fn a_bank_connected_while_a_poll_that_could_not_read_the_connections_waits_to_save_its_run_is_read_at_the_next_check()
 {
    use crate::storage::testing;
    let setup = Setup::new();
    let path = setup.dir.path().join(DATABASE_FILE);
    let first = testing::add_connection(&path, "item-1", "sentinel-first-token");
    testing::add_account(&path, first, "account-checking-1");
    check_with_bank_tokens(&setup, vec![complete_page()], 0).await;
    execute(&path, UNREADABLE);
    make_poll_due(&path);
    // The connect holds the write lock while the poll fails to read the connections and waits to save its run. The connections can be read again once the connect is saved.
    let connect = rusqlite::Connection::open(&path).unwrap();
    connect
        .execute_batch(&format!(
            "BEGIN IMMEDIATE;
             UPDATE provider_connections SET cursor = 'bookmark';
             INSERT INTO provider_connections (environment, provider_item, access_token, created_batch_id)
             SELECT 'sandbox', 'item-2', 'sentinel-second-token', max(id) FROM batches;
             UPDATE scheduled_jobs SET next_try_at = {} WHERE name = 'bank_poll';",
            at(1).as_millisecond() + 100
        ))
        .unwrap();
    let (tokens, ()) = tokio::join!(check_with_bank_tokens(&setup, vec![], 1), async {
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        connect.execute_batch("COMMIT").unwrap();
    });
    assert!(tokens.is_empty());
    let record = setup.job(Job::BankPoll).await.unwrap();
    assert!(!record.last_ok, "the poll could not read the connections");
    let tokens = check_with_bank_tokens(&setup, vec![complete_page()], 2).await;
    assert_eq!(tokens, ["sentinel-second-token"]);
}

#[tokio::test]
async fn a_poll_that_cannot_read_the_connections_is_tried_again_15_minutes_later() {
    use crate::storage::testing;
    let setup = Setup::new();
    let path = setup.dir.path().join(DATABASE_FILE);
    let connection = testing::add_connection(&path, "item-1", "sentinel-access-token");
    testing::add_account(&path, connection, "account-checking-1");
    execute(&path, UNREADABLE);
    check_with_bank(&setup, vec![], 0).await;
    let record = setup.job(Job::BankPoll).await.unwrap();
    assert!(!record.last_ok);
    assert_eq!(record.next_try_at, at(15));

    // The next one cannot be recorded either, so only the scheduler's memory holds the poll back.
    fail_to_record_the_poll(&path);
    check_with_bank(&setup, vec![], 15).await;
    execute(
        &path,
        "DROP TRIGGER test_fail_first_record; DROP TRIGGER test_fail_record;",
    );
    check_with_bank(&setup, vec![], 29).await;
    let record = setup.job(Job::BankPoll).await.unwrap();
    assert_eq!(record.last_run_at, at(0), "not tried before 15 minutes");
    check_with_bank(&setup, vec![], 30).await;
    let record = setup.job(Job::BankPoll).await.unwrap();
    assert_eq!(record.last_run_at, at(30));
}

#[tokio::test]
async fn a_backup_that_could_not_be_recorded_over_an_earlier_run_is_not_repeated() {
    let setup = Setup::new();
    check(&setup, &setup.backups(), 0).await;
    execute(
        &setup.dir.path().join(DATABASE_FILE),
        "CREATE TRIGGER test_fail_record BEFORE UPDATE ON scheduled_jobs
         BEGIN SELECT RAISE(ABORT, 'injected failure'); END;",
    );
    for minute in [DAY, DAY + 1, DAY + 2] {
        check(&setup, &setup.backups(), minute).await;
    }
    assert_eq!(setup.backup_count(), 2);
}

#[tokio::test]
async fn an_unrecorded_poll_is_tried_again_after_15_minutes_though_no_connection_is_due() {
    let setup = Setup::new();
    let path = setup.dir.path().join(DATABASE_FILE);
    fail_to_record_the_poll(&path);
    check_with_bank(&setup, vec![], 0).await;
    execute(
        &path,
        "DROP TRIGGER test_fail_first_record; DROP TRIGGER test_fail_record;",
    );
    check_with_bank(&setup, vec![], 14).await;
    assert_eq!(setup.job(Job::BankPoll).await, None);
    check_with_bank(&setup, vec![], 15).await;
    assert_eq!(setup.job(Job::BankPoll).await.unwrap().last_run_at, at(15));
}

#[tokio::test]
async fn an_unrecorded_poll_runs_again_when_the_clock_is_set_back_before_it() {
    use crate::storage::testing;
    let setup = Setup::new();
    let path = setup.dir.path().join(DATABASE_FILE);
    let connection = testing::add_connection(&path, "item-1", "sentinel-access-token");
    testing::add_account(&path, connection, "account-checking-1");
    fail_to_record_the_poll(&path);
    let tokens = check_with_bank_tokens(&setup, vec![complete_page()], 1000).await;
    assert_eq!(tokens, ["sentinel-access-token"]);
    let tokens = check_with_bank_tokens(&setup, vec![complete_page()], 0).await;
    assert_eq!(tokens, ["sentinel-access-token"]);
}

#[tokio::test]
async fn a_bank_connected_while_another_fails_in_the_poll_is_read_at_the_next_check() {
    use crate::plaid::tests::Reply;
    use crate::storage::testing;
    let setup = Setup::new();
    let path = setup.dir.path().join(DATABASE_FILE);
    let first = testing::add_connection(&path, "item-1", "sentinel-first-token");
    testing::add_account(&path, first, "account-checking-1");
    execute(
        &path,
        "CREATE TRIGGER test_connect AFTER UPDATE OF last_error ON provider_connections WHEN NEW.provider_item = 'item-1' AND NEW.last_error IS NOT NULL
         BEGIN
             INSERT INTO provider_connections (environment, provider_item, access_token, created_batch_id)
             VALUES ('sandbox', 'item-2', 'sentinel-second-token', NEW.created_batch_id);
         END;",
    );
    let tokens = check_with_bank_tokens(&setup, vec![Reply::status(500, "{}")], 0).await;
    assert_eq!(tokens, ["sentinel-first-token"]);
    let tokens = check_with_bank_tokens(&setup, vec![complete_page()], 1).await;
    assert_eq!(tokens, ["sentinel-second-token"]);
}

#[tokio::test]
async fn a_failed_connection_is_tried_again_15_minutes_later_though_the_stored_poll_lies_after_an_unrecorded_one()
 {
    use crate::plaid::tests::Reply;
    use crate::storage::testing;
    let setup = Setup::new();
    let path = setup.dir.path().join(DATABASE_FILE);
    check_with_bank(&setup, vec![], 100).await;
    let connection = testing::add_connection(&path, "item-1", "sentinel-access-token");
    testing::add_account(&path, connection, "account-checking-1");
    fail_to_record_the_poll(&path);
    // The clock is set back 10 minutes, and the poll that then runs cannot be recorded.
    let tokens = check_with_bank_tokens(&setup, vec![Reply::status(500, "{}")], 90).await;
    assert_eq!(tokens, ["sentinel-access-token"]);
    let tokens = check_with_bank_tokens(&setup, vec![complete_page()], 104).await;
    assert_eq!(tokens, [""; 0], "not tried before 15 minutes");
    let tokens = check_with_bank_tokens(&setup, vec![complete_page()], 105).await;
    assert_eq!(tokens, ["sentinel-access-token"]);
}

#[tokio::test]
async fn an_optimize_whose_stored_run_is_gone_is_not_repeated_until_its_next_day() {
    use crate::storage::testing;
    let setup = Setup::new();
    let path = setup.dir.path().join(DATABASE_FILE);
    check(&setup, &setup.backups(), 0).await;
    testing::forget_jobs(&path);
    for minute in [1, 15, DAY - 1] {
        check(&setup, &setup.backups(), minute).await;
        assert_eq!(setup.job(Job::Optimize).await, None);
    }
    check(&setup, &setup.backups(), DAY).await;
    assert_eq!(setup.job(Job::Optimize).await.unwrap().last_run_at, at(DAY));
}
