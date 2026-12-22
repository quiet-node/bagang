//! The change journal as read for History (ADR-0025 decision 1): each entry with its batch's time, actor, and operation, and each batch that wrote no entry as one row, newest first (ADR-0025 decision 30).

use super::{
    AccountId, BatchId, CategoryId, CategoryRequestId, ConnectionId, ImportId, KeyId, LinkId,
    Reader, Record, RefusalId, RuleId, StorageError, TransactionId,
};
use rusqlite::{OptionalExtension, params};

/// A journal entry's identifier. It only grows.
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
pub(crate) struct EntryId(pub(crate) i64);

/// The row where a page of History starts: an entry, or a batch that wrote no entry. History shows it as `{"entry": 12}` or `{"batch": 7}` (ADR-0025 decision 30).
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
pub(crate) enum Place {
    Entry(EntryId),
    Batch(BatchId),
}

/// Who made a batch, as History shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ActorKind {
    Agent,
    Owner,
    Engine,
}

impl ActorKind {
    /// The actor whose stored name is `name`.
    pub(super) fn stored(name: &str) -> Result<Self, StorageError> {
        match name {
            "agent" => Ok(Self::Agent),
            "owner" => Ok(Self::Owner),
            "engine" => Ok(Self::Engine),
            _ => Err(StorageError::Internal(
                "a batch has an unknown actor".into(),
            )),
        }
    }
}

/// One journal entry with its batch's facts, or a batch that wrote no entry, such as an undo that found its rule settled, with no `id`, `record`, `field`, or values (ADR-0025 decision 30). `agent` is the key's name when an agent made the batch. A value is JSON, and `None` is no value.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub(crate) struct Entry {
    pub(crate) id: Option<EntryId>,
    pub(crate) batch: BatchId,
    pub(crate) at: jiff::Timestamp,
    pub(crate) actor: ActorKind,
    pub(crate) agent: Option<String>,
    pub(crate) operation: String,
    pub(crate) record: Option<Record>,
    pub(crate) field: Option<String>,
    pub(crate) old: Option<serde_json::Value>,
    pub(crate) new: Option<serde_json::Value>,
    /// The batch that undid this entry's batch, if one did (ADR-0003 decision 5).
    pub(crate) undone_by: Option<BatchId>,
}

impl Entry {
    /// The row a page starts at when it starts at this one.
    pub(crate) fn place(&self) -> Place {
        self.id.map_or(Place::Batch(self.batch), Place::Entry)
    }
}

/// Which entries History lists: those of batches made by the key named `agent`, at or after `from`, and before `to`, each when given. The times are whole milliseconds, as batch times are stored.
#[derive(Debug, Default)]
pub(crate) struct HistoryFilter {
    pub(crate) agent: Option<String>,
    pub(crate) from: Option<jiff::Timestamp>,
    pub(crate) to: Option<jiff::Timestamp>,
}

impl HistoryFilter {
    /// `from` and `to` as stored batch times, milliseconds since the Unix epoch.
    fn milliseconds(&self) -> (Option<i64>, Option<i64>) {
        (
            self.from.map(|from| from.as_millisecond()),
            self.to.map(|to| to.as_millisecond()),
        )
    }
}

impl Reader<'_> {
    /// At most `limit` rows that `filter` keeps, newest first, starting at the row `from` when given: each entry, and each batch that wrote no entry as one row. Rows are ordered by batch, then by entry, which is the order of the entries' identifiers.
    pub(crate) fn history(
        &self,
        filter: &HistoryFilter,
        from: Option<Place>,
        limit: usize,
    ) -> Result<Vec<Entry>, StorageError> {
        // Rows compare by batch and then by entry. A batch with no entry compares with the entry part of `from`, so it is kept when it is the batch of `from` or older.
        let (batch, entry) = match from {
            None => (i64::MAX, i64::MAX),
            Some(Place::Batch(batch)) => (batch.0, i64::MAX),
            Some(Place::Entry(entry)) => (self.batch_of(entry)?, entry.0),
        };
        let mut statement = self.conn.prepare(
            "SELECT journal_entries.id, batches.id, batches.created_at, batches.actor, keys.name, batches.operation,
                    journal_entries.key_id, category_request_id, journal_entries.account_id,
                    journal_entries.provider_connection_id, journal_entries.transaction_id, transaction_link_id,
                    journal_entries.file_import_id, journal_entries.rule_id, journal_entries.category_id,
                    journal_entries.refused_transaction_id, field, old_value, new_value, batches.undone_by_batch_id
             FROM batches
             LEFT JOIN journal_entries ON journal_entries.batch_id = batches.id
             LEFT JOIN keys ON keys.id = batches.agent_key_id
             WHERE (?1 IS NULL OR keys.name = ?1)
                AND (?2 IS NULL OR batches.created_at >= ?2)
                AND (?3 IS NULL OR batches.created_at < ?3)
                AND (batches.id, coalesce(journal_entries.id, ?5)) <= (?4, ?5)
             ORDER BY batches.id DESC, journal_entries.id DESC LIMIT ?6",
        )?;
        let (start, end) = filter.milliseconds();
        let limit =
            i64::try_from(limit).map_err(|error| StorageError::Internal(Box::new(error)))?;
        let rows = statement.query_map(
            params![filter.agent, start, end, batch, entry, limit],
            |row| {
                Ok(RawEntry {
                    id: row.get(0)?,
                    batch: row.get(1)?,
                    at: row.get(2)?,
                    actor: row.get(3)?,
                    agent: row.get(4)?,
                    operation: row.get(5)?,
                    records: [
                        row.get(6)?,
                        row.get(7)?,
                        row.get(8)?,
                        row.get(9)?,
                        row.get(10)?,
                        row.get(11)?,
                        row.get(12)?,
                        row.get(13)?,
                        row.get(14)?,
                        row.get(15)?,
                    ],
                    field: row.get(16)?,
                    old: row.get(17)?,
                    new: row.get(18)?,
                    undone_by: row.get(19)?,
                })
            },
        )?;
        rows.map(|row| row?.into_entry()).collect()
    }

    /// The batch of the newest entry at or before `entry`, or 0 when there is none, so a page that starts at an entry lists the batches with no entry older than it.
    fn batch_of(&self, entry: EntryId) -> Result<i64, StorageError> {
        let batch: Option<i64> = self
            .conn
            .query_row(
                "SELECT batch_id FROM journal_entries WHERE id <= ?1 ORDER BY id DESC LIMIT 1",
                params![entry.0],
                |row| row.get(0),
            )
            .optional()?;
        Ok(batch.unwrap_or(0))
    }

    /// How many rows [`Reader::history`] lists for `filter` in all.
    pub(crate) fn history_total(&self, filter: &HistoryFilter) -> Result<u64, StorageError> {
        let (start, end) = filter.milliseconds();
        let count: i64 = self.conn.query_row(
            "SELECT count(*)
             FROM batches
             LEFT JOIN journal_entries ON journal_entries.batch_id = batches.id
             LEFT JOIN keys ON keys.id = batches.agent_key_id
             WHERE (?1 IS NULL OR keys.name = ?1)
                AND (?2 IS NULL OR batches.created_at >= ?2)
                AND (?3 IS NULL OR batches.created_at < ?3)",
            params![filter.agent, start, end],
            |row| row.get(0),
        )?;
        u64::try_from(count).map_err(|error| StorageError::Internal(Box::new(error)))
    }
}

/// An entry's row before its actor, record, time, and values are checked. A batch that wrote no entry has no `id` and no record.
struct RawEntry {
    id: Option<i64>,
    batch: i64,
    at: i64,
    actor: String,
    agent: Option<String>,
    operation: String,
    /// The record columns, in the order of [`Record`]'s variants; exactly one is set.
    records: [Option<i64>; 10],
    field: Option<String>,
    old: Option<String>,
    new: Option<String>,
    undone_by: Option<i64>,
}

impl RawEntry {
    fn into_entry(self) -> Result<Entry, StorageError> {
        let internal = |error: &'static str| StorageError::Internal(error.into());
        let actor = ActorKind::stored(&self.actor)?;
        let record = match self.records {
            // A batch that wrote no entry names no record.
            [None, None, None, None, None, None, None, None, None, None] if self.id.is_none() => {
                None
            }
            [
                Some(id),
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                None,
            ] => Some(Record::Key(KeyId(id))),
            [
                None,
                Some(id),
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                None,
            ] => Some(Record::CategoryRequest(CategoryRequestId(id))),
            [
                None,
                None,
                Some(id),
                None,
                None,
                None,
                None,
                None,
                None,
                None,
            ] => Some(Record::Account(AccountId(id))),
            [
                None,
                None,
                None,
                Some(id),
                None,
                None,
                None,
                None,
                None,
                None,
            ] => Some(Record::ProviderConnection(ConnectionId(id))),
            [
                None,
                None,
                None,
                None,
                Some(id),
                None,
                None,
                None,
                None,
                None,
            ] => Some(Record::Transaction(TransactionId(id))),
            [
                None,
                None,
                None,
                None,
                None,
                Some(id),
                None,
                None,
                None,
                None,
            ] => Some(Record::TransactionLink(LinkId(id))),
            [
                None,
                None,
                None,
                None,
                None,
                None,
                Some(id),
                None,
                None,
                None,
            ] => Some(Record::FileImport(ImportId(id))),
            [
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                Some(id),
                None,
                None,
            ] => Some(Record::Rule(RuleId(id))),
            [
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                Some(id),
                None,
            ] => Some(Record::Category(CategoryId(id))),
            [
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                Some(id),
            ] => Some(Record::RefusedTransaction(RefusalId(id))),
            _ => return Err(internal("a journal entry names no single record")),
        };
        let value = |text: Option<String>| {
            text.map(|text| serde_json::from_str(&text))
                .transpose()
                .map_err(|error| StorageError::Internal(Box::new(error)))
        };
        let mut old = value(self.old)?;
        let mut new = value(self.new)?;
        match record {
            Some(Record::Transaction(_)) => {
                hide_bank_text(self.field.as_deref(), "description", &mut old);
                hide_bank_text(self.field.as_deref(), "description", &mut new);
            }
            Some(Record::Rule(_)) => {
                hide_bank_text(self.field.as_deref(), "text", &mut old);
                hide_bank_text(self.field.as_deref(), "text", &mut new);
            }
            _ => {}
        }
        Ok(Entry {
            id: self.id.map(EntryId),
            batch: BatchId(self.batch),
            at: jiff::Timestamp::from_millisecond(self.at)
                .map_err(|error| StorageError::Internal(Box::new(error)))?,
            actor,
            agent: self.agent,
            operation: self.operation,
            record,
            field: self.field,
            old,
            new,
            undone_by: self.undone_by.map(BatchId),
        })
    }
}

/// What History shows in place of bank text, a transaction's description or a rule's merchant text, until History returns the cleaned copy in a `bank_text` field (ADR-0008 decisions 3, 4 and 6). The journal keeps the text as received.
const HIDDEN_BANK_TEXT: &str = "[bank text]";

/// Hides the bank text `name` in the value of an entry: the value of its `name` field, or the `name` of the whole row.
fn hide_bank_text(field: Option<&str>, name: &str, value: &mut Option<serde_json::Value>) {
    let Some(value) = value else {
        return;
    };
    match field {
        Some(field) if field == name => *value = serde_json::Value::from(HIDDEN_BANK_TEXT),
        None => {
            if let Some(text) = value.get_mut(name) {
                *text = serde_json::Value::from(HIDDEN_BANK_TEXT);
            }
        }
        Some(_) => {}
    }
}

#[cfg(test)]
mod tests;
