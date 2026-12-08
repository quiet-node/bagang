//! The data folder: created for the owner's account only, and checked at every start (ADR-0017 decisions 1 and 2, ADR-0007 decision 7).

use std::path::{Path, PathBuf};

/// The file that holds the Plaid keys and their environment (ADR-0007 decisions 2 and 11).
pub(crate) const KEY_FILE: &str = "plaid-keys.json";

/// Why the data folder cannot be used.
#[derive(Debug, thiserror::Error)]
pub(crate) enum DataFolderError {
    #[error("{} can be opened by another account", path.display())]
    Exposed { path: PathBuf, mode: u32 },
    #[error("{} cannot be read", path.display())]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

#[cfg_attr(not(test), expect(dead_code, reason = "called from #9"))]
pub(crate) fn prepare(_dir: &Path) -> Result<(), DataFolderError> {
    Ok(())
}

#[cfg(test)]
mod tests;
