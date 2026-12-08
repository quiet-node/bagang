//! Keys as stored (ADR-0023 decision 10, ADR-0005): created and removed through the journal, never deleted, a name never reused.

use super::journal::Record;
use super::{BatchId, Journal, Reader, StorageError};
use rusqlite::{OptionalExtension, params};
use serde_json::json;

impl KeyKind {
    /// The name stored in the database.
    fn name(self) -> &'static str {
        match self {
            Self::ReadOnly => "read_only",
            Self::Sorter => "sorter",
            Self::Full => "full",
        }
    }

    fn from_name(name: &str) -> Result<Self, StorageError> {
        match name {
            "read_only" => Ok(Self::ReadOnly),
            "sorter" => Ok(Self::Sorter),
            "full" => Ok(Self::Full),
            _ => Err(StorageError::Internal("a key has an unknown kind".into())),
        }
    }
}

/// A key's identifier.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
#[serde(transparent)]
pub(crate) struct KeyId(pub(crate) i64);

/// What a key may do (ADR-0005 decision 5). Requests and answers name a kind as it is stored: `read_only`, `sorter`, or `full`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum KeyKind {
    ReadOnly,
    Sorter,
    Full,
}

/// A stored key. It holds the hash of the key, never the key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Key {
    pub(crate) id: KeyId,
    pub(crate) name: String,
    pub(crate) kind: KeyKind,
    pub(crate) created_by: BatchId,
    /// The time of the batch that created it.
    pub(crate) created_at: jiff::Timestamp,
    pub(crate) removed_at: Option<jiff::Timestamp>,
}

/// A key as the database a restore replaces holds it, read so the restore can carry it forward.
#[derive(Debug)]
pub(super) struct CarriedKey {
    pub(super) id: i64,
    pub(super) name: String,
    pub(super) kind: String,
    pub(super) hash: Vec<u8>,
    pub(super) removed_at: Option<i64>,
}

impl Journal<'_> {
    /// Stores a new key with the SHA-256 `hash` of the key, and journals the new row, every column but the hash. A name that any key holds or held is refused.
    pub(crate) fn create_key(
        &mut self,
        name: &str,
        kind: KeyKind,
        hash: &[u8; 32],
    ) -> Result<KeyId, StorageError> {
        let taken = self
            .tx
            .query_row("SELECT 1 FROM keys WHERE name = ?1", params![name], |_| {
                Ok(())
            })
            .optional()?
            .is_some();
        if taken {
            return Err(StorageError::KeyNameTaken);
        }
        self.tx.execute(
            "INSERT INTO keys (name, kind, hash, created_batch_id) VALUES (?1, ?2, ?3, ?4)",
            params![name, kind.name(), hash.as_slice(), self.batch.0],
        )?;
        let key = KeyId(self.tx.last_insert_rowid());
        // The entry holds the row under its column names, without the hash: history is shown to agents, and the hash is no part of what changed for them.
        let row = json!({
            "name": name,
            "kind": kind.name(),
            "created_batch_id": self.batch.0,
            "removed_at": null,
        });
        self.record(Record::Key(key), None, None, Some(&row))?;
        Ok(key)
    }

    /// Marks a key removed at the batch's time, and journals it. The row is kept. Removing a removed key changes nothing and returns false.
    pub(crate) fn remove_key(&mut self, key: KeyId) -> Result<bool, StorageError> {
        let removed_at: Option<i64> = self
            .tx
            .query_row(
                "SELECT removed_at FROM keys WHERE id = ?1",
                params![key.0],
                |row| row.get(0),
            )
            .optional()?
            .ok_or(StorageError::KeyNotFound)?;
        if removed_at.is_some() {
            return Ok(false);
        }
        self.tx.execute(
            "UPDATE keys SET removed_at = ?1 WHERE id = ?2",
            params![self.now, key.0],
        )?;
        self.record(
            Record::Key(key),
            Some("removed_at"),
            None,
            Some(&json!(self.now)),
        )?;
        Ok(true)
    }

    /// Carries one key of the replaced database into the restored one, so a restore never makes a removed key active again and never frees a used name (readiness finding SEC-4).
    ///
    /// A key the restored database holds active, and the replaced one held removed, is removed again at the time it was removed. A key the restored database lacks is added as removed, under its identifier when that is free, at the time it was removed or, for a key still active, at the restore. A key whose name another key holds in the restored database cannot be added, and stays unknown.
    pub(super) fn carry_key(&mut self, key: &CarriedKey) -> Result<(), StorageError> {
        let current: Option<(i64, Option<i64>)> = self
            .tx
            .query_row(
                "SELECT id, removed_at FROM keys WHERE hash = ?1",
                params![key.hash],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        match current {
            Some((id, None)) => {
                if let Some(removed_at) = key.removed_at {
                    self.tx.execute(
                        "UPDATE keys SET removed_at = ?1 WHERE id = ?2",
                        params![removed_at, id],
                    )?;
                    self.record(
                        Record::Key(KeyId(id)),
                        Some("removed_at"),
                        None,
                        Some(&json!(removed_at)),
                    )?;
                }
            }
            Some((_, Some(_))) => {}
            None => self.add_removed(key)?,
        }
        Ok(())
    }

    /// Adds a key the restored database lacks, as removed.
    fn add_removed(&mut self, key: &CarriedKey) -> Result<(), StorageError> {
        let taken = |sql: &str, value: &dyn rusqlite::ToSql| {
            self.tx
                .query_row(sql, params![value], |_| Ok(()))
                .optional()
                .map(|found| found.is_some())
        };
        if taken("SELECT 1 FROM keys WHERE name = ?1", &key.name)? {
            return Ok(());
        }
        let id = (!taken("SELECT 1 FROM keys WHERE id = ?1", &key.id)?).then_some(key.id);
        let removed_at = key.removed_at.unwrap_or(self.now);
        self.tx.execute(
            "INSERT INTO keys (id, name, kind, hash, created_batch_id, removed_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![id, key.name, key.kind, key.hash, self.batch.0, removed_at],
        )?;
        let added = KeyId(self.tx.last_insert_rowid());
        let row = json!({
            "name": key.name,
            "kind": key.kind,
            "created_batch_id": self.batch.0,
            "removed_at": removed_at,
        });
        self.record(Record::Key(added), None, None, Some(&row))
    }
}

/// Reads a key's row selected as `keys.id, keys.name, keys.kind, keys.created_batch_id, batches.created_at, keys.removed_at`, its batch joined for the time it was created.
fn key_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<RawKey> {
    Ok(RawKey {
        id: row.get(0)?,
        name: row.get(1)?,
        kind: row.get(2)?,
        created_by: row.get(3)?,
        created_at: row.get(4)?,
        removed_at: row.get(5)?,
    })
}

/// A key's row before its kind and times are checked.
struct RawKey {
    id: i64,
    name: String,
    kind: String,
    created_by: i64,
    created_at: i64,
    removed_at: Option<i64>,
}

impl RawKey {
    fn into_key(self) -> Result<Key, StorageError> {
        let time = |millis| {
            jiff::Timestamp::from_millisecond(millis)
                .map_err(|error| StorageError::Internal(Box::new(error)))
        };
        Ok(Key {
            id: KeyId(self.id),
            name: self.name,
            kind: KeyKind::from_name(&self.kind)?,
            created_by: BatchId(self.created_by),
            created_at: time(self.created_at)?,
            removed_at: self.removed_at.map(time).transpose()?,
        })
    }
}

impl Reader<'_> {
    /// At most `limit` keys, removed ones included, in the order they were created, starting at the key `from` when given.
    pub(crate) fn keys(&self, from: Option<KeyId>, limit: usize) -> Result<Vec<Key>, StorageError> {
        let mut statement = self.conn.prepare(
            "SELECT keys.id, keys.name, keys.kind, keys.created_batch_id, batches.created_at, keys.removed_at
             FROM keys JOIN batches ON batches.id = keys.created_batch_id
             WHERE keys.id >= ?1 ORDER BY keys.id LIMIT ?2",
        )?;
        let from = from.map_or(i64::MIN, |key| key.0);
        let limit =
            i64::try_from(limit).map_err(|error| StorageError::Internal(Box::new(error)))?;
        let rows = statement.query_map(params![from, limit], key_from_row)?;
        rows.map(|row| row?.into_key()).collect()
    }

    /// Every key that is not removed, in the order they were created.
    pub(crate) fn active_keys(&self) -> Result<Vec<Key>, StorageError> {
        let mut statement = self.conn.prepare(
            "SELECT keys.id, keys.name, keys.kind, keys.created_batch_id, batches.created_at, keys.removed_at
             FROM keys JOIN batches ON batches.id = keys.created_batch_id
             WHERE keys.removed_at IS NULL ORDER BY keys.id",
        )?;
        let rows = statement.query_map([], key_from_row)?;
        rows.map(|row| row?.into_key()).collect()
    }

    /// How many keys exist, removed ones included.
    pub(crate) fn key_count(&self) -> Result<u64, StorageError> {
        let count: i64 = self
            .conn
            .query_row("SELECT count(*) FROM keys", [], |row| row.get(0))?;
        u64::try_from(count).map_err(|error| StorageError::Internal(Box::new(error)))
    }

    /// The key whose SHA-256 hash is `hash`, removed or not (ADR-0005 decision 3).
    pub(crate) fn key_by_hash(&self, hash: &[u8; 32]) -> Result<Option<Key>, StorageError> {
        self.conn
            .query_row(
                "SELECT keys.id, keys.name, keys.kind, keys.created_batch_id, batches.created_at, keys.removed_at
                 FROM keys JOIN batches ON batches.id = keys.created_batch_id
                 WHERE keys.hash = ?1",
                params![hash.as_slice()],
                key_from_row,
            )
            .optional()?
            .map(RawKey::into_key)
            .transpose()
    }
}
