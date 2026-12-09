//! Categories as stored (ADR-0023 decisions 6 and 19): each with its name and kind, unique ignoring case, kept when merged into another.

use super::{CategoryKind, Reader, StorageError};
use rusqlite::params;

/// A category's identifier.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    serde::Serialize,
    serde::Deserialize,
    rmcp::schemars::JsonSchema,
)]
#[schemars(crate = "rmcp::schemars")]
#[serde(transparent)]
pub(crate) struct CategoryId(pub(crate) i64);

/// A category that is offered: one not merged into another.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct Category {
    pub(crate) id: CategoryId,
    pub(crate) name: String,
    pub(crate) kind: CategoryKind,
}

/// `name` with upper and lower case folded, beyond ASCII: upper case first, so that a letter such as ß folds with its upper-case spelling, then lower case. Two names are the same category name when their folds are equal (ADR-0023 decision 19).
pub(super) fn fold(name: &str) -> String {
    name.to_uppercase().to_lowercase()
}

impl Reader<'_> {
    /// At most `limit` offered categories, in the order made, starting at the category `from` when given.
    pub(crate) fn categories(
        &self,
        from: Option<CategoryId>,
        limit: usize,
    ) -> Result<Vec<Category>, StorageError> {
        let mut statement = self.conn.prepare(
            "SELECT id, name, kind FROM categories
             WHERE merged_into_category_id IS NULL AND id >= ?1
             ORDER BY id LIMIT ?2",
        )?;
        let from = from.map_or(i64::MIN, |category| category.0);
        let limit =
            i64::try_from(limit).map_err(|error| StorageError::Internal(Box::new(error)))?;
        let rows = statement.query_map(params![from, limit], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })?;
        rows.map(|row| {
            let (id, name, kind) = row?;
            Ok(Category {
                id: CategoryId(id),
                name,
                kind: CategoryKind::stored(&kind)?,
            })
        })
        .collect()
    }

    /// How many categories [`Reader::categories`] lists in all.
    pub(crate) fn categories_total(&self) -> Result<u64, StorageError> {
        let count: i64 = self.conn.query_row(
            "SELECT count(*) FROM categories WHERE merged_into_category_id IS NULL",
            [],
            |row| row.get(0),
        )?;
        u64::try_from(count).map_err(|error| StorageError::Internal(Box::new(error)))
    }
}

#[cfg(test)]
mod tests;
