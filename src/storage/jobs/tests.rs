use super::{Failure, JOBS, Job, JobRecord, RETRY, due};
use crate::storage::{DATABASE_FILE, Database, Opened, open};
use jiff::{SignedDuration, Timestamp};

fn at(minutes: i64) -> Timestamp {
    Timestamp::from_millisecond(1_765_000_000_000).unwrap() + SignedDuration::from_mins(minutes)
}

fn ready(dir: &tempfile::TempDir) -> Database {
    match open(&dir.path().join(DATABASE_FILE)).unwrap() {
        Opened::Ready(database) => database,
        Opened::Newer(newer) => panic!("{newer}"),
    }
}

fn stored(database: &Database, job: Job) -> Option<JobRecord> {
    database
        .read(move |reader| reader.job(job))
        .blocking_recv()
        .unwrap()
        .unwrap()
}

fn record(last_run: i64, next_try: i64) -> JobRecord {
    JobRecord {
        last_run_at: at(last_run),
        last_ok: true,
        last_ok_at: Some(at(last_run)),
        last_failure: None,
        next_try_at: at(next_try),
    }
}

#[test]
fn a_job_that_never_ran_is_due() {
    assert!(due(None, at(0)));
}

#[test]
fn a_job_is_due_once_its_next_try_has_come_and_not_before() {
    let record = record(0, 60);
    assert!(!due(Some(&record), at(1)));
    assert!(!due(Some(&record), at(59)));
    assert!(due(Some(&record), at(60)));
    assert!(due(Some(&record), at(61)));
}

#[test]
fn a_last_run_in_the_future_counts_as_due() {
    let record = record(120, 120 + 24 * 60);
    assert!(due(Some(&record), at(0)));
}

#[test]
fn every_job_has_a_name_of_its_own_and_its_own_interval() {
    let names: std::collections::BTreeSet<_> = JOBS.iter().map(|job| job.name()).collect();
    assert_eq!(names.len(), JOBS.len());
    assert_eq!(Job::Backup.name(), "backup");
    assert_eq!(Job::Optimize.name(), "optimize");
    assert_eq!(Job::BankPoll.name(), "bank_poll");
    assert_eq!(Job::Backup.every(), SignedDuration::from_hours(24));
    assert_eq!(Job::Optimize.every(), SignedDuration::from_hours(24));
    assert_eq!(Job::BankPoll.every(), SignedDuration::from_hours(4));
    assert_eq!(RETRY, SignedDuration::from_mins(15));
}

#[test]
fn a_job_that_never_ran_has_no_record() {
    let dir = tempfile::tempdir().unwrap();
    let database = ready(&dir);
    assert_eq!(stored(&database, Job::Backup), None);
}

#[test]
fn a_run_that_succeeds_is_next_tried_a_day_later() {
    let dir = tempfile::tempdir().unwrap();
    let database = ready(&dir);
    database
        .record_job(Job::Backup, at(0), Ok(()))
        .blocking_recv()
        .unwrap()
        .unwrap();
    assert_eq!(
        stored(&database, Job::Backup),
        Some(JobRecord {
            last_run_at: at(0),
            last_ok: true,
            last_ok_at: Some(at(0)),
            last_failure: None,
            next_try_at: at(24 * 60),
        })
    );
    assert_eq!(stored(&database, Job::Optimize), None);
}

#[test]
fn a_run_that_fails_is_tried_again_15_minutes_later_and_keeps_the_last_success() {
    let dir = tempfile::tempdir().unwrap();
    let database = ready(&dir);
    let run = |minute, outcome| {
        database
            .record_job(Job::Backup, at(minute), outcome)
            .blocking_recv()
            .unwrap()
            .unwrap();
    };
    run(0, Ok(()));
    run(
        24 * 60,
        Err("the backups folder /Volumes/b cannot be reached".to_owned()),
    );
    let failure = Failure {
        at: at(24 * 60),
        reason: "the backups folder /Volumes/b cannot be reached".to_owned(),
    };
    assert_eq!(
        stored(&database, Job::Backup),
        Some(JobRecord {
            last_run_at: at(24 * 60),
            last_ok: false,
            last_ok_at: Some(at(0)),
            last_failure: Some(failure.clone()),
            next_try_at: at(24 * 60 + 15),
        })
    );
    run(24 * 60 + 15, Ok(()));
    assert_eq!(
        stored(&database, Job::Backup),
        Some(JobRecord {
            last_run_at: at(24 * 60 + 15),
            last_ok: true,
            last_ok_at: Some(at(24 * 60 + 15)),
            last_failure: Some(failure),
            next_try_at: at(2 * 24 * 60 + 15),
        })
    );
}

#[test]
fn optimize_runs_on_the_write_connection() {
    let dir = tempfile::tempdir().unwrap();
    let database = ready(&dir);
    database.optimize().blocking_recv().unwrap().unwrap();
}

#[test]
fn a_run_that_began_before_the_job_was_made_due_keeps_that_time() {
    let dir = tempfile::tempdir().unwrap();
    let database = ready(&dir);
    let record = |minute: i64, outcome: Result<(), String>| {
        database
            .record_job(Job::BankPoll, at(minute), outcome)
            .blocking_recv()
            .unwrap()
            .unwrap();
    };
    record(0, Ok(()));
    crate::storage::testing::make_poll_due(&dir.path().join(DATABASE_FILE), at(6));
    record(5, Ok(()));
    assert_eq!(
        stored(&database, Job::BankPoll).unwrap().next_try_at,
        at(6),
        "a run at minute 5 does not push back the time set at minute 6"
    );
    record(6, Ok(()));
    assert_eq!(
        stored(&database, Job::BankPoll).unwrap().next_try_at,
        at(6 + 4 * 60),
        "a run at the time it was made due is a normal run"
    );
    record(7, Err("failed".to_owned()));
    assert_eq!(
        stored(&database, Job::BankPoll).unwrap().next_try_at,
        at(7 + 15)
    );
}
