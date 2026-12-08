//! Keys as stored (ADR-0023 decision 10, ADR-0005): created and removed through the journal, never deleted, a name never reused.

use super::journal::Record;
use super::{BatchId, Journal, Reader, StorageError};
use rusqlite::{OptionalExtension, params};
use serde_json::json;

impl KeyKind {
    /// The name stored in the database.
    #[cfg_attr(not(test), expect(dead_code, reason = "called from #29"))]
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
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct KeyId(pub(super) i64);

/// What a key may do (ADR-0005 decision 5).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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
    pub(crate) removed_at: Option<jiff::Timestamp>,
}

impl Journal<'_> {
    /// Stores a new key with the SHA-256 `hash` of the key, and journals the new row, every column but the hash. A name that any key holds or held is refused.
    #[cfg_attr(not(test), expect(dead_code, reason = "called from #29"))]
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
    #[cfg_attr(not(test), expect(dead_code, reason = "called from #29"))]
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
}

impl Reader<'_> {
    /// Every key, removed ones included, in the order they were created.
    #[cfg_attr(not(test), expect(dead_code, reason = "called from #29"))]
    pub(crate) fn keys(&self) -> Result<Vec<Key>, StorageError> {
        let mut statement = self
            .conn
            .prepare("SELECT id, name, kind, created_batch_id, removed_at FROM keys ORDER BY id")?;
        let rows = statement.query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, Option<i64>>(4)?,
            ))
        })?;
        rows.map(|row| {
            let (id, name, kind, created_by, removed_at) = row?;
            Ok(Key {
                id: KeyId(id),
                name,
                kind: KeyKind::from_name(&kind)?,
                created_by: BatchId(created_by),
                removed_at: removed_at
                    .map(jiff::Timestamp::from_millisecond)
                    .transpose()
                    .map_err(|error| StorageError::Internal(Box::new(error)))?,
            })
        })
        .collect()
    }
}
