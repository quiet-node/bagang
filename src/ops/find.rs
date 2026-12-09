//! Find transactions (ADR-0025 decision 1 and its find filters): searches and lists transactions, 50 a page. Each read is a line in the log (ADR-0003 decision 7), which holds no search text.

use super::{Caller, OpError, PAGE, gone};
use crate::money::Cents;
use crate::storage::{
    AccountId, CategoryId, Database, Filter, FoundTransaction, KeyKind, StorageError,
    TransactionId, TransactionState,
};
use jiff::civil::Date;

/// The request of `find_transactions`: its filters, every one optional and all of them combined, and the cursor. Without a cursor the list starts at the newest posted date.
#[derive(Debug, Default, serde::Serialize, serde::Deserialize, rmcp::schemars::JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
#[serde(deny_unknown_fields)]
pub(crate) struct FindRequest {
    /// Only this account's transactions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) account: Option<AccountId>,
    /// Only transactions in this category.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) category: Option<CategoryId>,
    /// Only pending, or only posted, transactions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) state: Option<TransactionState>,
    /// Only transactions posted on or after this date, YYYY-MM-DD.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Option<String>")]
    pub(crate) from: Option<Date>,
    /// Only transactions posted on or before this date, YYYY-MM-DD.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Option<String>")]
    pub(crate) to: Option<Date>,
    /// Only amounts of at least this many cents. Positive is money that left the account.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) min_amount: Option<Cents>,
    /// Only amounts of at most this many cents. Negative is money that entered the account.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) max_amount: Option<Cents>,
    /// Only transactions whose bank text holds this text, ignoring the case of ASCII letters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) text: Option<String>,
    /// Only transactions that totals count (true), or only those they do not (false).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) counted: Option<bool>,
    /// The cursor the previous page gave.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) cursor: Option<TransactionId>,
}

/// The answer of `find_transactions`: one page, the cursor of the next page if there is one, and how many transactions the filters match (ADR-0025 decision 10).
#[derive(Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct Found {
    pub(crate) transactions: Vec<FoundTransaction>,
    pub(crate) cursor: Option<TransactionId>,
    pub(crate) total: u64,
}

/// Lists the transactions the filters match, 50 at a time, newest posted date first. A read-only or full key may search (ADR-0025 decision 1).
pub(crate) async fn find_transactions(
    database: &Database,
    caller: Caller,
    request: FindRequest,
) -> Result<Found, OpError> {
    let agent = match caller {
        Caller::Agent(agent) if matches!(agent.kind, KeyKind::ReadOnly | KeyKind::Full) => agent,
        Caller::Agent(_) | Caller::Owner => return Err(OpError::NotAllowed),
    };
    let FindRequest {
        account,
        category,
        state,
        from,
        to,
        min_amount,
        max_amount,
        text,
        counted,
        cursor,
    } = request;
    let filter = Filter {
        account,
        category,
        state,
        from,
        to,
        min_amount,
        max_amount,
        text,
        counted,
    };
    let (mut transactions, total) = database
        .read(move |reader| {
            // One more than a page tells whether a next page exists.
            let transactions = reader.find_transactions(&filter, cursor, PAGE + 1)?;
            Ok::<_, StorageError>((transactions, reader.find_total(&filter)?))
        })
        .await
        .map_err(gone)??;
    let cursor = if transactions.len() > PAGE {
        transactions.pop().map(|next| next.id)
    } else {
        None
    };
    tracing::info!(agent = %agent.name, op = "find_transactions", count = transactions.len(), "read");
    Ok(Found {
        transactions,
        cursor,
        total,
    })
}

#[cfg(test)]
mod tests;
