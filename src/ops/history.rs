//! History (ADR-0025 decision 1): the change journal, newest first, filtered by agent and by time. Each read is a line in the log (ADR-0003 decision 7).

use super::{Caller, OpError, PAGE, gone};
use crate::storage::{Database, Entry, HistoryFilter, KeyKind, Place, StorageError};
use jiff::Timestamp;

/// The request of `history`. `agent` names a key; without it every entry is listed. `from` and `to` bound the time of an entry's batch, `from` included and `to` excluded. Without a cursor the list starts at the newest row.
#[derive(Debug, Default, serde::Serialize, serde::Deserialize, rmcp::schemars::JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
#[serde(deny_unknown_fields)]
pub(crate) struct HistoryRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) agent: Option<String>,
    /// Only entries made at or after this time, in UTC as YYYY-MM-DDTHH:MM:SSZ with at most 3 decimal places of a second, such as 2026-03-01T00:00:00Z.
    #[serde(
        default,
        deserialize_with = "time",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "Option<String>")]
    pub(crate) from: Option<Timestamp>,
    /// Only entries made before this time, in UTC as YYYY-MM-DDTHH:MM:SSZ with at most 3 decimal places of a second, such as 2026-04-01T00:00:00Z.
    #[serde(
        default,
        deserialize_with = "time",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "Option<String>")]
    pub(crate) to: Option<Timestamp>,
    /// The row where the page starts, as the previous page gave it: `{"entry": 12}` or `{"batch": 7}`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) cursor: Option<Place>,
}

/// Why a filter's time was refused. It never repeats the text.
const NOT_A_TIME: &str =
    "a time is written in UTC as YYYY-MM-DDTHH:MM:SSZ, with at most 3 decimal places of a second";

/// A time written as History writes an entry's `at`: RFC 3339 in UTC, YYYY-MM-DDTHH:MM:SS, then a dot and 1 to 3 digits of a second when it has a fraction, then Z, such as 2026-03-01T00:00:00Z or 2026-03-01T00:00:00.5Z. Any other form, such as another offset, a leap second, or a fraction finer than the journal's milliseconds, is refused.
pub(crate) fn parse_time(text: &str) -> Result<Timestamp, &'static str> {
    let (seconds, rest) = text.as_bytes().split_at_checked(19).ok_or(NOT_A_TIME)?;
    let seconds_shaped = seconds.iter().enumerate().all(|(at, byte)| match at {
        4 | 7 => *byte == b'-',
        10 => *byte == b'T',
        13 | 16 => *byte == b':',
        17 => (b'0'..=b'5').contains(byte),
        _ => byte.is_ascii_digit(),
    });
    let rest_shaped = match rest {
        [b'Z'] => true,
        [b'.', digits @ .., b'Z'] => {
            (1..=3).contains(&digits.len()) && digits.iter().all(u8::is_ascii_digit)
        }
        _ => false,
    };
    if !(seconds_shaped && rest_shaped) {
        return Err(NOT_A_TIME);
    }
    text.parse().map_err(|_| NOT_A_TIME)
}

/// Why a cursor was refused. It never repeats the text.
const NOT_A_CURSOR: &str = "a history cursor is written as the previous page gave it, such as {\"entry\":12} or {\"batch\":7}";

/// A cursor written as History gives it: `{"entry": 12}` or `{"batch": 7}`.
pub(crate) fn parse_cursor(text: &str) -> Result<Place, &'static str> {
    serde_json::from_str(text).map_err(|_| NOT_A_CURSOR)
}

/// Checks a cursor on the command line with [`parse_cursor`] and keeps its text, since the command line's arguments hold no engine type.
pub(crate) fn cursor_text(text: &str) -> Result<String, &'static str> {
    parse_cursor(text).map(|_| text.to_owned())
}

/// Reads an optional filter time with [`parse_time`].
fn time<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Option<Timestamp>, D::Error> {
    let text: Option<String> = serde::Deserialize::deserialize(deserializer)?;
    text.map(|text| parse_time(&text).map_err(serde::de::Error::custom))
        .transpose()
}

/// The answer of `history`: one page, the cursor of the next page if there is one, and how many rows the filtered list holds (ADR-0025 decisions 10 and 30).
#[derive(Debug, PartialEq, serde::Serialize)]
pub(crate) struct History {
    pub(crate) entries: Vec<Entry>,
    pub(crate) cursor: Option<Place>,
    pub(crate) total: u64,
}

/// Lists the change journal, 50 rows at a time: each entry, and each batch that wrote no entry as one row (ADR-0025 decision 30). A read-only or full key may read it (ADR-0025 decision 1).
pub(crate) async fn history(
    database: &Database,
    caller: Caller,
    request: HistoryRequest,
) -> Result<History, OpError> {
    let agent = match caller {
        Caller::Agent(agent) if matches!(agent.kind, KeyKind::ReadOnly | KeyKind::Full) => agent,
        Caller::Agent(_) | Caller::Owner => return Err(OpError::NotAllowed),
    };
    let HistoryRequest {
        agent: key,
        from,
        to,
        cursor,
    } = request;
    let filter = HistoryFilter {
        agent: key,
        from,
        to,
    };
    let (mut entries, total) = database
        .read(move |reader| {
            // One more than a page tells whether a next page exists.
            let entries = reader.history(&filter, cursor, PAGE + 1)?;
            Ok::<_, StorageError>((entries, reader.history_total(&filter)?))
        })
        .await
        .map_err(gone)??;
    let cursor = if entries.len() > PAGE {
        entries.pop().map(|next| next.place())
    } else {
        None
    };
    tracing::info!(agent = %agent.name, op = "history", count = entries.len(), "read");
    Ok(History {
        entries,
        cursor,
        total,
    })
}

#[cfg(test)]
mod tests;
