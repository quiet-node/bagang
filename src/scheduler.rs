//! The scheduler (ADR-0015 decisions 6 to 8, ADR-0023 decision 12): about once a minute it compares each job's stored state with the real clock and runs the jobs that are due, one at a time.

use crate::storage::{Database, JOBS, Job, RETRY, StorageError, due};
use jiff::Timestamp;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

/// How often the scheduler checks for a due job.
pub(crate) const CHECK: Duration = Duration::from_secs(60);

/// Checks every `every` until `stop` completes, reading the clock at each check. A job that is running when `stop` completes runs to its end first. A check missed while the machine slept is not made up: the next one runs each job that fell due once.
pub(crate) async fn run(
    database: Arc<Database>,
    backups: PathBuf,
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
        run_due(&database, &backups, &mut runs, Timestamp::now()).await;
    }
}

/// The scheduler's own memory of each job's last run: when it ran, and when it is next tried. A job runs only when both its stored state and this memory say it is due, so a run whose record could not be written is not repeated at the next check.
#[derive(Debug, Default)]
pub(crate) struct Runs([Option<Ran>; JOBS.len()]);

#[derive(Clone, Copy, Debug)]
struct Ran {
    at: Timestamp,
    next_try: Timestamp,
}

impl Runs {
    /// Whether this memory lets `job` run at `now`: it never ran since the start, its next try has come, or its last run lies in the future.
    fn allow(&self, job: Job, now: Timestamp) -> bool {
        self.0[index(job)].is_none_or(|ran| ran.at > now || now >= ran.next_try)
    }

    /// Remembers a run of `job` at `at`, next tried `every` later after a success and [`RETRY`] later after a failure.
    fn remember(&mut self, job: Job, at: Timestamp, ok: bool) {
        let wait = if ok { job.every() } else { RETRY };
        self.0[index(job)] = Some(Ran {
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
    }
}

/// Runs, in order, each job that is due at `now`, and records its result in the database and in `runs`. A failure is recorded and logged; it never stops the other jobs. Nothing runs while the database is newer than this engine.
pub(crate) async fn run_due(database: &Database, backups: &Path, runs: &mut Runs, now: Timestamp) {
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
        if !due(record.as_ref(), now) || !runs.allow(job, now) {
            continue;
        }
        let ok = match job {
            Job::Backup => match database.backup(backups, now).await {
                Ok(_) => true,
                Err(error) => {
                    tracing::warn!(reason = %sources(&error), "the daily backup failed");
                    false
                }
            },
            Job::Optimize => optimize(database, now).await,
        };
        runs.remember(job, now, ok);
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

/// An error and each of its sources, for the log.
fn sources(error: &dyn std::error::Error) -> String {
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
