//! The scheduler (ADR-0015 decisions 6 to 8, ADR-0023 decision 12): about once a minute it compares each job's stored state with the real clock and runs the jobs that are due, one at a time.

use crate::storage::{Database, JOBS, Job, StorageError, due};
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
    loop {
        tokio::select! {
            _ = checks.tick() => {}
            () = &mut stop => return,
        }
        run_due(&database, &backups, Timestamp::now()).await;
    }
}

/// Runs, in order, each job that is due at `now`, and records its result. A failure is recorded and logged; it never stops the other jobs. Nothing runs while the database is newer than this engine.
pub(crate) async fn run_due(database: &Database, backups: &Path, now: Timestamp) {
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
        if !due(record.as_ref(), now) {
            continue;
        }
        match job {
            Job::Backup => {
                if let Err(error) = database.backup(backups, now).await {
                    tracing::warn!(reason = %sources(&error), "the daily backup failed");
                }
            }
            Job::Optimize => optimize(database, now).await,
        }
    }
}

/// Runs the daily `PRAGMA optimize` and records it.
async fn optimize(database: &Database, now: Timestamp) {
    let outcome = match database.optimize().await {
        Ok(Ok(())) => Ok(()),
        Ok(Err(error)) => Err(error),
        Err(error) => Err(StorageError::Internal(Box::new(error))),
    };
    if let Err(error) = &outcome {
        tracing::error!(reason = %sources(error), "the daily optimize failed");
    }
    let outcome = outcome.map_err(|error| error.to_string());
    match database.record_job(Job::Optimize, now, outcome).await {
        Ok(Ok(())) => {}
        Ok(Err(error)) => {
            tracing::error!(reason = %sources(&error), "a scheduled job's run could not be recorded");
        }
        Err(error) => {
            tracing::error!(reason = %error, "a scheduled job's run could not be recorded");
        }
    }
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
