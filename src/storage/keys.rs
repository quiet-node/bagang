//! Keys as stored (ADR-0023 decision 10, ADR-0005): created and removed through the journal, never deleted, a name never reused.

use super::{BatchId, Journal, Reader, StorageError};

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
    /// Stores a new key with the SHA-256 `hash` of the key, and journals the whole row. A name that any key holds or held is refused.
    #[cfg_attr(not(test), expect(dead_code, reason = "called from #29"))]
    pub(crate) fn create_key(
        &mut self,
        name: &str,
        kind: KeyKind,
        hash: &[u8; 32],
    ) -> Result<KeyId, StorageError> {
        let _ = (name, kind, hash);
        todo!()
    }

    /// Marks a key removed at the batch's time, and journals it. The row is kept. Removing a removed key changes nothing and returns false.
    #[cfg_attr(not(test), expect(dead_code, reason = "called from #29"))]
    pub(crate) fn remove_key(&mut self, key: KeyId) -> Result<bool, StorageError> {
        let _ = key;
        todo!()
    }
}

impl Reader<'_> {
    /// Every key, removed ones included, in the order they were created.
    #[cfg_attr(not(test), expect(dead_code, reason = "called from #29"))]
    pub(crate) fn keys(&self) -> Result<Vec<Key>, StorageError> {
        let _ = self.conn;
        todo!()
    }
}
