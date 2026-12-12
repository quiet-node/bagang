//! Category requests as stored (ADR-0023 decision 11, ADR-0009): held, answered through the client or by owner command, and lapsed after 7 days, through the journal, never deleted. An approval applies its change in the owner's batch: a create, a rename, a merge, or a change of kind.

use super::categories::fold;
use super::journal::Record;
use super::rules::{RuleId, Setter};
use super::{BatchId, Category, CategoryId, Journal, KeyId, Reader, StorageError, TransactionId};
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

/// The change a request asks for (ADR-0009 decision 1). An answer shows it as `change` beside its own fields.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "change", rename_all = "snake_case")]
pub(crate) enum CategoryChange {
    /// A new category of this name and kind.
    Create { name: String, kind: CategoryKind },
    /// A new name for the category.
    Rename { category: CategoryId, name: String },
    /// The category merged into `into`, which takes its rules and transactions (ADR-0004 decision 12).
    Merge {
        category: CategoryId,
        into: CategoryId,
    },
    /// A new kind for the category.
    ChangeKind {
        category: CategoryId,
        kind: CategoryKind,
    },
}

/// The field of a category's journal entry that records its merge into another, the batch that the undo of a merge names (ADR-0003 decision 5).
pub(super) const MERGED: &str = "merged_into_category_id";

/// A change as stored: its name, the category it names, the category a merge keeps, its name, and its kind.
type Columns<'c> = (
    &'static str,
    Option<i64>,
    Option<i64>,
    Option<&'c str>,
    Option<&'static str>,
);

impl CategoryChange {
    /// The stored columns of this change.
    fn columns(&self) -> Columns<'_> {
        match self {
            Self::Create { name, kind } => ("create", None, None, Some(name), Some(kind.name())),
            Self::Rename { category, name } => ("rename", Some(category.0), None, Some(name), None),
            Self::Merge { category, into } => ("merge", Some(category.0), Some(into.0), None, None),
            Self::ChangeKind { category, kind } => (
                "change_kind",
                Some(category.0),
                None,
                None,
                Some(kind.name()),
            ),
        }
    }

    /// The change stored in these columns.
    fn stored(
        change: &str,
        category: Option<i64>,
        into: Option<i64>,
        name: Option<String>,
        kind: Option<String>,
    ) -> Result<Self, StorageError> {
        let kind = kind.as_deref().map(CategoryKind::stored).transpose()?;
        match (
            change,
            category.map(CategoryId),
            into.map(CategoryId),
            name,
            kind,
        ) {
            ("create", None, None, Some(name), Some(kind)) => Ok(Self::Create { name, kind }),
            ("rename", Some(category), None, Some(name), None) => {
                Ok(Self::Rename { category, name })
            }
            ("merge", Some(category), Some(into), None, None) => Ok(Self::Merge { category, into }),
            ("change_kind", Some(category), None, None, Some(kind)) => {
                Ok(Self::ChangeKind { category, kind })
            }
            _ => Err(StorageError::Internal(
                "a category request has an unknown change".into(),
            )),
        }
    }

    /// The journaled fields of existing categories that, changed after the request was made, leave it stale: the field the change itself writes, whose newer value it would overwrite, and the merge of each category it names.
    fn watched(&self) -> Vec<(CategoryId, &'static str)> {
        match self {
            Self::Create { .. } => Vec::new(),
            Self::Rename { category, .. } => vec![(*category, "name"), (*category, MERGED)],
            Self::ChangeKind { category, .. } => vec![(*category, "kind"), (*category, MERGED)],
            Self::Merge { category, into } => vec![(*category, MERGED), (*into, MERGED)],
        }
    }

    /// Whether `other` asks for the same change, with names compared in the folded form category names use (ADR-0023 decision 19).
    fn same(&self, other: &Self) -> bool {
        match (self, other) {
            (
                Self::Create { name, kind },
                Self::Create {
                    name: other_name,
                    kind: other_kind,
                },
            ) => kind == other_kind && fold(name) == fold(other_name),
            (
                Self::Rename { category, name },
                Self::Rename {
                    category: other_category,
                    name: other_name,
                },
            ) => category == other_category && fold(name) == fold(other_name),
            _ => self == other,
        }
    }
}

/// What an approval applied: the category as the change left it, and for a merge, what moved into that category.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Approval {
    pub(crate) category: Category,
    pub(crate) merged: Option<Merged>,
}

/// What a merge moved: the category merged away, and how many of its rules in force and its transactions moved.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct Merged {
    pub(crate) category: CategoryId,
    pub(crate) rules: u64,
    pub(crate) transactions: u64,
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

/// A stored request, with its state as of the time it was read.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct CategoryRequest {
    pub(crate) id: CategoryRequestId,
    #[serde(flatten)]
    pub(crate) change: CategoryChange,
    pub(crate) state: RequestState,
    /// The key that asked.
    pub(crate) key: KeyId,
    /// The time of the batch that held it.
    pub(crate) made_at: jiff::Timestamp,
    pub(crate) answered_by: Option<AnsweredBy>,
    /// The batch that applied it, once approved.
    pub(crate) applied_by: Option<BatchId>,
    /// The name the category a rename, a merge, or a change of kind names holds now, so the owner reads which category it is.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) category_name: Option<String>,
    /// The name the category a merge keeps holds now.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) into_name: Option<String>,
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
    /// Holds a waiting request from the agent `key` for `change`, and journals the new row. Nothing changes until the owner approves it (ADR-0009 decision 1).
    ///
    /// A change that cannot apply to the categories as they are is refused before it reaches the owner, as [`Journal::check_change`] says. A request identical to one that is waiting and not lapsed, from any key, is refused with the waiting request's identifier (ADR-0025 decision 15).
    pub(crate) fn request_category(
        &mut self,
        key: KeyId,
        change: &CategoryChange,
    ) -> Result<CategoryRequestId, StorageError> {
        self.check_change(change)?;
        if let Some(waiting) = self.waiting_twin(change)? {
            return Err(StorageError::CategoryRequestWaiting(waiting));
        }
        let (asked, category, into, name, kind) = change.columns();
        self.tx.execute(
            "INSERT INTO category_requests (change, category_id, into_category_id, name, kind, key_id, state, created_batch_id)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'waiting', ?7)",
            params![asked, category, into, name, kind, key.0, self.batch.0],
        )?;
        let request = CategoryRequestId(self.tx.last_insert_rowid());
        let row = json!({
            "change": asked,
            "category_id": category,
            "into_category_id": into,
            "name": name,
            "kind": kind,
            "key_id": key.0,
            "state": "waiting",
            "created_batch_id": self.batch.0,
            "answered_by": null,
            "applied_batch_id": null,
        });
        self.record(Record::CategoryRequest(request), None, None, Some(&row))?;
        Ok(request)
    }

    /// Refuses `change` when it cannot apply to the categories as they are now: a category it names that does not exist or is merged into another, a name a category holds ignoring case (ADR-0009 decision 6), a merge of two categories of different kinds (ADR-0009 decision 7), a change of kind to the kind the category has, or a change of kind of a category that another category is merged into, as [`Journal::holds_no_merge`] says. A request is checked when it is made and again when it is approved.
    fn check_change(&self, change: &CategoryChange) -> Result<(), StorageError> {
        match change {
            CategoryChange::Create { name, .. } => self.name_free(name),
            CategoryChange::Rename { category, name } => {
                self.offered_category(*category)?;
                self.name_free(name)
            }
            CategoryChange::Merge { category, into } => {
                if self.offered_category(*category)? == self.offered_category(*into)? {
                    Ok(())
                } else {
                    Err(StorageError::CategoryKindsDiffer {
                        category: *category,
                        into: *into,
                    })
                }
            }
            CategoryChange::ChangeKind { category, kind } => {
                if self.offered_category(*category)? == *kind {
                    Err(StorageError::CategoryKindUnchanged(*category))
                } else {
                    self.holds_no_merge(*category)
                }
            }
        }
    }

    /// Refuses a change of the kind of `category`, or the owner's undo of one, while another category is merged into it, naming the newest such merge: the transactions the merge moved would change kind with it, though they came from a category of the old kind (ADR-0009 decisions 5 and 7). The owner undoes that merge first.
    pub(super) fn holds_no_merge(&self, category: CategoryId) -> Result<(), StorageError> {
        let merge: Option<(i64, i64)> = self
            .tx
            .query_row(
                "SELECT categories.id, journal_entries.batch_id FROM categories
                 JOIN journal_entries ON journal_entries.category_id = categories.id
                 WHERE categories.merged_into_category_id = ?1 AND journal_entries.field = ?2
                 ORDER BY journal_entries.id DESC LIMIT 1",
                params![category.0, MERGED],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        match merge {
            Some((merged, batch)) => Err(StorageError::CategoryHoldsMerge {
                category,
                merged: CategoryId(merged),
                batch: BatchId(batch),
            }),
            None => Ok(()),
        }
    }

    /// Refuses a name that a category holds, a merged one or the category being renamed included, ignoring case (ADR-0009 decision 6).
    fn name_free(&self, name: &str) -> Result<(), StorageError> {
        let taken: bool = self.tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM categories WHERE folded_name = ?1)",
            params![fold(name)],
            |row| row.get(0),
        )?;
        if taken {
            Err(StorageError::CategoryNameTaken)
        } else {
            Ok(())
        }
    }

    /// The waiting request, not lapsed, from any key, that asks for the same change as `change`.
    fn waiting_twin(
        &self,
        change: &CategoryChange,
    ) -> Result<Option<CategoryRequestId>, StorageError> {
        let (asked, ..) = change.columns();
        let mut statement = self.tx.prepare(
            "SELECT category_requests.id, change, category_id, into_category_id, name, kind
             FROM category_requests
             JOIN batches ON batches.id = category_requests.created_batch_id
             WHERE change = ?1 AND state = 'waiting' AND batches.created_at > ?2
             ORDER BY category_requests.id",
        )?;
        let rows = statement.query_map(params![asked, lapse_cutoff(self.now)?], |row| {
            Ok((
                CategoryRequestId(row.get(0)?),
                row.get::<_, String>(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
                row.get(5)?,
            ))
        })?;
        for row in rows {
            let (id, stored, category, into, name, kind) = row?;
            // Names compare in the folded form category names use (ADR-0023 decision 19), which SQL cannot compute.
            if CategoryChange::stored(&stored, category, into, name, kind)?.same(change) {
                return Ok(Some(id));
            }
        }
        Ok(None)
    }
}

impl Journal<'_> {
    /// Approves the waiting request `id`, answered by the path `by`, and applies its change in this batch, each change with its journal entry (ADR-0009 decision 5). The batch is the owner's, whichever path approved.
    ///
    /// A request that is answered or lapsed is refused with its state. A request is never applied to categories that changed under it; it is refused, and stays waiting, when a later batch changed the name or the kind it would change, so that newer work is never overwritten (ADR-0003 decision 5), or merged away a category it names, or when [`Journal::check_change`] refuses it now, such as a name a category took since it was made.
    pub(crate) fn approve_category_request(
        &mut self,
        id: CategoryRequestId,
        by: AnsweredBy,
    ) -> Result<Approval, StorageError> {
        let (change, made_by) = self.waiting_request(id)?;
        for (category, field) in change.watched() {
            self.unchanged_since(category, field, made_by)?;
        }
        self.check_change(&change)?;
        let approval = match change {
            CategoryChange::Create { name, kind } => Approval {
                category: self.create_category(name, kind)?,
                merged: None,
            },
            CategoryChange::Rename { category, name } => Approval {
                category: self.rename_category(category, name)?,
                merged: None,
            },
            CategoryChange::Merge { category, into } => {
                let merged = self.merge_category(category, into)?;
                Approval {
                    category: self.stored_category(into)?,
                    merged: Some(merged),
                }
            }
            CategoryChange::ChangeKind { category, kind } => Approval {
                category: self.change_kind(category, kind)?,
                merged: None,
            },
        };
        self.answer(id, RequestState::Approved, by)?;
        Ok(approval)
    }

    /// Declines the waiting request `id`, answered by the path `by` (ADR-0009 decision 5). A request that is answered or lapsed is refused with its state.
    pub(crate) fn decline_category_request(
        &mut self,
        id: CategoryRequestId,
        by: AnsweredBy,
    ) -> Result<(), StorageError> {
        self.waiting_request(id)?;
        self.answer(id, RequestState::Declined, by)
    }

    /// The change of the request `id` and the batch that held it, when it is still waiting at this batch's time.
    fn waiting_request(
        &self,
        id: CategoryRequestId,
    ) -> Result<(CategoryChange, BatchId), StorageError> {
        let found = self
            .tx
            .query_row(
                "SELECT change, category_id, into_category_id, name, kind, state, created_batch_id,
                        batches.created_at
                 FROM category_requests
                 JOIN batches ON batches.id = category_requests.created_batch_id
                 WHERE category_requests.id = ?1",
                params![id.0],
                |row| {
                    Ok((
                        (
                            row.get::<_, String>(0)?,
                            row.get(1)?,
                            row.get(2)?,
                            row.get(3)?,
                            row.get(4)?,
                        ),
                        row.get::<_, String>(5)?,
                        BatchId(row.get(6)?),
                        row.get::<_, i64>(7)?,
                    ))
                },
            )
            .optional()?;
        let Some(((change, category, into, name, kind), state, made_by, made_at)) = found else {
            return Err(StorageError::CategoryRequestNotFound(id));
        };
        match RequestState::stored(&state, made_at, lapse_cutoff(self.now)?)? {
            RequestState::Waiting => Ok((
                CategoryChange::stored(&change, category, into, name, kind)?,
                made_by,
            )),
            state => Err(StorageError::CategoryRequestNotWaiting(id, state)),
        }
    }

    /// Refuses when a batch after `made_by` changed `field` of `category`, as its journal entry shows. Batches are ordered by their identifier, not by the clock (ADR-0003 decision 4).
    fn unchanged_since(
        &self,
        category: CategoryId,
        field: &str,
        made_by: BatchId,
    ) -> Result<(), StorageError> {
        let changed: Option<i64> = self
            .tx
            .query_row(
                "SELECT batch_id FROM journal_entries
                 WHERE batch_id > ?1 AND category_id = ?2 AND field = ?3
                 ORDER BY id LIMIT 1",
                params![made_by.0, category.0, field],
                |row| row.get(0),
            )
            .optional()?;
        match changed {
            Some(batch) => Err(StorageError::CategoryChanged {
                category,
                batch: BatchId(batch),
            }),
            None => Ok(()),
        }
    }

    /// The category `category` as stored.
    fn stored_category(&self, category: CategoryId) -> Result<Category, StorageError> {
        let (name, kind): (String, String) = self.tx.query_row(
            "SELECT name, kind FROM categories WHERE id = ?1",
            params![category.0],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        Ok(Category {
            id: category,
            name,
            kind: CategoryKind::stored(&kind)?,
        })
    }

    /// Creates the category `name` of `kind`, and journals the new row.
    fn create_category(
        &mut self,
        name: String,
        kind: CategoryKind,
    ) -> Result<Category, StorageError> {
        self.tx.execute(
            "INSERT INTO categories (name, folded_name, kind) VALUES (?1, ?2, ?3)",
            params![name, fold(&name), kind.name()],
        )?;
        let category = CategoryId(self.tx.last_insert_rowid());
        let row = json!({
            "name": name,
            "kind": kind.name(),
            "merged_into_category_id": null,
        });
        self.record(Record::Category(category), None, None, Some(&row))?;
        Ok(Category {
            id: category,
            name,
            kind,
        })
    }

    /// Gives `category` the name `name`, with its journal entry.
    fn rename_category(
        &mut self,
        category: CategoryId,
        name: String,
    ) -> Result<Category, StorageError> {
        let old = self.stored_category(category)?;
        self.tx.execute(
            "UPDATE categories SET name = ?1, folded_name = ?2 WHERE id = ?3",
            params![name, fold(&name), category.0],
        )?;
        self.record(
            Record::Category(category),
            Some("name"),
            Some(&json!(old.name)),
            Some(&json!(name)),
        )?;
        Ok(Category { name, ..old })
    }

    /// Gives `category` the kind `kind`, with its journal entry. Its transactions count under the new kind from now on (ADR-0004 decision 8).
    fn change_kind(
        &mut self,
        category: CategoryId,
        kind: CategoryKind,
    ) -> Result<Category, StorageError> {
        let old = self.stored_category(category)?;
        self.tx.execute(
            "UPDATE categories SET kind = ?1 WHERE id = ?2",
            params![kind.name(), category.0],
        )?;
        self.record(
            Record::Category(category),
            Some("kind"),
            Some(&json!(old.kind.name())),
            Some(&json!(kind.name())),
        )?;
        Ok(Category { kind, ..old })
    }

    /// Merges `category` into `into` (ADR-0004 decision 12, ADR-0023 decision 6). Each rule in force moves to `into` with every transaction whose current category it set; every other transaction of `category`, in any state, takes `into`, set by this batch; and `category` is kept, marked merged into `into`. Each change has its journal entry holding the old category and what set it, so the owner undo of the merge restores them (ADR-0003 decision 5). A rule out of force keeps its category.
    fn merge_category(
        &mut self,
        category: CategoryId,
        into: CategoryId,
    ) -> Result<Merged, StorageError> {
        let rules: Vec<RuleId> = {
            let mut statement = self.tx.prepare(
                "SELECT id FROM rules WHERE category_id = ?1 AND undone_by_batch_id IS NULL
                 ORDER BY id",
            )?;
            let rows = statement.query_map(params![category.0], |row| row.get(0).map(RuleId))?;
            rows.collect::<Result<_, _>>()?
        };
        let mut transactions: u64 = 0;
        for rule in &rules {
            let moved = self.set_rule_category(*rule, category, into)?;
            transactions = transactions.checked_add(moved).ok_or_else(overflow)?;
        }
        let direct: Vec<TransactionId> = {
            let mut statement = self
                .tx
                .prepare("SELECT id FROM transactions WHERE category_id = ?1 ORDER BY id")?;
            let rows =
                statement.query_map(params![category.0], |row| row.get(0).map(TransactionId))?;
            rows.collect::<Result<_, _>>()?
        };
        let batch = self.batch();
        for transaction in direct {
            let held = self.category_of(transaction)?;
            self.put_category(transaction, held, Some((into, Setter::Batch(batch))), None)?;
            transactions = transactions.checked_add(1).ok_or_else(overflow)?;
        }
        self.tx.execute(
            "UPDATE categories SET merged_into_category_id = ?1 WHERE id = ?2",
            params![into.0, category.0],
        )?;
        self.record(
            Record::Category(category),
            Some(MERGED),
            Some(&json!(null)),
            Some(&json!(into.0)),
        )?;
        Ok(Merged {
            category,
            rules: u64::try_from(rules.len())
                .map_err(|error| StorageError::Internal(Box::new(error)))?,
            transactions,
        })
    }

    /// Records the answer `state` on the waiting request `id` with the path `by` it came by, and for an approval this batch as the one that applied it, each field with its journal entry.
    fn answer(
        &mut self,
        id: CategoryRequestId,
        state: RequestState,
        by: AnsweredBy,
    ) -> Result<(), StorageError> {
        let applied = (state == RequestState::Approved).then_some(self.batch.0);
        let by = by.name();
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
            "SELECT category_requests.id, change, category_requests.category_id, into_category_id,
                    category_requests.name, category_requests.kind, state, key_id,
                    batches.created_at, answered_by, applied_batch_id, named.name, kept.name
             FROM category_requests
             JOIN batches ON batches.id = category_requests.created_batch_id
             LEFT JOIN categories AS named ON named.id = category_requests.category_id
             LEFT JOIN categories AS kept ON kept.id = category_requests.into_category_id
             WHERE category_requests.id >= ?1
             ORDER BY category_requests.id LIMIT ?2",
        )?;
        let from = from.map_or(i64::MIN, |request| request.0);
        let limit =
            i64::try_from(limit).map_err(|error| StorageError::Internal(Box::new(error)))?;
        let rows = statement.query_map(params![from, limit], |row| {
            Ok((
                CategoryRequestId(row.get(0)?),
                (
                    row.get::<_, String>(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                ),
                row.get::<_, String>(6)?,
                KeyId(row.get(7)?),
                row.get::<_, i64>(8)?,
                row.get::<_, Option<String>>(9)?,
                row.get::<_, Option<i64>>(10)?,
                (row.get(11)?, row.get(12)?),
            ))
        })?;
        rows.map(|row| {
            let (
                id,
                (change, category, into, name, kind),
                state,
                key,
                made_at,
                answered_by,
                applied_by,
                (category_name, into_name),
            ) = row?;
            Ok(CategoryRequest {
                id,
                change: CategoryChange::stored(&change, category, into, name, kind)?,
                state: RequestState::stored(&state, made_at, cutoff)?,
                key,
                made_at: jiff::Timestamp::from_millisecond(made_at)
                    .map_err(|error| StorageError::Internal(Box::new(error)))?,
                answered_by: answered_by.as_deref().map(AnsweredBy::stored).transpose()?,
                applied_by: applied_by.map(BatchId),
                category_name,
                into_name,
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

/// The error of a count that overflowed.
fn overflow() -> StorageError {
    StorageError::Internal("a count overflowed".into())
}

#[cfg(test)]
mod tests;
