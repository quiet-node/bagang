//! Overview (ADR-0025 decisions 1 and 4, ADR-0004 decision 8): for a period of posted dates, spending per category, 50 categories a page, beside income, transfers, pending, and uncategorized. It names each bank that is still loading its history, is not read as planned, or was not reached by Plaid itself for more than 48 hours, because the totals can then be too low or, for a bank still loading its history, too high, and counts the refused bank transactions, because each can be missing from the totals or counted with an earlier amount and date. It carries no bank text. Each read is a line in the log (ADR-0003 decision 7).

use super::{Caller, OpError, PAGE, gone};
use crate::money::Cents;
use crate::storage::{
    CategoryId, CategorySpending, Database, KeyKind, Line, LoadingConnection, Notices,
    RefusedCount, StoppedConnection,
};
use jiff::Timestamp;
use jiff::civil::Date;

/// The request of `overview`: the period, by posted date with both days included, and the cursor of the spending list.
#[derive(Debug, serde::Serialize, serde::Deserialize, rmcp::schemars::JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
#[serde(deny_unknown_fields)]
pub(crate) struct OverviewRequest {
    /// The first posted date of the period, YYYY-MM-DD, included.
    #[serde(deserialize_with = "day")]
    #[schemars(with = "String")]
    pub(crate) from: Date,
    /// The last posted date of the period, YYYY-MM-DD, included.
    #[serde(deserialize_with = "day")]
    #[schemars(with = "String")]
    pub(crate) to: Date,
    /// The cursor the previous page gave.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) cursor: Option<CategoryId>,
}

/// Reads a date with [`super::parse_day`].
fn day<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Date, D::Error> {
    let text: String = serde::Deserialize::deserialize(deserializer)?;
    super::parse_day(&text).map_err(serde::de::Error::custom)
}

/// The answer of `overview`: one page of spending per category, the cursor of the next page if there is one, how many categories the whole list holds (ADR-0025 decision 10), the four other lines, the connections still loading their history, those that have it and are not read as planned or not reached by Plaid itself, and the refused bank transactions still open, counted per connection and reason as accounts and sync status counts them, except that one not in US dollars counts only when its posted date, or that of an earlier copy still counted, is in the period, or its own is not known (ADR-0004 decision 8). Everything but the spending and its cursor is the same on every page.
#[derive(Debug, serde::Serialize)]
pub(crate) struct Overview {
    pub(crate) spending: Vec<CategorySpending>,
    pub(crate) cursor: Option<CategoryId>,
    pub(crate) total: u64,
    pub(crate) income: Cents,
    pub(crate) transfers: Line,
    pub(crate) pending: Line,
    pub(crate) uncategorized: Line,
    pub(crate) still_loading: Vec<LoadingConnection>,
    pub(crate) not_updating: Vec<StoppedConnection>,
    pub(crate) refused: Vec<RefusedCount>,
}

/// The overview of the period. A read-only or full key may read it; a sorter key and the owner are refused (ADR-0025 decision 1). The connections are judged at `now` and by whether Plaid keys are stored.
pub(crate) async fn overview(
    database: &Database,
    caller: Caller,
    request: OverviewRequest,
    keys_stored: bool,
    now: Timestamp,
) -> Result<Overview, OpError> {
    let agent = match caller {
        Caller::Agent(agent) if matches!(agent.kind, KeyKind::ReadOnly | KeyKind::Full) => agent,
        Caller::Agent(_) | Caller::Owner => return Err(OpError::NotAllowed),
    };
    let OverviewRequest { from, to, cursor } = request;
    let (totals, notices) = database
        .read(move |reader| reader.overview_and_notices(from, to, keys_stored, now))
        .await
        .map_err(gone)??;
    let total =
        u64::try_from(totals.spending.len()).map_err(|error| OpError::Internal(Box::new(error)))?;
    let mut spending: Vec<CategorySpending> = totals
        .spending
        .into_iter()
        .filter(|line| cursor.is_none_or(|cursor| line.category >= cursor))
        .take(PAGE + 1)
        .collect();
    let cursor = if spending.len() > PAGE {
        spending.pop().map(|next| next.category)
    } else {
        None
    };
    let Notices {
        still_loading,
        not_updating,
        refused,
    } = notices;
    tracing::info!(agent = %agent.name, op = "overview", count = spending.len(), "read");
    Ok(Overview {
        spending,
        cursor,
        total,
        income: totals.income,
        transfers: totals.transfers,
        pending: totals.pending,
        uncategorized: totals.uncategorized,
        still_loading,
        not_updating,
        refused,
    })
}

#[cfg(test)]
mod tests;
