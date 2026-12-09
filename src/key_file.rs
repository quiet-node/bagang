//! The Plaid key file in the data folder: the two Plaid keys and the environment they belong to (ADR-0007 decisions 2, 7 and 11, ADR-0017 decision 1).
//!
//! The file is JSON, `{"environment": "sandbox", "client_id": "...", "secret": "..."}`, so an owner who prefers to can place it by hand. It is written to a temporary file for the owner's account only, synced, and renamed over the old one, so a failed write leaves the old keys whole. No error carries any text of the file.

use crate::data_folder::KEY_FILE;
use crate::plaid::Environment;
use crate::secret::Secret;
use std::fs;
use std::io::{ErrorKind, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

/// The stored Plaid keys and their environment. Its `Debug` prints each key as `[redacted]`.
#[derive(Debug)]
pub(crate) struct PlaidKeys {
    pub(crate) environment: Environment,
    pub(crate) client_id: Secret,
    pub(crate) secret: Secret,
}

/// Why the key file cannot be read or written. No variant holds text of the file.
#[derive(Debug, thiserror::Error)]
pub(crate) enum KeyFileError {
    /// The file is not a key file: not JSON, a missing or empty key, an unknown environment, or a field the file does not have.
    #[error(
        "{} is not a Plaid key file; remove it, start the server, and store the keys again with bagang bank keys",
        path.display()
    )]
    Unreadable { path: PathBuf },
    #[error("{} cannot be used", path.display())]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

/// The file as written. The keys pass through plain strings only while the file is read or written.
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Wire<'a> {
    environment: Environment,
    client_id: std::borrow::Cow<'a, str>,
    secret: std::borrow::Cow<'a, str>,
}

/// Reads the keys stored in the data folder `dir`, or `None` when no key file exists.
pub(crate) fn read(dir: &Path) -> Result<Option<PlaidKeys>, KeyFileError> {
    let path = dir.join(KEY_FILE);
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(source) => return Err(KeyFileError::Io { path, source }),
    };
    let unreadable = || KeyFileError::Unreadable { path: path.clone() };
    let wire: Wire<'_> = serde_json::from_slice(&bytes).map_err(|_| unreadable())?;
    if wire.client_id.is_empty() || wire.secret.is_empty() {
        return Err(unreadable());
    }
    Ok(Some(PlaidKeys {
        environment: wire.environment,
        client_id: Secret::new(wire.client_id.into_owned()),
        secret: Secret::new(wire.secret.into_owned()),
    }))
}

/// Stores `keys` in the data folder `dir`, in place of any keys stored before.
///
/// A temporary file left by an interrupted write is removed first, so the file written is always new and for the owner's account only.
pub(crate) fn write(dir: &Path, keys: &PlaidKeys) -> Result<(), KeyFileError> {
    let path = dir.join(KEY_FILE);
    let temporary = dir.join(format!("{KEY_FILE}.new"));
    let io = |path: &Path| {
        let path = path.to_path_buf();
        move |source| KeyFileError::Io { path, source }
    };
    match fs::remove_file(&temporary) {
        Ok(()) => {}
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(source) => return Err(io(&temporary)(source)),
    }
    let text = serde_json::to_vec(&Wire {
        environment: keys.environment,
        client_id: keys.client_id.expose().into(),
        secret: keys.secret.expose().into(),
    })
    .map_err(|_| KeyFileError::Unreadable { path: path.clone() })?;
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&temporary)
        .map_err(io(&temporary))?;
    file.write_all(&text)
        .and_then(|()| file.sync_all())
        .map_err(io(&temporary))?;
    drop(file);
    fs::rename(&temporary, &path).map_err(io(&path))?;
    fs::File::open(dir)
        .and_then(|folder| folder.sync_all())
        .map_err(io(dir))
}

#[cfg(test)]
mod tests;
