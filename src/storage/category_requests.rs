//! Category requests as stored (ADR-0023 decision 11, ADR-0009): held, answered by owner command, and lapsed after 7 days, through the journal, never deleted.

use super::categories::fold;
use super::journal::Record;
use super::{BatchId, Category, CategoryId, Journal, KeyId, Reader, StorageError};
use rusqlite::{OptionalExtension, params};
use serde_json::json;

/// A category request's identifier.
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
pub(crate) struct CategoryRequestId(pub(crate) i64);

/// The change a request asks for. Only a create request exists so far.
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
pub(crate) enum CategoryChange {
    Create,
}

/// The state of a request (ADR-0009 decision 4). A request stored as waiting whose 7 days have passed is lapsed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum RequestState {
    Waiting,
    Approved,
    Declined,
    Lapsed,
}

impl RequestState {
    /// The state of a request stored as `state` and held by a batch at `made_at`, given the [`lapse_cutoff`] of the time it is read: a request stored as waiting whose batch is at or before the cutoff has lapsed.
    fn stored(state: &str, made_at: i64, cutoff: i64) -> Result<Self, StorageError> {
        match state {
            "waiting" if made_at > cutoff => Ok(Self::Waiting),
            "waiting" | "lapsed" => Ok(Self::Lapsed),
            "approved" => Ok(Self::Approved),
            "declined" => Ok(Self::Declined),
            _ => Err(StorageError::Internal(
                "a category request has an unknown state".into(),
            )),
        }
    }

    /// The name stored in the database and shown in answers.
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Waiting => "waiting",
            Self::Approved => "approved",
            Self::Declined => "declined",
            Self::Lapsed => "lapsed",
        }
    }
}

/// The path an answer came by (ADR-0009 decision 5): the client's own dialog, or an owner command.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum AnsweredBy {
    Client,
    OwnerCommand,
}

impl AnsweredBy {
    /// The name stored in the database.
    fn name(self) -> &'static str {
        match self {
            Self::Client => "client",
            Self::OwnerCommand => "owner_command",
        }
    }

    /// The path whose stored name is `name`.
    fn stored(name: &str) -> Result<Self, StorageError> {
        match name {
            "client" => Ok(Self::Client),
            "owner_command" => Ok(Self::OwnerCommand),
            _ => Err(StorageError::Internal(
                "a category request has an unknown answer path".into(),
            )),
        }
    }
}

impl CategoryChange {
    /// The change whose stored name is `name`.
    fn stored(name: &str) -> Result<Self, StorageError> {
        match name {
            "create" => Ok(Self::Create),
            _ => Err(StorageError::Internal(
                "a category request has an unknown change".into(),
            )),
        }
    }
}

/// A stored request, with its state as of the time it was read.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct CategoryRequest {
    pub(crate) id: CategoryRequestId,
    pub(crate) change: CategoryChange,
    pub(crate) name: String,
    pub(crate) kind: CategoryKind,
    pub(crate) state: RequestState,
    /// The key that asked.
    pub(crate) key: KeyId,
    /// The time of the batch that held it.
    pub(crate) made_at: jiff::Timestamp,
    pub(crate) answered_by: Option<AnsweredBy>,
    /// The batch that applied it, once approved.
    pub(crate) applied_by: Option<BatchId>,
}

/// How long a request waits for an answer before it lapses, in milliseconds: 7 days (ADR-0009 decision 4).
const LAPSE_MS: i64 = 7 * 24 * 60 * 60 * 1000;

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
    /// A request for a name that a category holds, ignoring case, is refused (ADR-0009 decision 6). A request identical to one that is waiting and not lapsed, the same change and kind and the same name ignoring case, from any key, is refused with the waiting request's identifier (ADR-0025 decision 15).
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
        let folded = fold(name);
        let waiting: Vec<(i64, String)> = {
            let mut statement = self.tx.prepare(
                "SELECT category_requests.id, name FROM category_requests
                 JOIN batches ON batches.id = category_requests.created_batch_id
                 WHERE change = 'create' AND kind = ?1 AND state = 'waiting'
                     AND batches.created_at > ?2
                 ORDER BY category_requests.id",
            )?;
            let rows = statement
                .query_map(params![kind.name(), lapse_cutoff(self.now)?], |row| {
                    Ok((row.get(0)?, row.get(1)?))
                })?;
            rows.collect::<Result<_, _>>()?
        };
        // Names compare in the folded form category names use (ADR-0023 decision 19), which SQL cannot compute.
        if let Some((id, _)) = waiting.iter().find(|(_, held)| fold(held) == folded) {
            return Err(StorageError::CategoryRequestWaiting(CategoryRequestId(*id)));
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

impl Journal<'_> {
    /// Approves the waiting request `id` by owner command, and creates its category in this batch with its journal entry (ADR-0009 decision 5). The batch is the owner's, whichever path approved.
    ///
    /// A request that is answered or lapsed is refused with its state, and so is one whose name a category took since it was made, ignoring case (ADR-0009 decision 6).
    pub(crate) fn approve_category_request(
        &mut self,
        id: CategoryRequestId,
    ) -> Result<Category, StorageError> {
        let (name, kind) = self.waiting_request(id)?;
        let folded = fold(&name);
        let taken: bool = self.tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM categories WHERE folded_name = ?1)",
            params![folded],
            |row| row.get(0),
        )?;
        if taken {
            return Err(StorageError::CategoryNameTaken);
        }
        self.tx.execute(
            "INSERT INTO categories (name, folded_name, kind) VALUES (?1, ?2, ?3)",
            params![name, folded, kind.name()],
        )?;
        let category = CategoryId(self.tx.last_insert_rowid());
        let row = json!({
            "name": name,
            "kind": kind.name(),
            "merged_into_category_id": null,
        });
        self.record(Record::Category(category), None, None, Some(&row))?;
        self.answer(id, RequestState::Approved)?;
        Ok(Category {
            id: category,
            name,
            kind,
        })
    }

    /// Declines the waiting request `id` by owner command (ADR-0009 decision 5). A request that is answered or lapsed is refused with its state.
    pub(crate) fn decline_category_request(
        &mut self,
        id: CategoryRequestId,
    ) -> Result<(), StorageError> {
        self.waiting_request(id)?;
        self.answer(id, RequestState::Declined)
    }

    /// The name and kind of the request `id`, when it is still waiting at this batch's time.
    fn waiting_request(
        &self,
        id: CategoryRequestId,
    ) -> Result<(String, CategoryKind), StorageError> {
        let found: Option<(String, String, String, i64)> = self
            .tx
            .query_row(
                "SELECT category_requests.name, kind, state, batches.created_at
                 FROM category_requests
                 JOIN batches ON batches.id = category_requests.created_batch_id
                 WHERE category_requests.id = ?1",
                params![id.0],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .optional()?;
        let Some((name, kind, state, made_at)) = found else {
            return Err(StorageError::CategoryRequestNotFound(id));
        };
        match RequestState::stored(&state, made_at, lapse_cutoff(self.now)?)? {
            RequestState::Waiting => Ok((name, CategoryKind::stored(&kind)?)),
            state => Err(StorageError::CategoryRequestNotWaiting(id, state)),
        }
    }

    /// Records the owner command's answer `state` on the waiting request `id`, and for an approval this batch as the one that applied it, each field with its journal entry.
    fn answer(&mut self, id: CategoryRequestId, state: RequestState) -> Result<(), StorageError> {
        let applied = (state == RequestState::Approved).then_some(self.batch.0);
        let by = AnsweredBy::OwnerCommand.name();
        self.tx.execute(
            "UPDATE category_requests SET state = ?1, answered_by = ?2, applied_batch_id = ?3
             WHERE id = ?4",
            params![state.name(), by, applied, id.0],
        )?;
        let record = Record::CategoryRequest(id);
        self.record(
            record,
            Some("state"),
            Some(&json!(RequestState::Waiting.name())),
            Some(&json!(state.name())),
        )?;
        self.record(
            record,
            Some("answered_by"),
            Some(&json!(null)),
            Some(&json!(by)),
        )?;
        if let Some(batch) = applied {
            self.record(
                record,
                Some("applied_batch_id"),
                Some(&json!(null)),
                Some(&json!(batch)),
            )?;
        }
        Ok(())
    }
}

impl Reader<'_> {
    /// At most `limit` requests, in the order made, starting at the request `from` when given, each with its state at `now`.
    pub(crate) fn category_requests(
        &self,
        from: Option<CategoryRequestId>,
        limit: usize,
        now: jiff::Timestamp,
    ) -> Result<Vec<CategoryRequest>, StorageError> {
        let cutoff = lapse_cutoff(now.as_millisecond())?;
        let mut statement = self.conn.prepare(
            "SELECT category_requests.id, change, name, kind, state, key_id, batches.created_at,
                    answered_by, applied_batch_id
             FROM category_requests
             JOIN batches ON batches.id = category_requests.created_batch_id
             WHERE category_requests.id >= ?1
             ORDER BY category_requests.id LIMIT ?2",
        )?;
        let from = from.map_or(i64::MIN, |request| request.0);
        let limit =
            i64::try_from(limit).map_err(|error| StorageError::Internal(Box::new(error)))?;
        let rows = statement.query_map(params![from, limit], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, i64>(5)?,
                row.get::<_, i64>(6)?,
                row.get::<_, Option<String>>(7)?,
                row.get::<_, Option<i64>>(8)?,
            ))
        })?;
        rows.map(|row| {
            let (id, change, name, kind, state, key, made_at, answered_by, applied_by) = row?;
            Ok(CategoryRequest {
                id: CategoryRequestId(id),
                change: CategoryChange::stored(&change)?,
                name,
                kind: CategoryKind::stored(&kind)?,
                state: RequestState::stored(&state, made_at, cutoff)?,
                key: KeyId(key),
                made_at: jiff::Timestamp::from_millisecond(made_at)
                    .map_err(|error| StorageError::Internal(Box::new(error)))?,
                answered_by: answered_by.as_deref().map(AnsweredBy::stored).transpose()?,
                applied_by: applied_by.map(BatchId),
            })
        })
        .collect()
    }

    /// How many requests [`Reader::category_requests`] lists in all.
    pub(crate) fn category_requests_total(&self) -> Result<u64, StorageError> {
        let count: i64 =
            self.conn
                .query_row("SELECT count(*) FROM category_requests", [], |row| {
                    row.get(0)
                })?;
        u64::try_from(count).map_err(|error| StorageError::Internal(Box::new(error)))
    }
}

/// The latest batch time, in milliseconds, of a request that has lapsed at `now`: a request lapses 7 days after the batch that held it (ADR-0009 decision 4).
fn lapse_cutoff(now: i64) -> Result<i64, StorageError> {
    now.checked_sub(LAPSE_MS)
        .ok_or_else(|| StorageError::Internal("a time overflowed".into()))
}

#[cfg(test)]
mod tests;
