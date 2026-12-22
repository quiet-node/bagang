//! The scheduler (ADR-0015 decisions 6 to 8, ADR-0023 decision 12): about once a minute it compares each job's stored state with the real clock and runs the jobs that are due, one at a time.

use crate::plaid::{Bank, PlaidClient};
use crate::storage::{Database, JOBS, Job, JobRecord, PolledConnection, RETRY, StorageError, due};
use jiff::{SignedDuration, Timestamp};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

/// How often the scheduler checks for a due job.
pub(crate) const CHECK: Duration = Duration::from_secs(60);

/// Checks every `every` until `stop` completes, reading the clock at each check. A job that is running when `stop` completes runs to its end first. A check missed while the machine slept is not made up: the next one runs each job that fell due once. The bank poll runs only while `bank` holds a Plaid client, and each check uses the client of the keys stored last.
pub(crate) async fn run(
    database: Arc<Database>,
    backups: PathBuf,
    bank: Arc<Bank>,
    every: Duration,
    stop: impl Future<Output = ()>,
) {
    let mut checks = tokio::time::interval(every);
    checks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    tokio::pin!(stop);
    let mut runs = Runs::default();
    loop {
        tokio::select! {
            _ = checks.tick() => {}
            () = &mut stop => return,
        }
        let client = bank.client();
        run_due(
            &database,
            &backups,
            client.as_deref(),
            &mut runs,
            Timestamp::now(),
        )
        .await;
    }
}

/// The scheduler's own memory of each job's last run: when it ran, and when it is next tried. It holds a job back when the stored state misses that run, so a run whose record could not be written is not repeated at the next check. A next try stored after that run, such as a connect sets, still counts. A bank poll is remembered only when its record could not be written: otherwise the stored state alone decides, so a connect after a restore is read at the next check.
#[derive(Debug, Default)]
pub(crate) struct Runs([Option<Ran>; JOBS.len()]);

#[derive(Clone, Copy, Debug)]
struct Ran {
    at: Timestamp,
    next_try: Timestamp,
}

impl Runs {
    /// Whether this memory lets `job`, stored as `record`, run at `now`: it remembers no run, its next try has come, its last run lies in the future, or a next try set after that run is stored and has come.
    fn allow(&self, job: Job, record: Option<&JobRecord>, now: Timestamp) -> bool {
        self.0[index(job)].is_none_or(|ran| {
            ran.at > now
                || now >= ran.next_try
                || record
                    .is_some_and(|record| record.next_try_at > ran.at && now >= record.next_try_at)
        })
    }

    /// Remembers a run of `job` at `at`, next tried `wait` later, or forgets its last run when `wait` is `None`.
    fn remember(&mut self, job: Job, at: Timestamp, wait: Option<SignedDuration>) {
        self.0[index(job)] = wait.map(|wait| Ran {
            at,
            next_try: at.checked_add(wait).unwrap_or(Timestamp::MAX),
        });
    }
}

/// The position of `job` in [`JOBS`].
fn index(job: Job) -> usize {
    match job {
        Job::Backup => 0,
        Job::Optimize => 1,
        Job::BankPoll => 2,
    }
}

/// Runs, in order, each job that is due at `now`, and records its result in the database and in `runs`. A failure is recorded and logged; it never stops the other jobs. Nothing runs while the database is newer than this engine. The bank poll runs only with `bank`, a Plaid client: with none, no Plaid keys are stored, so no connection exists.
pub(crate) async fn run_due(
    database: &Database,
    backups: &Path,
    bank: Option<&PlaidClient>,
    runs: &mut Runs,
    now: Timestamp,
) {
    // A database newer than this engine has no connection open, and no job runs until a restore replaces it.
    if database.newer().is_some() {
        return;
    }
    for job in JOBS {
        let record = match database.read(move |reader| reader.job(job)).await {
            Ok(Ok(record)) => record,
            Ok(Err(error)) => {
                tracing::error!(reason = %sources(&error), "a scheduled job's state could not be read");
                continue;
            }
            Err(error) => {
                tracing::error!(reason = %error, "a scheduled job's state could not be read");
                continue;
            }
        };
        if !due(record.as_ref(), now) || !runs.allow(job, record.as_ref(), now) {
            continue;
        }
        let wait = match job {
            Job::Backup => match database.backup(backups, now).await {
                Ok(_) => Some(job.every()),
                Err(error) => {
                    tracing::warn!(reason = %sources(&error), "the daily backup failed");
                    Some(RETRY)
                }
            },
            Job::Optimize if optimize(database, now).await => Some(job.every()),
            Job::Optimize => Some(RETRY),
            Job::BankPoll => match bank {
                Some(client) => bank_poll(database, client, now).await,
                None => continue,
            },
        };
        runs.remember(job, now, wait);
    }
}

/// Runs the daily `PRAGMA optimize`, records it, and returns whether it succeeded.
async fn optimize(database: &Database, now: Timestamp) -> bool {
    let outcome = match database.optimize().await {
        Ok(Ok(())) => Ok(()),
        Ok(Err(error)) => Err(error),
        Err(error) => Err(StorageError::Internal(Box::new(error))),
    };
    if let Err(error) = &outcome {
        tracing::error!(reason = %sources(error), "the daily optimize failed");
    }
    let ok = outcome.is_ok();
    database
        .record_run(
            Job::Optimize,
            now,
            outcome.map_err(|error| error.to_string()),
        )
        .await;
    ok
}

/// Runs the bank poll and records it. The next poll is when the first connection is due, or 15 minutes later when the connections could not be read. Returns `None` when the run was recorded, and otherwise how long the scheduler waits before the next poll: until the first connection is due, and at most 15 minutes.
async fn bank_poll(
    database: &Database,
    client: &PlaidClient,
    now: Timestamp,
) -> Option<SignedDuration> {
    let reports = match crate::sync::poll(database, client, now).await {
        Ok(reports) => reports,
        Err(reason) => {
            let recorded = database.record_run(Job::BankPoll, now, Err(reason)).await;
            return (!recorded).then_some(RETRY);
        }
    };
    let failed = reports.iter().filter(|report| report.failed()).count();
    let outcome = if failed == 0 {
        Ok(())
    } else {
        Err(format!(
            "{failed} of {} bank connections failed to sync",
            reports.len()
        ))
    };
    let next = Arc::new(move |connections: &[PolledConnection]| {
        crate::sync::next_poll_in(connections, now, &reports)
    });
    let stored_next = Arc::clone(&next);
    let recorded = database
        .record_poll(now, outcome, move |connections| stored_next(connections))
        .await;
    if recorded {
        return None;
    }
    let connections = database.read(|reader| reader.connections_to_poll()).await;
    Some(match connections {
        Ok(Ok(connections)) => next(&connections).min(RETRY),
        _ => RETRY,
    })
}

/// An error and each of its sources, for the log.
pub(crate) fn sources(error: &dyn std::error::Error) -> String {
    let mut text = error.to_string();
    let mut source = error.source();
    while let Some(next) = source {
        text.push_str(": ");
        text.push_str(&next.to_string());
        source = next.source();
    }
    text
}

#[cfg(test)]
mod tests;
