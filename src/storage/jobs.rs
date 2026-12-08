//! Scheduled jobs as stored (ADR-0023 decision 12, ADR-0015 decisions 7 and 8): each job's last run, its result, and when it is next tried.
//!
//! A run is the engine's own bookkeeping, not a change to the owner's records, so it writes no batch and no journal entry.

use super::{Database, Reader, Reply, StorageError};
use jiff::{SignedDuration, Timestamp};

/// A job the scheduler runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Job {
    /// The daily backup (ADR-0017 decision 13).
    Backup,
    /// `PRAGMA optimize` on the write connection, once a day (ADR-0011 decision 6).
    Optimize,
}

/// Every job, in the order a check runs them.
pub(crate) const JOBS: [Job; 2] = [Job::Backup, Job::Optimize];

/// A job that failed is due again this long after it failed (ADR-0015 decision 8).
pub(crate) const RETRY: SignedDuration = SignedDuration::from_mins(15);

impl Job {
    /// The name stored in the table. A released name is never changed.
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Backup => "backup",
            Self::Optimize => "optimize",
        }
    }

    /// How long after a run that succeeded the job is due again.
    pub(crate) fn every(self) -> SignedDuration {
        match self {
            Self::Backup | Self::Optimize => SignedDuration::from_hours(24),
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
    let _ = (record, now);
    todo!()
}

impl Reader<'_> {
    /// The stored state of `job`, or `None` when it never ran.
    pub(crate) fn job(&self, job: Job) -> Result<Option<JobRecord>, StorageError> {
        let _ = job;
        todo!()
    }
}

impl Database {
    /// Records a run of `job` at `at`: its result, and its next try, `every` later after a success and [`RETRY`] later after a failure. A failure keeps the time of the last success, and a success keeps the last failure.
    pub(crate) fn record_job(
        &self,
        job: Job,
        at: Timestamp,
        outcome: Result<(), String>,
    ) -> Reply<Result<(), StorageError>> {
        let _ = (job, at, outcome);
        todo!()
    }

    /// Runs `PRAGMA optimize` on the write connection (ADR-0011 decision 6).
    pub(crate) fn optimize(&self) -> Reply<Result<(), StorageError>> {
        todo!()
    }
}

#[cfg(test)]
mod tests;
