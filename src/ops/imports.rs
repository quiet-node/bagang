//! File import (ADR-0024): the owner commands that import a bank file into an account.

use super::{Caller, OpError, UnreadableRow, gone, owner_only};
use crate::import::ofx;
use crate::storage::{
    AccountId, Actor, Database, Format, ImportId, ImportedRow, Mode, NewBatch, Operation,
};
use std::path::PathBuf;

/// The request of `import_ofx`: the file, by its full path, and the account it goes into.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ImportOfxRequest {
    pub(crate) file: PathBuf,
    pub(crate) account: AccountId,
}

/// The report of an import: the import, which is its own source, how many transactions were added, and how many were skipped because they were not in US dollars (ADR-0024 decision 9).
#[derive(Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct ImportReport {
    pub(crate) import: ImportId,
    pub(crate) added: usize,
    pub(crate) skipped: usize,
}

/// Imports an OFX or QFX file into an account that exists and is open, in one owner batch (ADR-0024 decisions 2 to 9). Either every transaction in US dollars is stored as posted, or nothing is stored and the refusal names the rows that cannot be read. An owner command.
pub(crate) async fn import_ofx(
    database: &Database,
    caller: Caller,
    request: ImportOfxRequest,
    now: jiff::Timestamp,
) -> Result<ImportReport, OpError> {
    owner_only(&caller)?;
    let file = request.file.clone();
    let bytes = tokio::task::spawn_blocking(move || std::fs::read(file))
        .await
        .map_err(|error| OpError::Internal(Box::new(error)))?
        .map_err(|_| OpError::FileUnreadable {
            file: request.file.clone(),
        })?;
    let parsed = ofx::parse(&bytes).map_err(|refusal| OpError::FileRefused {
        reason: refusal.to_string(),
    })?;
    if !parsed.unreadable.is_empty() {
        let rows = parsed
            .unreadable
            .iter()
            .map(|unreadable| UnreadableRow {
                row: u64::try_from(unreadable.line).unwrap_or(u64::MAX),
                reason: unreadable.problem.reason(),
            })
            .collect();
        return Err(OpError::UnreadableRows { rows });
    }
    let rows: Vec<ImportedRow> = parsed
        .rows
        .into_iter()
        .map(|row| ImportedRow {
            identifier: Some(row.id),
            posted: row.posted,
            amount: row.amount,
            description: row.description,
        })
        .collect();
    let file_name = request
        .file
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let batch = NewBatch {
        actor: Actor::Owner,
        operation: Operation::ImportFile,
        now,
    };
    let account = request.account;
    let (_, imported) = database
        .write(batch, Mode::Save, move |journal| {
            journal.import_file(account, &file_name, Format::Ofx, &rows)
        })
        .await
        .map_err(gone)??;
    Ok(ImportReport {
        import: imported.import,
        added: imported.added,
        skipped: parsed.skipped_not_usd,
    })
}

#[cfg(test)]
mod tests;
