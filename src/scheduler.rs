//! The scheduler (ADR-0015 decisions 6 to 8, ADR-0023 decision 12): about once a minute it compares each job's stored state with the real clock and runs the jobs that are due, one at a time.

use crate::plaid::{Bank, PlaidClient};
use crate::storage::{Database, JOBS, Job, JobRecord, PolledConnection, RETRY, StorageError, due};
use crate::sync::Report;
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

/// The scheduler's own memory of its runs. It stands in for the stored state when that misses a run, so a run whose record could not be written is not repeated at the next check. A bank poll is remembered only when its record could not be written: otherwise the stored state alone decides, so a connect after a restore is read at the next check.
#[derive(Debug, Default)]
pub(crate) struct Runs {
    backup: Option<Ran>,
    optimize: Option<Ran>,
    unrecorded_poll: Option<Polled>,
}

impl Runs {
    /// Whether `job`, stored as `record`, is due at `now`. While a bank poll is not recorded, the stored record is older than that poll, so the memory of it alone decides.
    async fn due(
        &self,
        database: &Database,
        job: Job,
        record: Option<&JobRecord>,
        now: Timestamp,
    ) -> bool {
        let ran = match job {
            Job::Backup => self.backup,
            Job::Optimize => self.optimize,
            Job::BankPoll => {
                if let Some(poll) = &self.unrecorded_poll {
                    return poll.allows(database, now).await;
                }
                None
            }
        };
        due(record, now) && ran.is_none_or(|ran| ran.allows(record, now))
    }
}

/// A run of a daily job: when it ran, and when it is next tried.
#[derive(Clone, Copy, Debug)]
struct Ran {
    at: Timestamp,
    next_try: Timestamp,
}

impl Ran {
    /// A run at `at`, next tried `wait` later.
    fn new(at: Timestamp, wait: SignedDuration) -> Self {
        Self {
            at,
            next_try: at.checked_add(wait).unwrap_or(Timestamp::MAX),
        }
    }

    /// Whether the job, stored as `record`, may run again at `now`: its next try has come, this run lies in the future, or a next try set after this run, such as an owner's backup that failed sets, is stored and has come.
    fn allows(&self, record: Option<&JobRecord>, now: Timestamp) -> bool {
        self.at > now
            || now >= self.next_try
            || record
                .is_some_and(|record| record.next_try_at > self.at && now >= record.next_try_at)
    }
}

/// A bank poll: when it ran, and its report on each connection it synced, none when it could not read the connections.
#[derive(Clone, Debug)]
struct Polled {
    at: Timestamp,
    reports: Vec<Report>,
}

impl Polled {
    /// Whether the bank poll may run again at `now` though this one could not be recorded: this one lies in the future, or a connection as stored now is due after it, so a bank connected or repaired since is read at the next check. It may in any case run 15 minutes after this one.
    async fn allows(&self, database: &Database, now: Timestamp) -> bool {
        let connections = database.read(|reader| reader.connections_to_poll()).await;
        let wait = match connections {
            Ok(Ok(connections)) => self.next_poll_in(&connections).min(RETRY),
            _ => RETRY,
        };
        self.at > now || now.duration_since(self.at) >= wait
    }

    /// How long after this poll the next one runs, with `connections` as stored after it.
    fn next_poll_in(&self, connections: &[PolledConnection]) -> SignedDuration {
        crate::sync::next_poll_in(connections, self.at, &self.reports)
    }
}

/// Runs, in order, each job that is due at `now`, and records its result in the database and in `runs`. A failure is recorded and logged; it never stops the other jobs. Nothing runs while the database is newer than this engine. The bank poll runs only with `bank`, a Plaid client: with none, no Plaid keys are stored, so no bank can be read, and the overview and sync status warn of each connection that is not removed.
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
        if !runs.due(database, job, record.as_ref(), now).await {
            continue;
        }
        match job {
            Job::Backup => {
                let wait = match database.backup(backups, now).await {
                    Ok(_) => job.every(),
                    Err(error) => {
                        tracing::warn!(reason = %sources(&error), "the daily backup failed");
                        RETRY
                    }
                };
                runs.backup = Some(Ran::new(now, wait));
            }
            Job::Optimize => {
                let wait = if optimize(database, now).await {
                    job.every()
                } else {
                    RETRY
                };
                runs.optimize = Some(Ran::new(now, wait));
            }
            Job::BankPoll => {
                if let Some(client) = bank {
                    runs.unrecorded_poll = bank_poll(database, client, now).await;
                }
            }
        }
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

/// Runs the bank poll and records it. The next poll is when the first connection is due, or 15 minutes later when the connections cannot be read as the poll is recorded. Returns the poll when it could not be recorded.
async fn bank_poll(database: &Database, client: &PlaidClient, now: Timestamp) -> Option<Polled> {
    let (reports, outcome) = match crate::sync::poll(database, client, now).await {
        Ok(reports) => {
            let failed = reports.iter().filter(|report| report.failed()).count();
            let outcome = if failed == 0 {
                Ok(())
            } else {
                Err(format!(
                    "{failed} of {} bank connections failed to sync",
                    reports.len()
                ))
            };
            (reports, outcome)
        }
        Err(reason) => (Vec::new(), Err(reason)),
    };
    let poll = Polled { at: now, reports };
    let recorded = poll.clone();
    let stored = database
        .record_poll(now, outcome, move |connections| {
            recorded.next_poll_in(connections)
        })
        .await;
    (!stored).then_some(poll)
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
