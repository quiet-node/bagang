//! The settings loader: the data folder, and `settings.json` in it (ADR-0017 decisions 16 to 18).
//!
//! Library code never reads an environment variable: `main` reads `BAGANG_DATA_DIR`, `HOME`, and the release mark once and passes them here.

use std::path::{Path, PathBuf};

/// The port of a release build when `settings.json` names none. Only a release build may use it.
pub(crate) const DEFAULT_PORT: u16 = 12507;

/// The settings every part of the engine reads, loaded once at startup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Settings {
    pub(crate) data_dir: PathBuf,
    pub(crate) port: u16,
    #[cfg_attr(not(test), expect(dead_code, reason = "called from #14"))]
    pub(crate) backups_dir: PathBuf,
}

/// Why the settings cannot be loaded. Each message says what to change.
#[derive(Debug, thiserror::Error)]
pub(crate) enum SettingsError {
    #[error("todo")]
    DataDirRequired,
    #[error("todo")]
    DefaultDataDirRefused { data_dir: PathBuf },
    #[error("todo")]
    SettingsMissing { path: PathBuf },
    #[error("todo")]
    DefaultPortRefused { path: PathBuf },
    #[error("todo")]
    Invalid { path: PathBuf, reason: String },
    #[error("todo")]
    Unreadable {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("todo")]
    NoHome,
}

/// Loads the settings.
///
/// `data_dir` is the value of `BAGANG_DATA_DIR`, `home` the owner's home folder, and `release_build` the release mark of ADR-0022 decision 5. Only a release build may use the default data folder and the default port; every other build needs `data_dir` and a `settings.json` there that names another port. The loader never writes a file.
pub(crate) fn load(
    data_dir: Option<&Path>,
    home: Option<&Path>,
    release_build: bool,
) -> Result<Settings, SettingsError> {
    todo!("{data_dir:?} {home:?} {release_build}")
}

/// The system's standard folder for application data, named `bagang` (ADR-0017 decision 1).
pub(crate) fn default_data_dir(home: &Path) -> PathBuf {
    todo!("{home:?}")
}

#[cfg(test)]
mod tests;
