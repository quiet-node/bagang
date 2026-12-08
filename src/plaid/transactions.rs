//! Fetching transaction changes: every page of one update, held together (ADR-0013 decisions 3, 9, and 10).
//!
//! Plaid's sign rule is the engine's, positive means money left the account, so an amount is stored as received (ADR-0023 decision 23). Each amount is read from its JSON text, never through a floating-point number. An amount that is not exact cents, a transaction that is not in US dollars, and a transaction missing a field the engine uses are skipped and counted, never rounded or guessed (ADR-0023 decisions 24 and 25).

use super::{PlaidClient, PlaidError};
use crate::bank_text::BankText;
use crate::money::Cents;
use crate::secret::Secret;
use jiff::civil::Date;
use serde::Serialize;
use serde_json::value::RawValue;

/// The most changes one page asks for, Plaid's maximum.
const PAGE_SIZE: u32 = 500;

/// The status Plaid gives once a connection's whole history is loaded.
const HISTORY_COMPLETE: &str = "HISTORICAL_UPDATE_COMPLETE";

/// One transaction as Plaid reports it.
#[derive(Debug)]
#[cfg_attr(not(test), expect(dead_code, reason = "called from #32"))]
pub(crate) struct Transaction {
    pub(crate) transaction_id: String,
    pub(crate) account_id: String,
    pub(crate) amount: Cents,
    /// The date the bank posted it: Plaid's `date` (ADR-0023 decision 27).
    pub(crate) date: Date,
    pub(crate) authorized_date: Option<Date>,
    /// Plaid's `name`, the description as received.
    pub(crate) description: BankText,
    pub(crate) pending: bool,
    pub(crate) pending_transaction_id: Option<String>,
}

/// A transaction Plaid removed.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Removed {
    pub(crate) transaction_id: String,
}

/// The transactions an update skipped, by kind (ADR-0013 decision 10).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Skipped {
    /// Not in US dollars.
    pub(crate) not_usd: usize,
    /// Missing a field the engine uses, or holding an amount that is not exact cents.
    pub(crate) unreadable: usize,
}

/// Whether Plaid has loaded the connection's whole history (ADR-0013 decision 9).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum History {
    Complete,
    /// Not complete, or a status the engine does not know.
    Loading,
}

/// Every change of one update, and the bookmark to store with them.
#[derive(Debug)]
pub(crate) struct Changes {
    pub(crate) added: Vec<Transaction>,
    pub(crate) modified: Vec<Transaction>,
    pub(crate) removed: Vec<Removed>,
    pub(crate) skipped: Skipped,
    pub(crate) cursor: String,
    pub(crate) history: History,
}

/// One page of an update.
#[derive(Debug)]
struct Page {
    added: Vec<Transaction>,
    modified: Vec<Transaction>,
    removed: Vec<Removed>,
    skipped: Skipped,
    next_cursor: String,
    has_more: bool,
    history: History,
}

#[derive(Serialize)]
struct SyncRequest<'a> {
    access_token: &'a str,
    #[serde(skip_serializing_if = "str::is_empty")]
    cursor: &'a str,
    count: u32,
}

/// A page with each transaction kept as its JSON text, so one unreadable transaction skips only itself.
#[derive(serde::Deserialize)]
struct WirePage<'a> {
    #[serde(borrow)]
    added: Vec<&'a RawValue>,
    #[serde(borrow)]
    modified: Vec<&'a RawValue>,
    removed: Vec<WireRemoved>,
    next_cursor: String,
    has_more: bool,
    #[serde(default)]
    transactions_update_status: Option<String>,
}

#[derive(serde::Deserialize)]
struct WireRemoved {
    transaction_id: String,
}

#[derive(serde::Deserialize)]
struct WireTransaction<'a> {
    transaction_id: String,
    account_id: String,
    #[serde(borrow)]
    amount: &'a RawValue,
    iso_currency_code: Option<String>,
    date: String,
    authorized_date: Option<String>,
    name: String,
    pending: bool,
    pending_transaction_id: Option<String>,
}

/// What became of one transaction of a page.
enum Read {
    Kept(Transaction),
    NotUsd,
    Unreadable,
}

/// Reads one transaction. The currency is checked before the amount, so an amount in another currency is counted as not in US dollars.
fn read_transaction(raw: &RawValue) -> Read {
    let Ok(wire) = serde_json::from_str::<WireTransaction<'_>>(raw.get()) else {
        return Read::Unreadable;
    };
    if wire.iso_currency_code.as_deref() != Some("USD") {
        return Read::NotUsd;
    }
    let Ok(amount) = wire.amount.get().parse::<Cents>() else {
        return Read::Unreadable;
    };
    let Ok(date) = wire.date.parse::<Date>() else {
        return Read::Unreadable;
    };
    let authorized_date = match wire.authorized_date.map(|text| text.parse::<Date>()) {
        None => None,
        Some(Ok(date)) => Some(date),
        Some(Err(_)) => return Read::Unreadable,
    };
    Read::Kept(Transaction {
        transaction_id: wire.transaction_id,
        account_id: wire.account_id,
        amount,
        date,
        authorized_date,
        description: BankText::new(wire.name),
        pending: wire.pending,
        pending_transaction_id: wire.pending_transaction_id,
    })
}

/// Reads the transactions of one list of a page, counting those it skips.
fn read_list(list: &[&RawValue], skipped: &mut Skipped) -> Vec<Transaction> {
    let mut kept = Vec::with_capacity(list.len());
    for raw in list {
        match read_transaction(raw) {
            Read::Kept(transaction) => kept.push(transaction),
            Read::NotUsd => skipped.not_usd += 1,
            Read::Unreadable => skipped.unreadable += 1,
        }
    }
    kept
}

/// Reads one page. A page missing its bookmark, its paging flag, or a readable list of changes cannot be read at all.
fn read_page(body: &[u8]) -> Result<Page, PlaidError> {
    let wire: WirePage<'_> = serde_json::from_slice(body).map_err(|_| PlaidError::Unreadable)?;
    let mut skipped = Skipped::default();
    let added = read_list(&wire.added, &mut skipped);
    let modified = read_list(&wire.modified, &mut skipped);
    let history = if wire.transactions_update_status.as_deref() == Some(HISTORY_COMPLETE) {
        History::Complete
    } else {
        History::Loading
    };
    Ok(Page {
        added,
        modified,
        removed: wire
            .removed
            .into_iter()
            .map(|removed| Removed {
                transaction_id: removed.transaction_id,
            })
            .collect(),
        skipped,
        next_cursor: wire.next_cursor,
        has_more: wire.has_more,
        history,
    })
}

impl PlaidClient {
    /// Fetches every page of the update after `cursor`, the stored bookmark, which is empty for a connection never fetched. The pages are held in memory and returned together with the new bookmark. On any failure the pages fetched so far are dropped, and the caller starts again from the bookmark it holds (ADR-0013 decision 3).
    #[cfg_attr(not(test), expect(dead_code, reason = "called from #32"))]
    pub(crate) async fn fetch_changes(
        &self,
        access_token: &Secret,
        cursor: &str,
    ) -> Result<Changes, PlaidError> {
        let mut changes = Changes {
            added: Vec::new(),
            modified: Vec::new(),
            removed: Vec::new(),
            skipped: Skipped::default(),
            cursor: cursor.to_owned(),
            history: History::Loading,
        };
        loop {
            let request = SyncRequest {
                access_token: access_token.expose(),
                cursor: &changes.cursor,
                count: PAGE_SIZE,
            };
            let page = read_page(&self.post("/transactions/sync", &request).await?)?;
            // A page that asks for more but gives back the bookmark it was sent would repeat forever.
            if page.has_more && page.next_cursor == changes.cursor {
                return Err(PlaidError::Unreadable);
            }
            changes.added.extend(page.added);
            changes.modified.extend(page.modified);
            changes.removed.extend(page.removed);
            changes.skipped.not_usd += page.skipped.not_usd;
            changes.skipped.unreadable += page.skipped.unreadable;
            changes.cursor = page.next_cursor;
            changes.history = page.history;
            if !page.has_more {
                return Ok(changes);
            }
        }
    }
}

#[cfg(test)]
mod tests;
