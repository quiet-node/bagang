//! The upgrade runner (ADR-0017 decisions 7, 8, 10 and 12). Each step is one SQL file, `upgrade/<n>.sql`, listed in `STEPS`.

use super::{NewerDatabase, StorageError};
use rusqlite::{Connection, TransactionBehavior};

/// One upgrade step: the schema version it reaches, and its SQL.
pub(super) struct Step {
    pub(super) version: u32,
    pub(super) sql: &'static str,
}

/// Names the step file `upgrade/<n>.sql` once, so a step's number and its file cannot disagree.
macro_rules! step {
    ($version:literal) => {
        Step {
            version: $version,
            sql: include_str!(concat!("upgrade/", $version, ".sql")),
        }
    };
}

/// Every upgrade step, in order. The first schema may change until `v0.0.1` is tagged; after the tag, every change is a new step.
pub(super) const STEPS: &[Step] = &[
    step!(1),
    step!(2),
    step!(3),
    step!(4),
    step!(5),
    step!(6),
    step!(7),
    step!(8),
    step!(9),
    step!(10),
    step!(11),
    step!(12),
    step!(13),
    step!(14),
    step!(15),
    step!(16),
    step!(17),
    step!(18),
    step!(19),
    step!(20),
    step!(21),
    step!(22),
    step!(23),
    step!(24),
    step!(25),
    step!(26),
    step!(27),
];

/// The newest schema version this engine knows.
pub(crate) const SCHEMA_VERSION: u32 = STEPS[STEPS.len() - 1].version;

/// The newest schema version that `steps` reach: the version of the last step, or 0 when there is none.
pub(super) fn newest(steps: &[Step]) -> u32 {
    steps.last().map_or(0, |step| step.version)
}

/// What the runner did.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Outcome {
    Current,
    Upgraded { from: u32, to: u32 },
    Newer(NewerDatabase),
}

/// Applies every step of `steps` above the database's version in one transaction.
///
/// Foreign key checks are switched off before the transaction and back on after it, whether it commits or not. `PRAGMA foreign_key_check` runs before the commit, and a violation cancels the upgrade. The version is read again inside the transaction, and a newer database is left as it was.
pub(super) fn run(conn: &mut Connection, steps: &[Step]) -> Result<Outcome, StorageError> {
    // PRAGMA foreign_keys does nothing inside a transaction, so it is switched outside it.
    conn.pragma_update(None, "foreign_keys", false)?;
    let outcome = apply(conn, steps);
    let restored = conn.pragma_update(None, "foreign_keys", true);
    let outcome = outcome?;
    restored?;
    Ok(outcome)
}

/// Runs the pending steps in one immediate transaction, with foreign key checks already off.
fn apply(conn: &mut Connection, steps: &[Step]) -> Result<Outcome, StorageError> {
    let known = newest(steps);
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let found = user_version(&tx)?;
    if found > known {
        return Ok(Outcome::Newer(NewerDatabase { found, known }));
    }
    if found == known {
        return Ok(Outcome::Current);
    }
    for step in steps.iter().filter(|step| step.version > found) {
        tx.execute_batch(step.sql)?;
    }
    tx.pragma_update(None, "user_version", known)?;
    let violation = tx
        .prepare("PRAGMA foreign_key_check")?
        .query([])?
        .next()?
        .is_some();
    if violation {
        return Err(StorageError::UpgradeViolation { version: known });
    }
    tx.commit()?;
    Ok(Outcome::Upgraded {
        from: found,
        to: known,
    })
}

/// Reads SQLite's built-in version number, where the schema version is kept.
pub(super) fn user_version(conn: &Connection) -> Result<u32, StorageError> {
    let version: i64 = conn.pragma_query_value(None, "user_version", |row| row.get(0))?;
    u32::try_from(version).map_err(|error| StorageError::Internal(Box::new(error)))
}

#[cfg(test)]
mod tests;
