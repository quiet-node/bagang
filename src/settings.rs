//! The settings loader: the data folder, and `settings.json` in it (ADR-0017 decisions 16 to 18).
//!
//! Library code never reads an environment variable: `main` reads `BAGANG_DATA_DIR`, `HOME`, and the release mark once and passes them here.

use crate::plaid::StandIn;
use serde_json::value::RawValue;
use std::path::{Path, PathBuf};

/// The port of a release build when `settings.json` names none. Only a release build may use it.
pub(crate) const DEFAULT_PORT: u16 = 12507;

/// The settings every part of the engine reads, loaded once at startup.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Settings {
    pub(crate) data_dir: PathBuf,
    pub(crate) port: u16,
    pub(crate) backups_dir: PathBuf,
    /// The local stand-in for Plaid that a development build calls in place of Plaid, if the settings file names one.
    pub(crate) plaid_stand_in: Option<StandIn>,
}

/// The line a development build's `settings.json` needs, printed when it is missing or names the default port.
const LINE_TO_ADD: &str = r#"{"port": 12508}"#;

/// Why the settings cannot be loaded. Each message says what to change.
#[derive(Debug, thiserror::Error)]
pub(crate) enum SettingsError {
    #[error(
        "a development build needs BAGANG_DATA_DIR, naming a data folder of its own, such as BAGANG_DATA_DIR=/tmp/bagang-dev; only a release build uses the default data folder"
    )]
    DataDirRequired,
    #[error(
        "BAGANG_DATA_DIR names {}, the default data folder, which only a release build may use; name another folder", data_dir.display()
    )]
    DefaultDataDirRefused { data_dir: PathBuf },
    #[error(
        "a development build needs {}, naming a port other than 12507; create it with this line: {LINE_TO_ADD}", path.display()
    )]
    SettingsMissing { path: PathBuf },
    #[error(
        "{} names port 12507 or no port, and only a release build may use port 12507; name another port, as in this line: {LINE_TO_ADD}", path.display()
    )]
    DefaultPortRefused { path: PathBuf },
    #[error(
        "{} names plaid_stand_in, which sends the Plaid keys to a local stand-in for Plaid, and only a development build may use it; remove it from the file", path.display()
    )]
    StandInRefused { path: PathBuf },
    #[error(
        "{} names a plaid_stand_in other than a loopback IP address with a port other than 0 and 12507; name one such as 127.0.0.1:9000 or [::1]:9000, with no host name and nothing around it", path.display()
    )]
    StandInInvalid { path: PathBuf },
    #[error("{} is not valid: {reason}", path.display())]
    Invalid { path: PathBuf, reason: String },
    #[error("{} cannot be read", path.display())]
    Unreadable {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error(
        "the home folder is unknown, so the default data folder cannot be found; set HOME or BAGANG_DATA_DIR"
    )]
    NoHome,
}

/// The contents of `settings.json`. It never holds a key, and an unknown field is refused.
#[derive(Debug, Default, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct SettingsFile {
    port: Option<u16>,
    backups_folder: Option<PathBuf>,
    /// Any value counts as present, `null` included, so it is kept as written and read only once its presence is allowed. No value is repeated in an error: a pasted address could hold a key.
    #[serde(default, deserialize_with = "present")]
    plaid_stand_in: Option<Box<RawValue>>,
}

/// Reads a field that is present, whatever its value.
fn present<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Box<RawValue>>, D::Error> {
    serde::Deserialize::deserialize(deserializer).map(Some)
}

/// Loads the settings.
///
/// `data_dir` is the value of `BAGANG_DATA_DIR`, `home` the owner's home folder, and `release_build` the release mark of ADR-0022 decision 5. Only a release build may use the default data folder and the default port; every other build needs `data_dir` and a `settings.json` there that names another port. Only a development build may name a local stand-in for Plaid (ADR-0017 decision 17). The loader never writes a file.
pub(crate) fn load(
    data_dir: Option<&Path>,
    home: Option<&Path>,
    release_build: bool,
) -> Result<Settings, SettingsError> {
    let data_dir = data_dir.filter(|dir| !dir.as_os_str().is_empty());
    let default_dir = home.map(default_data_dir);
    let data_dir = match (data_dir, default_dir) {
        (Some(dir), Some(default)) if !release_build && same_folder(dir, &default) => {
            return Err(SettingsError::DefaultDataDirRefused {
                data_dir: dir.to_path_buf(),
            });
        }
        (Some(dir), _) => dir.to_path_buf(),
        (None, _) if !release_build => return Err(SettingsError::DataDirRequired),
        (None, Some(default)) => default,
        (None, None) => return Err(SettingsError::NoHome),
    };
    let path = data_dir.join("settings.json");
    let file = match std::fs::read(&path) {
        Ok(bytes) => serde_json::from_slice::<SettingsFile>(&bytes).map_err(|error| {
            SettingsError::Invalid {
                path: path.clone(),
                reason: error.to_string(),
            }
        })?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound && release_build => {
            SettingsFile::default()
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(SettingsError::SettingsMissing { path });
        }
        Err(source) => return Err(SettingsError::Unreadable { path, source }),
    };
    let plaid_stand_in = match file.plaid_stand_in {
        None => None,
        Some(_) if release_build => return Err(SettingsError::StandInRefused { path }),
        Some(value) => {
            let text = serde_json::from_str::<String>(value.get()).ok();
            match text.as_deref().and_then(StandIn::parse) {
                Some(stand_in) => Some(stand_in),
                None => return Err(SettingsError::StandInInvalid { path }),
            }
        }
    };
    let port = file.port.unwrap_or(DEFAULT_PORT);
    if port == DEFAULT_PORT && !release_build {
        return Err(SettingsError::DefaultPortRefused { path });
    }
    let backups_dir = data_dir.join(
        file.backups_folder
            .as_deref()
            .unwrap_or(Path::new("backups")),
    );
    Ok(Settings {
        data_dir,
        port,
        backups_dir,
        plaid_stand_in,
    })
}

/// The system's standard folder for application data, named `bagang` (ADR-0017 decision 1).
pub(crate) fn default_data_dir(home: &Path) -> PathBuf {
    if cfg!(target_os = "macos") {
        home.join("Library/Application Support/bagang")
    } else {
        home.join(".local/share/bagang")
    }
}

/// Whether two paths name the same folder: the same after resolving links when both exist, and the same components otherwise.
fn same_folder(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}

#[cfg(test)]
mod tests;
