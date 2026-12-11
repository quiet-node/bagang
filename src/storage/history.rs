//! The change journal as read for History (ADR-0025 decision 1): each entry with its batch's time, actor, and operation, newest first.

use super::{
    AccountId, BatchId, CategoryId, CategoryRequestId, ConnectionId, ImportId, KeyId, LinkId,
    Reader, Record, RuleId, StorageError, TransactionId,
};
use rusqlite::params;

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

/// One journal entry with its batch's facts. `agent` is the key's name when an agent made the batch. A value is JSON, and `None` is no value.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub(crate) struct Entry {
    pub(crate) id: EntryId,
    pub(crate) batch: BatchId,
    pub(crate) at: jiff::Timestamp,
    pub(crate) actor: ActorKind,
    pub(crate) agent: Option<String>,
    pub(crate) operation: String,
    pub(crate) record: Record,
    pub(crate) field: Option<String>,
    pub(crate) old: Option<serde_json::Value>,
    pub(crate) new: Option<serde_json::Value>,
    /// The batch that undid this entry's batch, if one did (ADR-0003 decision 5).
    pub(crate) undone_by: Option<BatchId>,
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
    /// At most `limit` entries that `filter` keeps, newest first, starting at the entry `from` when given.
    pub(crate) fn history(
        &self,
        filter: &HistoryFilter,
        from: Option<EntryId>,
        limit: usize,
    ) -> Result<Vec<Entry>, StorageError> {
        let mut statement = self.conn.prepare(
            "SELECT journal_entries.id, batch_id, batches.created_at, batches.actor, keys.name, batches.operation,
                    journal_entries.key_id, category_request_id, journal_entries.account_id,
                    journal_entries.provider_connection_id, journal_entries.transaction_id, transaction_link_id,
                    journal_entries.file_import_id, journal_entries.rule_id, journal_entries.category_id,
                    field, old_value, new_value, batches.undone_by_batch_id
             FROM journal_entries
             JOIN batches ON batches.id = journal_entries.batch_id
             LEFT JOIN keys ON keys.id = batches.agent_key_id
             WHERE (?1 IS NULL OR keys.name = ?1)
                AND (?2 IS NULL OR batches.created_at >= ?2)
                AND (?3 IS NULL OR batches.created_at < ?3)
                AND journal_entries.id <= ?4
             ORDER BY journal_entries.id DESC LIMIT ?5",
        )?;
        let (start, end) = filter.milliseconds();
        let from = from.map_or(i64::MAX, |entry| entry.0);
        let limit =
            i64::try_from(limit).map_err(|error| StorageError::Internal(Box::new(error)))?;
        let rows = statement.query_map(params![filter.agent, start, end, from, limit], |row| {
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
                ],
                field: row.get(15)?,
                old: row.get(16)?,
                new: row.get(17)?,
                undone_by: row.get(18)?,
            })
        })?;
        rows.map(|row| row?.into_entry()).collect()
    }

    /// How many entries [`Reader::history`] lists for `filter` in all.
    pub(crate) fn history_total(&self, filter: &HistoryFilter) -> Result<u64, StorageError> {
        let (start, end) = filter.milliseconds();
        let count: i64 = self.conn.query_row(
            "SELECT count(*)
             FROM journal_entries
             JOIN batches ON batches.id = journal_entries.batch_id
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

/// An entry's row before its actor, record, time, and values are checked.
struct RawEntry {
    id: i64,
    batch: i64,
    at: i64,
    actor: String,
    agent: Option<String>,
    operation: String,
    /// The record columns, in the order of [`Record`]'s variants; exactly one is set.
    records: [Option<i64>; 9],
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
            [Some(id), None, None, None, None, None, None, None, None] => Record::Key(KeyId(id)),
            [None, Some(id), None, None, None, None, None, None, None] => {
                Record::CategoryRequest(CategoryRequestId(id))
            }
            [None, None, Some(id), None, None, None, None, None, None] => {
                Record::Account(AccountId(id))
            }
            [None, None, None, Some(id), None, None, None, None, None] => {
                Record::ProviderConnection(ConnectionId(id))
            }
            [None, None, None, None, Some(id), None, None, None, None] => {
                Record::Transaction(TransactionId(id))
            }
            [None, None, None, None, None, Some(id), None, None, None] => {
                Record::TransactionLink(LinkId(id))
            }
            [None, None, None, None, None, None, Some(id), None, None] => {
                Record::FileImport(ImportId(id))
            }
            [None, None, None, None, None, None, None, Some(id), None] => Record::Rule(RuleId(id)),
            [None, None, None, None, None, None, None, None, Some(id)] => {
                Record::Category(CategoryId(id))
            }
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
            Record::Transaction(_) => {
                hide_bank_text(self.field.as_deref(), "description", &mut old);
                hide_bank_text(self.field.as_deref(), "description", &mut new);
            }
            Record::Rule(_) => {
                hide_bank_text(self.field.as_deref(), "text", &mut old);
                hide_bank_text(self.field.as_deref(), "text", &mut new);
            }
            _ => {}
        }
        Ok(Entry {
            id: EntryId(self.id),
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
