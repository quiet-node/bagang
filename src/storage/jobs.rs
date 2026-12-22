//! Scheduled jobs as stored (ADR-0023 decision 12, ADR-0015 decisions 7 and 8): each job's last run, its result, and when it is next tried.
//!
//! A run is the engine's own bookkeeping, not a change to the owner's records, so it writes no batch and no journal entry.

use super::{Database, PolledConnection, Reader, Reply, StorageError};
use jiff::{SignedDuration, Timestamp};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};

/// A job the scheduler runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Job {
    /// The daily backup (ADR-0017 decision 13).
    Backup,
    /// `PRAGMA optimize` on the write connection, once a day (ADR-0011 decision 6).
    Optimize,
    /// The bank poll: a sync of the bank connections that are due, run again when the first one is due and at the latest every 4 hours (ADR-0013 decision 8).
    BankPoll,
}

/// Every job, in the order a check runs them.
pub(crate) const JOBS: [Job; 3] = [Job::Backup, Job::Optimize, Job::BankPoll];

/// A job that failed is due again this long after it failed. The bank poll is the exception: it is due again when its first connection is, and this is how long a connection that failed waits (ADR-0015 decision 8, ADR-0013 decision 8).
pub(crate) const RETRY: SignedDuration = SignedDuration::from_mins(15);

impl Job {
    /// The name stored in the table. A released name is never changed.
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Backup => "backup",
            Self::Optimize => "optimize",
            Self::BankPoll => "bank_poll",
        }
    }

    /// How long after a run that succeeded the job is due again. For the bank poll this is the longest wait: it runs again when its first connection is due.
    pub(crate) fn every(self) -> SignedDuration {
        match self {
            Self::Backup | Self::Optimize => SignedDuration::from_hours(24),
            Self::BankPoll => SignedDuration::from_hours(4),
        }
    }
}

/// A job's last failure: when, and why, in words that name no secret.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Failure {
    pub(crate) at: Timestamp,
    pub(crate) reason: String,
}

/// A job's stored state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct JobRecord {
    pub(crate) last_run_at: Timestamp,
    pub(crate) last_ok: bool,
    pub(crate) last_ok_at: Option<Timestamp>,
    pub(crate) last_failure: Option<Failure>,
    pub(crate) next_try_at: Timestamp,
}

/// Whether a job is due at `now`: one that never ran, one whose next try has come, and one whose last run lies in the future, because the clock was set back (ADR-0015 decision 7).
pub(crate) fn due(record: Option<&JobRecord>, now: Timestamp) -> bool {
    record.is_none_or(|record| record.last_run_at > now || now >= record.next_try_at)
}

impl Reader<'_> {
    /// The stored state of `job`, or `None` when it never ran.
    pub(crate) fn job(&self, job: Job) -> Result<Option<JobRecord>, StorageError> {
        let row = self
            .conn
            .query_row(
                "SELECT last_run_at, last_result, last_ok_at, last_failure_at, last_failure, next_try_at
                 FROM scheduled_jobs WHERE name = ?1",
                params![job.name()],
                |row| {
                    Ok(RawJob {
                        last_run_at: row.get(0)?,
                        last_result: row.get(1)?,
                        last_ok_at: row.get(2)?,
                        last_failure_at: row.get(3)?,
                        last_failure: row.get(4)?,
                        next_try_at: row.get(5)?,
                    })
                },
            )
            .optional()?;
        row.map(RawJob::into_record).transpose()
    }
}

impl Database {
    /// Records a run of `job` at `at`: its result, and its next try, the job's period later after a success and [`RETRY`] later after a failure. A failure keeps the time of the last success, and a success keeps the last failure.
    pub(crate) fn record_job(
        &self,
        job: Job,
        at: Timestamp,
        outcome: Result<(), String>,
    ) -> Reply<Result<(), StorageError>> {
        let wait = if outcome.is_ok() { job.every() } else { RETRY };
        self.record_with(job, at, outcome, move |_| wait)
    }

    /// Records a run as [`Database::record_job`] does, with the next try as long after `at` as `wait` answers. `wait` reads the database inside the transaction that records the run, so no other change falls between what it reads and the record.
    fn record_with(
        &self,
        job: Job,
        at: Timestamp,
        outcome: Result<(), String>,
        wait: impl FnOnce(&Reader<'_>) -> SignedDuration + Send + 'static,
    ) -> Reply<Result<(), StorageError>> {
        let (reply, receiver) = tokio::sync::oneshot::channel();
        self.writer.submit(Box::new(move |conn| {
            let _ = reply.send(record(conn, job, at, outcome, wait));
        }));
        receiver
    }

    /// Records a run as [`Database::record_job`] does, and logs a failure to record it: the job itself has run either way.
    pub(crate) async fn record_run(&self, job: Job, at: Timestamp, outcome: Result<(), String>) {
        log_unrecorded(job, self.record_job(job, at, outcome).await);
    }

    /// Records a bank poll at `at` as [`Database::record_run`] does, whatever its result with the next try as long after `at` as `wait` answers for the connections stored then, or [`RETRY`] later when they cannot be read. A connect or a repair is saved either before this record, so `wait` sees it, or after it, so it makes the poll due itself. Returns whether the run was recorded.
    pub(crate) async fn record_poll(
        &self,
        at: Timestamp,
        outcome: Result<(), String>,
        wait: impl FnOnce(&[PolledConnection]) -> SignedDuration + Send + 'static,
    ) -> bool {
        let recorded = self
            .record_with(Job::BankPoll, at, outcome, |reader| {
                reader
                    .connections_to_poll()
                    .map_or(RETRY, |connections| wait(&connections))
            })
            .await;
        log_unrecorded(Job::BankPoll, recorded)
    }

    /// Runs `PRAGMA optimize` on the write connection (ADR-0011 decision 6).
    pub(crate) fn optimize(&self) -> Reply<Result<(), StorageError>> {
        let (reply, receiver) = tokio::sync::oneshot::channel();
        self.writer.submit(Box::new(move |conn| {
            let _ = reply.send(
                conn.execute_batch("PRAGMA optimize")
                    .map_err(StorageError::from),
            );
        }));
        receiver
    }
}

/// Logs that a run of `job` could not be recorded, when `recorded` says so. Returns whether it was recorded.
fn log_unrecorded(
    job: Job,
    recorded: Result<Result<(), StorageError>, tokio::sync::oneshot::error::RecvError>,
) -> bool {
    let reason = match recorded {
        Ok(Ok(())) => return true,
        Ok(Err(error)) => format!("{error:?}"),
        Err(error) => error.to_string(),
    };
    tracing::error!(reason = %reason, op = job.name(), "a scheduled job's run could not be recorded");
    false
}

/// A job's row before its times are checked.
struct RawJob {
    last_run_at: i64,
    last_result: String,
    last_ok_at: Option<i64>,
    last_failure_at: Option<i64>,
    last_failure: Option<String>,
    next_try_at: i64,
}

impl RawJob {
    fn into_record(self) -> Result<JobRecord, StorageError> {
        let failure = match (self.last_failure_at, self.last_failure) {
            (Some(at), Some(reason)) => Some(Failure {
                at: time(at)?,
                reason,
            }),
            _ => None,
        };
        Ok(JobRecord {
            last_run_at: time(self.last_run_at)?,
            last_ok: self.last_result == "ok",
            last_ok_at: self.last_ok_at.map(time).transpose()?,
            last_failure: failure,
            next_try_at: time(self.next_try_at)?,
        })
    }
}

fn time(millis: i64) -> Result<Timestamp, StorageError> {
    Timestamp::from_millisecond(millis).map_err(|error| StorageError::Internal(Box::new(error)))
}

/// Makes `job` due inside the open transaction `tx`, whatever the clock says then or later: its next try is no later than its last run. A job that never ran is due already.
pub(super) fn make_due(tx: &rusqlite::Transaction<'_>, job: Job) -> Result<(), StorageError> {
    tx.execute(
        "UPDATE scheduled_jobs SET next_try_at = last_run_at WHERE name = ?1",
        [job.name()],
    )?;
    Ok(())
}

/// Writes a run of `job`, next tried as long after `at` as `wait` answers, in one immediate transaction on the write connection.
fn record(
    conn: &mut Connection,
    job: Job,
    at: Timestamp,
    outcome: Result<(), String>,
    wait: impl FnOnce(&Reader<'_>) -> SignedDuration,
) -> Result<(), StorageError> {
    let (result, failure) = match outcome {
        Ok(()) => ("ok", None),
        Err(reason) => ("failed", Some(reason)),
    };
    let run = at.as_millisecond();
    let ok_at = failure.is_none().then_some(run);
    let failure_at = failure.is_some().then_some(run);
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let next = at
        .checked_add(wait(&Reader { conn: &tx }))
        .map_err(|error| StorageError::Internal(Box::new(error)))?;
    tx.execute(
        "INSERT INTO scheduled_jobs
             (name, last_run_at, last_result, last_ok_at, last_failure_at, last_failure, next_try_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
         ON CONFLICT (name) DO UPDATE SET
             last_run_at = excluded.last_run_at,
             last_result = excluded.last_result,
             last_ok_at = coalesce(excluded.last_ok_at, last_ok_at),
             last_failure_at = coalesce(excluded.last_failure_at, last_failure_at),
             last_failure = coalesce(excluded.last_failure, last_failure),
             next_try_at = excluded.next_try_at",
        params![
            job.name(),
            run,
            result,
            ok_at,
            failure_at,
            failure,
            next.as_millisecond()
        ],
    )?;
    tx.commit()?;
    Ok(())
}

#[cfg(test)]
mod tests;
