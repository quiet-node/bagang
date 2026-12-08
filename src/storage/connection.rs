//! One setup function for every connection (ADR-0011 decisions 3, 5 and 6; ADR-0017 decision 6).

use super::StorageError;
use rusqlite::Connection;
use std::path::Path;

/// What a connection is for. A read-only connection gets only the settings that are valid on it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Role {
    Writer,
    Reader,
}

/// Opens a connection to `path` for `role` and configures it. A writer creates the file when it does not exist; a reader opens it read-only, so the database refuses a write on it.
pub(super) fn open(path: &Path, role: Role) -> Result<Connection, StorageError> {
    let _ = (path, role);
    todo!()
}

/// Opens `path` read-only with no setup, to read its schema version without writing to it.
pub(super) fn open_probe(path: &Path) -> Result<Connection, StorageError> {
    let _ = path;
    todo!()
}

/// Configures a connection: foreign key checks on, FULL durability, and on macOS both full-flush settings; on the writer also write-ahead mode.
pub(super) fn configure(conn: &Connection, role: Role) -> Result<(), StorageError> {
    let _ = (conn, role);
    todo!()
}
