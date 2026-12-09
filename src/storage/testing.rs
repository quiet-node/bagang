//! What the database holds, read for tests outside this module, which never name rusqlite.

use rusqlite::Connection;
use std::path::Path;

/// A stored batch: its actor and its operation, in the order written.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct StoredBatch {
    pub(crate) actor: String,
    pub(crate) operation: String,
}

/// Every batch in the database at `path`.
pub(crate) fn batches(path: &Path) -> Vec<StoredBatch> {
    let conn = Connection::open(path).unwrap();
    let mut statement = conn
        .prepare("SELECT actor, operation FROM batches ORDER BY id")
        .unwrap();
    statement
        .query_map([], |row| {
            Ok(StoredBatch {
                actor: row.get(0)?,
                operation: row.get(1)?,
            })
        })
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

/// The new value of every journal entry, as stored JSON text or none, in the order written.
pub(crate) fn entry_values(path: &Path) -> Vec<Option<String>> {
    let conn = Connection::open(path).unwrap();
    let mut statement = conn
        .prepare("SELECT new_value FROM journal_entries ORDER BY id")
        .unwrap();
    statement
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

/// The stored hash of every key, in the order created.
pub(crate) fn key_hashes(path: &Path) -> Vec<Vec<u8>> {
    let conn = Connection::open(path).unwrap();
    let mut statement = conn.prepare("SELECT hash FROM keys ORDER BY id").unwrap();
    statement
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

/// The journal mode stored in the database file at `path`, read without changing it.
pub(crate) fn journal_mode(path: &Path) -> String {
    let conn =
        Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    conn.pragma_query_value(None, "journal_mode", |row| row.get(0))
        .unwrap()
}

/// The identifier of every batch in the database at `path`, in order.
pub(crate) fn batch_ids(path: &Path) -> Vec<i64> {
    let conn = Connection::open(path).unwrap();
    let mut statement = conn.prepare("SELECT id FROM batches ORDER BY id").unwrap();
    statement
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

/// Removes every scheduled job's stored run, as a write that failed to record it leaves the state.
pub(crate) fn forget_jobs(path: &Path) {
    let conn = Connection::open(path).unwrap();
    conn.execute("DELETE FROM scheduled_jobs", []).unwrap();
}

/// Every category request's identifier and state, in the order made.
pub(crate) fn category_requests(path: &Path) -> Vec<(i64, String)> {
    let conn = Connection::open(path).unwrap();
    let mut statement = conn
        .prepare("SELECT id, state FROM category_requests ORDER BY id")
        .unwrap();
    statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

/// Sets the schema version of the database at `path`, as a newer or older engine would leave it.
pub(crate) fn set_user_version(path: &Path, version: u32) {
    let conn = Connection::open(path).unwrap();
    conn.pragma_update(None, "user_version", version).unwrap();
}

/// The schema version of the database at `path`.
pub(crate) fn user_version(path: &Path) -> u32 {
    let conn =
        Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    conn.pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap()
}

/// Adds the category `name` of `kind`, as an approved request will.
pub(crate) fn add_category(path: &Path, name: &str, kind: &str) {
    let conn = Connection::open(path).unwrap();
    conn.execute(
        "INSERT INTO categories (name, folded_name, kind) VALUES (?1, ?2, ?3)",
        rusqlite::params![name, super::categories::fold(name), kind],
    )
    .unwrap();
}

/// Marks the category `from` as merged into `into`, as an approved merge will.
pub(crate) fn merge_category(path: &Path, from: i64, into: i64) {
    let conn = Connection::open(path).unwrap();
    conn.execute(
        "UPDATE categories SET merged_into_category_id = ?2 WHERE id = ?1",
        rusqlite::params![from, into],
    )
    .unwrap();
}

/// Every category's identifier, name, and kind, merged ones included, in the order made.
pub(crate) fn categories(path: &Path) -> Vec<(i64, String, String)> {
    let conn = Connection::open(path).unwrap();
    let mut statement = conn
        .prepare("SELECT id, name, kind FROM categories ORDER BY id")
        .unwrap();
    statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

/// Every category's name, folded name, and the category it was merged into, in the order made.
pub(crate) fn folded_names(path: &Path) -> Vec<(String, String, Option<i64>)> {
    let conn = Connection::open(path).unwrap();
    let mut statement = conn
        .prepare("SELECT name, folded_name, merged_into_category_id FROM categories ORDER BY id")
        .unwrap();
    statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}
