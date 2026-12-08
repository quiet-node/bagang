//! One setup function for every connection (ADR-0011 decisions 3, 5 and 6; ADR-0017 decision 6).

use super::StorageError;
use rusqlite::{Connection, OpenFlags};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

/// What a connection is for. A read-only connection gets only the settings that are valid on it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Role {
    Writer,
    Reader,
}

/// Opens a connection to `path` for `role` and configures it. A writer creates the file when it does not exist, readable and writable by the owner's account only, and SQLite gives its write-ahead files the same mode (ADR-0017 decision 2); a reader opens it read-only, so the database refuses a write on it.
pub(super) fn open(path: &Path, role: Role) -> Result<Connection, StorageError> {
    let conn = match role {
        Role::Writer => {
            std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(false)
                .mode(0o600)
                .open(path)
                .map_err(|error| StorageError::Internal(Box::new(error)))?;
            Connection::open(path)?
        }
        Role::Reader => Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?,
    };
    configure(&conn, role)?;
    Ok(conn)
}

/// Configures a connection: foreign key checks on, FULL durability, and on macOS both full-flush settings; on the writer also write-ahead mode.
pub(super) fn configure(conn: &Connection, role: Role) -> Result<(), StorageError> {
    if role == Role::Writer {
        conn.pragma_update(None, "journal_mode", "WAL")?;
    }
    conn.pragma_update(None, "foreign_keys", true)?;
    conn.pragma_update(None, "synchronous", "FULL")?;
    if cfg!(target_os = "macos") {
        conn.pragma_update(None, "fullfsync", true)?;
        conn.pragma_update(None, "checkpoint_fullfsync", true)?;
    }
    Ok(())
}
