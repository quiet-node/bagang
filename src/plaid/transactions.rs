//! Fetching transaction changes: every page of one update, held together (ADR-0013 decisions 3, 9, and 10).
//!
//! Plaid's sign rule is the engine's, positive means money left the account, so an amount is stored as received (ADR-0023 decision 23). Each amount is read from its JSON text, never through a floating-point number. A transaction that is not in US dollars is refused and counted as skipped, and its refusal keeps its identifier and date only (ADR-0023 decision 25). An amount that is not exact cents, and a transaction missing a field the engine uses, are refused, never rounded or guessed, and each refusal keeps what could be read of it so the sync can store it (ADR-0023 decisions 24 and 36).

use super::{PlaidClient, PlaidError};
use crate::bank_text::BankText;
use crate::money::{Cents, ParseAmountError};
use crate::secret::Secret;
use jiff::civil::Date;
use serde::Serialize;
use serde_json::value::RawValue;
use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};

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

/// The transactions an update skipped, by kind (ADR-0013 decision 10). Each one is also a [`Refusal`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Skipped {
    /// Not in US dollars.
    pub(crate) not_usd: usize,
    /// Missing a field the engine uses, or holding an amount that is not exact cents.
    pub(crate) unreadable: usize,
}

/// Why the engine refused a transaction it read (ADR-0023 decision 36).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Refused {
    /// The amount has more than two decimal places (ADR-0023 decision 24).
    MoreThanTwoDecimals,
    /// A field the engine uses is missing or cannot be read.
    Unreadable,
    /// The currency is not US dollars, or the bank sent no currency code (ADR-0023 decision 25).
    NotUsd,
}

/// A transaction the engine refused, with what could be read of it and no description (ADR-0023 decision 36). One that is not in US dollars holds no account and no amount.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Refusal {
    pub(crate) transaction_id: Option<String>,
    pub(crate) account_id: Option<String>,
    /// The amount exactly as the bank wrote it, kept only when it is shaped as a number.
    pub(crate) amount_text: Option<String>,
    pub(crate) date: Option<Date>,
    pub(crate) reason: Refused,
}

/// Whether Plaid has loaded the connection's whole history (ADR-0013 decision 9).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum History {
    Complete,
    /// Not complete, or a status the engine does not know.
    Loading,
}

/// One update as the bank sent it.
#[derive(Debug)]
pub(crate) struct Update {
    /// Every page, in order.
    pages: Vec<Page>,
    /// What the pages change together. Its transactions, removals, and refusals stay in the pages until [`Self::join`] settles them.
    pub(crate) changes: Changes,
}

/// Every change of one update, its pages joined by [`Update::join`], and the bookmark to store with them.
#[derive(Debug)]
pub(crate) struct Changes {
    pub(crate) added: Vec<Transaction>,
    pub(crate) modified: Vec<Transaction>,
    pub(crate) removed: Vec<Removed>,
    pub(crate) skipped: Skipped,
    /// The refusals the update leaves, each later than every readable copy and every removal of its identifier in the update (ADR-0023 decision 36).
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
            Read::Refused(Refused::NotUsd)
        } else {
            Read::Refused(Refused::Unreadable)
        };
    };
    if wire.iso_currency_code.as_deref() != Some("USD") {
        return Read::Refused(Refused::NotUsd);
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

/// Whether a transaction that could not be read whole is plainly in another currency: its currency is missing, null, or text other than US dollars. Such a transaction is refused as not in US dollars (ADR-0023 decision 25).
fn plainly_not_usd(fields: &WireFields<'_>) -> bool {
    match fields.iso_currency_code {
        None => true,
        Some(raw) => serde_json::from_str::<String>(raw.get()).is_ok_and(|code| code != "USD"),
    }
}

/// Keeps what can be read of a refused transaction: never its description, and only the identifier and the date of one that is not in US dollars.
fn refusal(raw: &RawValue, reason: Refused) -> Refusal {
    let mut fields = read_fields(raw).unwrap_or_default();
    if reason == Refused::NotUsd {
        fields.account_id = None;
        fields.amount = None;
    }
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
    }
}

/// Drops each refusal of an identifier for which `decided` is true. One whose identifier could not be read stays.
fn drop_refusals(refused: &mut Vec<Refusal>, decided: impl Fn(&str) -> bool) {
    refused.retain(|refusal| !refusal.transaction_id.as_deref().is_some_and(&decided));
}

/// Reads the transactions of one list of a page, counting and keeping those it refuses. A readable copy drops the refusals of its identifier before it.
fn read_list(
    raws: &[&RawValue],
    skipped: &mut Skipped,
    refused: &mut Vec<Refusal>,
) -> Vec<Transaction> {
    let mut kept = Vec::with_capacity(raws.len());
    for raw in raws {
        match read_transaction(raw) {
            Read::Kept(transaction) => {
                drop_refusals(refused, |id| id == transaction.transaction_id);
                kept.push(transaction);
            }
            Read::Refused(reason) => {
                match reason {
                    Refused::NotUsd => skipped.not_usd += 1,
                    Refused::MoreThanTwoDecimals | Refused::Unreadable => skipped.unreadable += 1,
                }
                refused.push(refusal(raw, reason));
            }
        }
    }
    kept
}

/// Reads one page, its added transactions before its modified ones. A removal drops every refusal of its identifier in the page. A page missing its bookmark, its paging flag, or a readable list of changes cannot be read at all.
fn read_page(body: &[u8]) -> Result<Page, PlaidError> {
    let wire: WirePage<'_> = serde_json::from_slice(body).map_err(|_| PlaidError::Unreadable)?;
    let mut skipped = Skipped::default();
    let mut refused = Vec::new();
    let added = read_list(&wire.added, &mut skipped, &mut refused);
    let modified = read_list(&wire.modified, &mut skipped, &mut refused);
    drop_refusals(&mut refused, |id| {
        wire.removed
            .iter()
            .any(|removed| removed.transaction_id == id)
    });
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

impl Update {
    /// Joins the pages into the changes to apply. `known` tells whether the connection holds an account.
    ///
    /// A page says one thing about an identifier: its removal, or else its last copy, a modified copy being later than an added one (ADR-0006 decision 14). The last page that removes the identifier or sends it for a known account decides, and what other pages remove or send for a known account is dropped (ADR-0006 decision 6). A copy the engine refuses, for its amount, for a field it cannot read, for its currency, or for its unknown account, changes nothing that is stored, so between pages, not inside one page, it decides nothing: it is kept beside the decision when it is later, and dropped when it is earlier (ADR-0023 decision 36).
    ///
    /// Beside the changes, returns the last copy for a known account of each identifier that the update sends and leaves removed, in the order in which these copies were overruled.
    pub(crate) fn join(self, known: impl Fn(&str) -> bool) -> (Changes, Vec<Transaction>) {
        let mut joined = self.changes;
        // Each copy that something else the update says of its identifier overrules, the earliest first.
        let mut overruled = Vec::new();
        for mut page in self.pages {
            // Each identifier the page removes or sends in a readable copy, and whether that decides it.
            let mut named: HashMap<String, bool> = page
                .removed
                .iter()
                .map(|removed| (removed.transaction_id.clone(), true))
                .collect();
            let mut within = Vec::new();
            for list in [&mut page.modified, &mut page.added] {
                list.reverse();
                within.extend(list.extract_if(.., |copy| {
                    match named.entry(copy.transaction_id.clone()) {
                        Entry::Occupied(_) => true,
                        Entry::Vacant(last) => {
                            last.insert(known(&copy.account_id));
                            false
                        }
                    }
                }));
                list.reverse();
            }
            for list in [&mut joined.added, &mut joined.modified] {
                overruled.extend(list.extract_if(.., |earlier| {
                    named
                        .get(&earlier.transaction_id)
                        .is_some_and(|decided| *decided || !known(&earlier.account_id))
                }));
            }
            overruled.extend(within.into_iter().rev());
            joined
                .removed
                .retain(|earlier| named.get(&earlier.transaction_id) != Some(&true));
            drop_refusals(&mut joined.refused, |id| named.contains_key(id));
            joined.added.extend(page.added);
            joined.modified.extend(page.modified);
            joined.removed.extend(page.removed);
            joined.refused.extend(page.refused);
        }
        let mut removed: HashSet<&str> = joined
            .removed
            .iter()
            .map(|removed| removed.transaction_id.as_str())
            .collect();
        let mut withdrawn: Vec<Transaction> = overruled
            .into_iter()
            .rev()
            .filter(|copy| known(&copy.account_id) && removed.remove(copy.transaction_id.as_str()))
            .collect();
        withdrawn.reverse();
        (joined, withdrawn)
    }
}

/// An update of one page.
#[cfg(test)]
impl From<Changes> for Update {
    fn from(mut changes: Changes) -> Self {
        let page = Page {
            added: std::mem::take(&mut changes.added),
            modified: std::mem::take(&mut changes.modified),
            removed: std::mem::take(&mut changes.removed),
            skipped: changes.skipped,
            refused: std::mem::take(&mut changes.refused),
            next_cursor: changes.cursor.clone(),
            has_more: false,
            history: changes.history,
        };
        Self {
            pages: vec![page],
            changes,
        }
    }
}

#[cfg(test)]
impl Update {
    /// This update with `next` as one more page at its end.
    pub(crate) fn then(mut self, next: Changes) -> Self {
        let next = Self::from(next);
        self.pages.extend(next.pages);
        self.changes = next.changes;
        self
    }
}

impl PlaidClient {
    /// Fetches every page of the update after `cursor`, the stored bookmark, which is empty for a connection never fetched. The pages are held in memory and returned together with the new bookmark. On any failure the pages fetched so far are dropped, and the caller starts again from the bookmark it holds (ADR-0013 decision 3).
    pub(crate) async fn fetch_update(
        &self,
        access_token: &Secret,
        cursor: &str,
    ) -> Result<Update, PlaidError> {
        let mut pages = Vec::new();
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
            let has_more = page.has_more;
            changes.skipped.not_usd += page.skipped.not_usd;
            changes.skipped.unreadable += page.skipped.unreadable;
            changes.cursor.clone_from(&page.next_cursor);
            changes.history = page.history;
            pages.push(page);
            if !has_more {
                return Ok(Update { pages, changes });
            }
        }
    }

    /// The changes of [`Self::fetch_update`] for a connection that holds every account they name.
    #[cfg(test)]
    pub(crate) async fn fetch_changes(
        &self,
        access_token: &Secret,
        cursor: &str,
    ) -> Result<Changes, PlaidError> {
        let update = self.fetch_update(access_token, cursor).await?;
        Ok(update.join(|_| true).0)
    }
}

#[cfg(test)]
mod tests;
