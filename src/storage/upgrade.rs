//! The upgrade runner (ADR-0017 decisions 7, 8, 10 and 12). Each step is one SQL file, `upgrade/<n>.sql`, listed in `STEPS`.

use super::{NewerDatabase, StorageError};
use rusqlite::Connection;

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
pub(super) const STEPS: &[Step] = &[step!(1)];

/// The newest schema version this engine knows.
pub(crate) const SCHEMA_VERSION: u32 = STEPS[STEPS.len() - 1].version;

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
    let _ = (conn, steps);
    todo!()
}

/// Reads SQLite's built-in version number, where the schema version is kept.
pub(super) fn user_version(conn: &Connection) -> Result<u32, StorageError> {
    let _ = conn;
    todo!()
}

#[cfg(test)]
mod tests;
