//! The data folder: created for the owner's account only, and checked at every start (ADR-0017 decisions 1 and 2, ADR-0007 decision 7).

use crate::storage::DATABASE_FILE;
use std::fs;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};

/// The file that holds the Plaid keys and their environment (ADR-0007 decisions 2 and 11).
pub(crate) const KEY_FILE: &str = "plaid-keys.json";

/// The permission bits that let an account other than the owner's open a file or folder.
const OTHER_ACCOUNTS: u32 = 0o077;

/// Why the data folder cannot be used. Each message says what to change.
#[derive(Debug, thiserror::Error)]
pub(crate) enum DataFolderError {
    #[error(
        "{} can be opened by another account (mode {mode:o}); only the owner's account may open it: {}",
        path.display(), step(path, *fix)
    )]
    Exposed { path: PathBuf, mode: u32, fix: u32 },
    #[error("{} cannot be used", path.display())]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

/// What gives `path` the mode `fix`: a `chmod` command, or only the mode when the path is not valid UTF-8, because a printed command would then name another path.
///
/// The command holds the path as one word of a POSIX shell, never read as an option: in single quotes, where only a single quote is special, and with `./` before a leading dash.
fn step(path: &Path, fix: u32) -> String {
    let Some(path) = path.to_str() else {
        return format!(
            "set its mode to {fix:o}; its path is not valid UTF-8, so no command for it can be shown here"
        );
    };
    let here = if path.starts_with('-') { "./" } else { "" };
    format!("run chmod {fix:o} '{here}{}'", path.replace('\'', r"'\''"))
}

/// Creates the data folder for the owner's account only when it does not exist, then refuses to go on if the folder, the database, or the key file can be opened by another account.
///
/// The check reads the permission bits: a folder or file that no other account may open, and that this account can read, belongs to this account.
pub(crate) fn prepare(dir: &Path) -> Result<(), DataFolderError> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
        .map_err(|source| DataFolderError::Io {
            path: dir.to_path_buf(),
            source,
        })?;
    check(dir, 0o700)?;
    check(&dir.join(DATABASE_FILE), 0o600)?;
    check(&dir.join(KEY_FILE), 0o600)
}

/// Refuses `path` when another account can open it. A file that does not exist passes. `fix` is the mode the message tells the owner to set.
fn check(path: &Path, fix: u32) -> Result<(), DataFolderError> {
    let metadata = match fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(source) => {
            return Err(DataFolderError::Io {
                path: path.to_path_buf(),
                source,
            });
        }
    };
    let mode = metadata.permissions().mode() & 0o777;
    if mode & OTHER_ACCOUNTS != 0 {
        return Err(DataFolderError::Exposed {
            path: path.to_path_buf(),
            mode,
            fix,
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests;
