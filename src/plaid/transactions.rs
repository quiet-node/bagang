//! Fetching transaction changes: every page of one update, held together (ADR-0013 decisions 3, 9, and 10).
//!
//! Plaid's sign rule is the engine's, positive means money left the account, so an amount is stored as received (ADR-0023 decision 23). Each amount is read from its JSON text, never through a floating-point number. A transaction that is not in US dollars is skipped and counted (ADR-0023 decision 25). An amount that is not exact cents, and a transaction missing a field the engine uses, are refused, never rounded or guessed, and each refusal keeps what could be read of it so the sync can store it (ADR-0023 decisions 24 and 36).

use super::{PlaidClient, PlaidError};
use crate::bank_text::BankText;
use crate::money::{Cents, ParseAmountError};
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
    /// Missing a field the engine uses, or holding an amount that is not exact cents: each one is also a [`Refusal`].
    pub(crate) unreadable: usize,
}

/// Why the engine refused a transaction it read (ADR-0023 decision 36).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Refused {
    /// The amount has more than two decimal places (ADR-0023 decision 24).
    MoreThanTwoDecimals,
    /// A field the engine uses is missing or cannot be read.
    Unreadable,
}

/// The list of an update a transaction came in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum List {
    Added,
    Modified,
}

/// A transaction the engine refused, with what could be read of it and no description (ADR-0023 decision 36).
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Refusal {
    pub(crate) transaction_id: Option<String>,
    pub(crate) account_id: Option<String>,
    /// The amount exactly as the bank wrote it, kept only when it is shaped as a number.
    pub(crate) amount_text: Option<String>,
    pub(crate) date: Option<Date>,
    pub(crate) reason: Refused,
    pub(crate) list: List,
    /// How many readable transactions of its list the whole update holds before it.
    pub(crate) place: usize,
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
    pub(crate) refused: Vec<Refusal>,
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
    refused: Vec<Refusal>,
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

/// The fields a refusal keeps, read one by one so that one bad field loses only itself.
#[derive(Default, serde::Deserialize)]
struct WireFields<'a> {
    #[serde(borrow, default)]
    transaction_id: Option<&'a RawValue>,
    #[serde(borrow, default)]
    account_id: Option<&'a RawValue>,
    #[serde(borrow, default)]
    amount: Option<&'a RawValue>,
    #[serde(borrow, default)]
    iso_currency_code: Option<&'a RawValue>,
    #[serde(borrow, default)]
    date: Option<&'a RawValue>,
}

/// The fields of a transaction that is a JSON object, or nothing for any other value.
fn read_fields(raw: &RawValue) -> Option<WireFields<'_>> {
    if !raw.get().starts_with('{') {
        return None;
    }
    serde_json::from_str(raw.get()).ok()
}

/// The longest amount text a refusal keeps.
const AMOUNT_TEXT_MAX: usize = 40;

/// What became of one transaction of a page.
enum Read {
    Kept(Transaction),
    NotUsd,
    Refused(Refused),
}

/// Reads one transaction. The currency is checked before the amount, so an amount in another currency is counted as not in US dollars.
fn read_transaction(raw: &RawValue) -> Read {
    let Ok(wire) = serde_json::from_str::<WireTransaction<'_>>(raw.get()) else {
        // Only an object holds fields: serde would also read an array as a list of fields.
        let Some(fields) = read_fields(raw) else {
            return Read::Refused(Refused::Unreadable);
        };
        return if plainly_not_usd(&fields) {
            Read::NotUsd
        } else {
            Read::Refused(Refused::Unreadable)
        };
    };
    if wire.iso_currency_code.as_deref() != Some("USD") {
        return Read::NotUsd;
    }
    let amount = match wire.amount.get().parse::<Cents>() {
        Ok(amount) => amount,
        Err(ParseAmountError::TooManyDecimals) => {
            return Read::Refused(Refused::MoreThanTwoDecimals);
        }
        Err(_) => return Read::Refused(Refused::Unreadable),
    };
    let Ok(date) = wire.date.parse::<Date>() else {
        return Read::Refused(Refused::Unreadable);
    };
    let authorized_date = match wire.authorized_date.map(|text| text.parse::<Date>()) {
        None => None,
        Some(Ok(date)) => Some(date),
        Some(Err(_)) => return Read::Refused(Refused::Unreadable),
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

/// A field read as a non-empty string, or `None`.
fn text_field(raw: Option<&RawValue>) -> Option<String> {
    raw.and_then(|raw| serde_json::from_str::<String>(raw.get()).ok())
        .filter(|text| !text.is_empty())
}

/// Whether a transaction that could not be read whole is plainly in another currency: its currency is missing, null, or text other than US dollars. Such a transaction is not stored (ADR-0023 decision 25).
fn plainly_not_usd(fields: &WireFields<'_>) -> bool {
    match fields.iso_currency_code {
        None => true,
        Some(raw) => serde_json::from_str::<String>(raw.get()).is_ok_and(|code| code != "USD"),
    }
}

/// Keeps what can be read of a refused transaction: never its description.
fn refusal(raw: &RawValue, reason: Refused, list: List, place: usize) -> Refusal {
    let fields = read_fields(raw).unwrap_or_default();
    let amount_text = fields.amount.map(RawValue::get).filter(|text| {
        (1..=AMOUNT_TEXT_MAX).contains(&text.len())
            && text
                .bytes()
                .all(|byte| byte.is_ascii_digit() || b".eE+-".contains(&byte))
    });
    Refusal {
        transaction_id: text_field(fields.transaction_id),
        account_id: text_field(fields.account_id),
        amount_text: amount_text.map(str::to_owned),
        date: text_field(fields.date).and_then(|text| text.parse::<Date>().ok()),
        reason,
        list,
        place,
    }
}

/// Reads the transactions of one list of a page, counting those it skips and keeping those it refuses.
fn read_list(
    raws: &[&RawValue],
    list: List,
    skipped: &mut Skipped,
    refused: &mut Vec<Refusal>,
) -> Vec<Transaction> {
    let mut kept = Vec::with_capacity(raws.len());
    for raw in raws {
        match read_transaction(raw) {
            Read::Kept(transaction) => kept.push(transaction),
            Read::NotUsd => skipped.not_usd += 1,
            Read::Refused(reason) => {
                skipped.unreadable += 1;
                refused.push(refusal(raw, reason, list, kept.len()));
            }
        }
    }
    kept
}

/// Reads one page. A page missing its bookmark, its paging flag, or a readable list of changes cannot be read at all.
fn read_page(body: &[u8]) -> Result<Page, PlaidError> {
    let wire: WirePage<'_> = serde_json::from_slice(body).map_err(|_| PlaidError::Unreadable)?;
    let mut skipped = Skipped::default();
    let mut refused = Vec::new();
    let added = read_list(&wire.added, List::Added, &mut skipped, &mut refused);
    let modified = read_list(&wire.modified, List::Modified, &mut skipped, &mut refused);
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
        refused,
        next_cursor: wire.next_cursor,
        has_more: wire.has_more,
        history,
    })
}

impl PlaidClient {
    /// Fetches every page of the update after `cursor`, the stored bookmark, which is empty for a connection never fetched. The pages are held in memory and returned together with the new bookmark. On any failure the pages fetched so far are dropped, and the caller starts again from the bookmark it holds (ADR-0013 decision 3).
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
            refused: Vec::new(),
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
            let (added_before, modified_before) = (changes.added.len(), changes.modified.len());
            changes
                .refused
                .extend(page.refused.into_iter().map(|refusal| Refusal {
                    place: refusal.place
                        + match refusal.list {
                            List::Added => added_before,
                            List::Modified => modified_before,
                        },
                    ..refusal
                }));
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
