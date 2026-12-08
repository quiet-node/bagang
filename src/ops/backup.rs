//! The owner's backup command (ADR-0025 decision 3, ADR-0007 decision 8, ADR-0017 decision 13).

use super::{Caller, OpError, owner_only};
use crate::storage::Database;
use std::path::{Path, PathBuf};

/// What the backup command states about the file it made (ADR-0007 decision 8).
pub(crate) const NOTICE: &str = "This file holds your full transaction history and the bank tokens. Keep it in encrypted storage, where no agent's tools reach.";

/// The request of `backup`. It takes no fields; an unknown field is refused.
#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct BackupRequest {}

/// The answer of `backup`: the file made, and what it holds.
#[derive(Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct BackupMade {
    pub(crate) file: PathBuf,
    pub(crate) notice: &'static str,
}

/// Makes a backup into the backups folder the same way the daily backup does, and records it as a run of the backup job. An owner command.
pub(crate) async fn backup(
    database: &Database,
    caller: Caller,
    _request: BackupRequest,
    backups: &Path,
    now: jiff::Timestamp,
) -> Result<BackupMade, OpError> {
    owner_only(&caller)?;
    let file = database.backup(backups, now).await?;
    Ok(BackupMade {
        file,
        notice: NOTICE,
    })
}
