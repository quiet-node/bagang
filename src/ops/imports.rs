//! File import (ADR-0024): the owner commands that import a bank file into an account.

use super::{Caller, OpError, UnreadableRow, gone, not_plaid_only, owner_only};
use crate::import::{csv, ofx};
use crate::storage::{
    AccountId, Actor, BatchId, Database, Format, ImportId, ImportedRow, Mode, NewBatch, Operation,
};
use rustix::fs::OFlags;
use std::fs::{File, Metadata};
use std::io::{self, Read};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

/// The request of `import_ofx`: the file, by its full path, and the account it goes into.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ImportOfxRequest {
    pub(crate) file: PathBuf,
    pub(crate) account: AccountId,
}

/// The request of `import_csv`: the file, the account it goes into, and the layout of the file, every part of which is stated (ADR-0024 decision 5).
#[derive(Debug, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ImportCsvRequest {
    pub(crate) file: PathBuf,
    pub(crate) account: AccountId,
    pub(crate) layout: csv::Layout,
}

/// The request of `exclude_import`: the import, by the identifier its report gave.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ExcludeImportRequest {
    pub(crate) import: ImportId,
}

/// The answer of `exclude_import`: false when the import was already excluded, and nothing changed; and the owner batch that excluded it, which the owner undo command names, or none when nothing changed.
#[derive(Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct ExcludedImport {
    pub(crate) excluded: bool,
    pub(crate) batch: Option<BatchId>,
}

/// The report of an import: the import, which is its own source, how many transactions were added, how many were linked to transactions already held (ADR-0006 decision 8), and how many were skipped because they were not in US dollars (ADR-0024 decision 9).
#[derive(Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct ImportReport {
    pub(crate) import: ImportId,
    pub(crate) added: usize,
    pub(crate) linked: usize,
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
    not_plaid_only()?;
    let bytes = read(&request.file).await?;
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
    let mut report = store(
        database,
        &request.file,
        request.account,
        Format::Ofx,
        rows,
        now,
    )
    .await?;
    report.skipped = parsed.skipped_not_usd;
    Ok(report)
}

/// Imports a CSV file into an account that exists and is open, in one owner batch, read by the layout the request states (ADR-0024 decisions 5 to 8 and 18). The stated currency must be `USD`. Either every row is stored as posted, or nothing is stored and the refusal names the rows that cannot be read. An owner command.
pub(crate) async fn import_csv(
    database: &Database,
    caller: Caller,
    request: ImportCsvRequest,
    now: jiff::Timestamp,
) -> Result<ImportReport, OpError> {
    owner_only(&caller)?;
    not_plaid_only()?;
    let bytes = read(&request.file).await?;
    let rows = csv::parse(&bytes, &request.layout)?
        .into_iter()
        .map(|row| ImportedRow {
            identifier: None,
            posted: row.date,
            amount: row.amount,
            description: row.description,
        })
        .collect();
    store(
        database,
        &request.file,
        request.account,
        Format::Csv,
        rows,
        now,
    )
    .await
}

/// Excludes an import in one owner batch: its links are kept and stop being live, so a purchase it reported is then counted as often as the live source that reports the most of it, and not at all when none does (ADR-0024 decision 14, ADR-0006 decision 17). Excluding an excluded import changes nothing and writes no batch. The owner undo command undoes the batch (#35). An owner command.
pub(crate) async fn exclude_import(
    database: &Database,
    caller: Caller,
    request: ExcludeImportRequest,
    now: jiff::Timestamp,
) -> Result<ExcludedImport, OpError> {
    owner_only(&caller)?;
    let batch = NewBatch {
        actor: Actor::Owner,
        operation: Operation::ExcludeImport,
        now,
    };
    let (batch, excluded) = database
        .write(batch, Mode::Save, move |journal| {
            journal.exclude_import(request.import)
        })
        .await
        .map_err(gone)??;
    Ok(ExcludedImport { excluded, batch })
}

/// The most bytes an import file may hold (ADR-0024 decision 19).
const MOST: u64 = 64_000_000;

/// Reads the whole file on a blocking thread. A path that is not a regular file is refused, and so is a file of more than [`MOST`] bytes.
async fn read(file: &Path) -> Result<Vec<u8>, OpError> {
    let file = file.to_path_buf();
    tokio::task::spawn_blocking(move || {
        // Opening a device can act on it.
        regular(&file, std::fs::metadata(&file))?;
        contents(&file, open(&file)?)
    })
    .await
    .map_err(|error| OpError::Internal(Box::new(error)))?
}

/// Opens `file` for reading, without waiting for the writer of a named pipe, and refuses it when what was opened is not a regular file. The path can name something else than when it was last looked at.
fn open(file: &Path) -> Result<File, OpError> {
    let from = File::options()
        .read(true)
        .custom_flags((OFlags::NONBLOCK | OFlags::NOCTTY).bits().cast_signed())
        .open(file)
        .map_err(|_| unreadable(file))?;
    regular(file, from.metadata())?;
    Ok(from)
}

/// Refuses `file` when `found`, what was found there, is not a regular file.
fn regular(file: &Path, found: io::Result<Metadata>) -> Result<(), OpError> {
    if found.map_err(|_| unreadable(file))?.is_file() {
        return Ok(());
    }
    Err(OpError::FileNotRegular {
        file: file.to_path_buf(),
    })
}

/// Everything `from`, the open file at `file`, holds. The read stops one byte after [`MOST`], whatever size the file states, so a file that grows is refused too.
fn contents(file: &Path, from: impl Read) -> Result<Vec<u8>, OpError> {
    let mut bytes = Vec::new();
    let read = from
        .take(MOST + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| unreadable(file))?;
    if read as u64 > MOST {
        return Err(OpError::FileTooLarge {
            file: file.to_path_buf(),
        });
    }
    Ok(bytes)
}

/// The refusal of `file` when it cannot be read.
fn unreadable(file: &Path) -> OpError {
    OpError::FileUnreadable {
        file: file.to_path_buf(),
    }
}

/// Stores the rows read from `file` as one import into `account`, in one owner batch, and reports it with none skipped.
async fn store(
    database: &Database,
    file: &Path,
    account: AccountId,
    format: Format,
    rows: Vec<ImportedRow>,
    now: jiff::Timestamp,
) -> Result<ImportReport, OpError> {
    let file_name = file
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let batch = NewBatch {
        actor: Actor::Owner,
        operation: Operation::ImportFile,
        now,
    };
    let (_, imported) = database
        .write(batch, Mode::Save, move |journal| {
            journal.import_file(account, &file_name, format, &rows)
        })
        .await
        .map_err(gone)??;
    Ok(ImportReport {
        import: imported.import,
        added: imported.added,
        linked: imported.linked,
        skipped: 0,
    })
}

#[cfg(test)]
mod tests;
