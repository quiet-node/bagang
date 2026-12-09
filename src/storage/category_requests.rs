//! Category requests as stored (ADR-0023 decision 11, ADR-0009): held through the journal, never deleted. A request is only held here; approval, decline, and lapse arrive with #18.

use super::categories::fold;
use super::journal::Record;
use super::{Journal, KeyId, StorageError};
use rusqlite::{OptionalExtension, params};
use serde_json::json;

/// A category request's identifier.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
#[serde(transparent)]
pub(crate) struct CategoryRequestId(pub(crate) i64);

/// A category's kind (ADR-0023 decision 6). Requests and answers name it as it is stored.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    serde::Serialize,
    serde::Deserialize,
    rmcp::schemars::JsonSchema,
)]
#[schemars(crate = "rmcp::schemars")]
#[serde(rename_all = "snake_case")]
pub(crate) enum CategoryKind {
    Spending,
    Income,
    Transfer,
}

impl CategoryKind {
    /// The name stored in the database.
    fn name(self) -> &'static str {
        match self {
            Self::Spending => "spending",
            Self::Income => "income",
            Self::Transfer => "transfer",
        }
    }

    /// The kind whose stored name is `name`.
    pub(super) fn stored(name: &str) -> Result<Self, StorageError> {
        match name {
            "spending" => Ok(Self::Spending),
            "income" => Ok(Self::Income),
            "transfer" => Ok(Self::Transfer),
            _ => Err(StorageError::Internal(
                "a category has an unknown kind".into(),
            )),
        }
    }
}

impl Journal<'_> {
    /// Holds a waiting request from the agent `key` to create the category `name` of `kind`, and journals the new row.
    ///
    /// A request for a name that a category holds, ignoring case, is refused (ADR-0009 decision 6). A request identical to one that is waiting, the same change, name, and kind from any key, is refused with the waiting request's identifier (ADR-0025 decision 15).
    pub(crate) fn request_category(
        &mut self,
        key: KeyId,
        name: &str,
        kind: CategoryKind,
    ) -> Result<CategoryRequestId, StorageError> {
        let taken: bool = self.tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM categories WHERE folded_name = ?1)",
            params![fold(name)],
            |row| row.get(0),
        )?;
        if taken {
            return Err(StorageError::CategoryNameTaken);
        }
        let waiting = self
            .tx
            .query_row(
                "SELECT id FROM category_requests
                 WHERE change = 'create' AND name = ?1 AND kind = ?2 AND state = 'waiting'",
                params![name, kind.name()],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(id) = waiting {
            return Err(StorageError::CategoryRequestWaiting(CategoryRequestId(id)));
        }
        self.tx.execute(
            "INSERT INTO category_requests (change, name, kind, key_id, state, created_batch_id)
             VALUES ('create', ?1, ?2, ?3, 'waiting', ?4)",
            params![name, kind.name(), key.0, self.batch.0],
        )?;
        let request = CategoryRequestId(self.tx.last_insert_rowid());
        let row = json!({
            "change": "create",
            "name": name,
            "kind": kind.name(),
            "key_id": key.0,
            "state": "waiting",
            "created_batch_id": self.batch.0,
            "answered_by": null,
            "applied_batch_id": null,
        });
        self.record(Record::CategoryRequest(request), None, None, Some(&row))?;
        Ok(request)
    }
}

#[cfg(test)]
mod tests;
