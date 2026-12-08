//! The scheduler (ADR-0015 decisions 6 to 8, ADR-0023 decision 12): about once a minute it compares each job's stored state with the real clock and runs the jobs that are due, one at a time.

use crate::storage::{Database, JOBS, Job};
use jiff::Timestamp;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

/// How often the scheduler checks for a due job.
pub(crate) const CHECK: Duration = Duration::from_secs(60);

/// Checks every `every` until the task is stopped, reading the clock at each check. A check missed while the machine slept is not made up: the next one runs each job that fell due once.
pub(crate) async fn run(database: Arc<Database>, backups: PathBuf, every: Duration) {
    let _ = (database, backups, every);
    todo!()
}

/// Runs, in order, each job that is due at `now`, and records its result. A failure is recorded and logged; it never stops the other jobs.
pub(crate) async fn run_due(database: &Database, backups: &Path, now: Timestamp) {
    let _ = (database, backups, now, JOBS, Job::Backup);
    todo!()
}

#[cfg(test)]
mod tests;
