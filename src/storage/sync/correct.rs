//! The owner's correction of which stored account a bank's account belongs to (issue #329). A feed moves to another account, and what the feeds said of each purchase that this concerns is said again, in the order the journal holds it, so the purchases are the ones the right answer would have given from the start (ADR-0013 decision 5). Nothing is asked from the bank.

mod replaced_by;
mod reports;

use super::{
    Applied, ConnectionId, Facts, Feed, Held, LinkId, Purchase, Sent, TransactionId, state,
};
use crate::storage::accounts::{BANK_ACCOUNT, Bank, accounts_of_bank};
use crate::storage::journal::{Journal, Operation};
use crate::storage::rules::Setter;
use crate::storage::sign_in::NewAccount;
use crate::storage::undo::{Category, parse_category};
use crate::storage::{Account, AccountId, CategoryId, Reader, StorageError};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

#[cfg(test)]
pub(super) use replaced_by::REPLACED_COMPARED;
use replaced_by::ReplacedBy;
#[cfg(test)]
pub(super) use reports::REPORTS_READ;
use reports::Reports;

/// One account a bank reports, the stored account it belongs to, and the stored accounts it may belong to instead.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct BankAccount {
    pub(crate) connection: ConnectionId,
    /// The provider's identifier for the account.
    pub(crate) provider_account: String,
    /// Whether the bank reports nothing more for this account, because its connection was removed.
    pub(crate) ended: bool,
    /// The name and last digits the bank reports, also when the account it belongs to has others. For an account continued before the journal kept them, those of the first stored account it belonged to.
    pub(crate) name: String,
    pub(crate) last_four: Option<String>,
    pub(crate) account: Account,
    pub(crate) choices: Vec<Account>,
}

/// What a correction did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Corrected {
    /// The account the bank's account belongs to now.
    pub(crate) account: AccountId,
    /// Other accounts that may have reported a purchase of the earlier account or of the one it belongs to now: while the bank's account of one of them belongs to the wrong account, a total can be too high.
    pub(crate) unsure: Vec<Account>,
}

impl Corrected {
    /// The answer when the bank's account belongs to `account` already.
    fn unchanged(account: AccountId) -> Self {
        Self {
            account,
            unsure: Vec::new(),
        }
    }
}

/// One purchase of one feed: the place of the feed in [`History::feeds`], and the provider's identifier for the purchase.
type Reported = (usize, String);

/// One purchase of a connection, whichever of its feeds reported it, by the provider's identifier.
type Purchased = (ConnectionId, String);

/// Whose purchase a category was set on: one that a feed reports, or the one that a file reports on a transaction.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Reporter {
    Feed(Reported),
    File(i64),
}

/// One choice of a category: the transaction it was first set on, what set it there, and the batch that did. One batch or one rule makes a choice for each transaction it sets, and a rule makes another one when it sets the transaction again. It stays the same choice wherever it is carried, and when a merge or its rule gives it another category.
type Choice = (i64, Setter, i64);

/// What a correction gives a transaction: the transaction the category was set on, the category, and the choice behind it.
type Given = (i64, Category, Option<Choice>);

/// A category that was set on a purchase, by a batch or a rule.
#[derive(Clone, Copy)]
struct SetCategory {
    /// The transaction it was set on.
    transaction: i64,
    category: CategoryId,
    setter: Setter,
    choice: Choice,
    /// Whether it was carried to the purchase from another transaction.
    carried: bool,
}

impl SetCategory {
    /// This category as a correction gives it to a transaction.
    fn given(&self) -> Given {
        let category = Some((self.category, self.setter));
        (self.transaction, category, Some(self.choice))
    }
}

/// One change of the category of a transaction.
struct Recategorized {
    transaction: i64,
    /// The transaction the category was carried from.
    from: Option<i64>,
    old: Category,
    new: Category,
}

/// What a feed said of a purchase in one sync: its bank facts, that it is gone, or both.
struct Statement {
    /// The time of the sync, which tells the reports that ended together.
    time: i64,
    batch: i64,
    reported: Reported,
    facts: Option<Facts>,
    /// Whether the purchase is gone after the sync.
    gone: bool,
}

/// What a feed said, with the account it belongs to after the correction.
type Said<'a> = (Feed<'a>, AccountId, &'a Statement);

/// A feed by its connection and the provider's identifier for the account.
type FeedKey = (ConnectionId, String);

/// What every feed said, and what it reports now, as the journal holds it.
#[derive(Default)]
struct History {
    banks: BTreeMap<ConnectionId, Bank>,
    /// Every feed that linked a purchase, the oldest first.
    feeds: Vec<FeedKey>,
    /// The accounts each feed ever belonged to, the one it belongs to now last.
    holders: BTreeMap<FeedKey, Vec<AccountId>>,
    /// The name and last digits the bank reports for each feed.
    described: BTreeMap<FeedKey, (String, Option<String>)>,
    /// The feed each account row names, a connection and the provider's identifier for the account: a live one.
    named: BTreeMap<i64, (Value, Value)>,
    /// The feeds that the account rows named from each batch on that changed one.
    live_feeds: BTreeMap<i64, Vec<FeedKey>>,
    /// The batch that removed each removed connection.
    removed: BTreeMap<ConnectionId, i64>,
    /// Each transaction's bank facts, under their journal names.
    transactions: BTreeMap<i64, Value>,
    /// The transaction of each live report.
    live: BTreeMap<Reported, i64>,
    /// The transaction each report is on, or was on last.
    last: BTreeMap<Reported, i64>,
    /// The reports that are on each transaction, or were on it last.
    reports: BTreeMap<i64, BTreeSet<Reported>>,
    /// The categories set on each purchase, the oldest first.
    set: BTreeMap<Reporter, Vec<SetCategory>>,
    /// The category each transaction shows.
    shown: BTreeMap<i64, (CategoryId, Setter)>,
    /// The choice behind each category that a transaction shows or showed, by the transaction and what set the category there.
    choices: BTreeMap<(i64, Setter), Choice>,
    /// The first category that each batch replaced by each choice, on each transaction and on any: what had set it, with the choice behind it.
    replaced: BTreeMap<i64, BTreeMap<ReplacedBy, (Setter, Choice)>>,
    /// The batch that each undo took back.
    undoes: BTreeMap<i64, i64>,
    /// What was said last under each of a connection's identifiers, and the feed that said it.
    said: BTreeMap<(ConnectionId, String), (usize, Option<Facts>)>,
    /// Everything the feeds said, in the order of the syncs.
    statements: Vec<Statement>,
    /// The names said last to be gone in a sync from before upgrade step 24, whose entries do not tell whether the bank said so.
    untold: BTreeSet<(ConnectionId, String)>,
}

/// What the entries of one batch did.
#[derive(Default)]
struct Step {
    batch: i64,
    operation: String,
    time: i64,
    /// Each report whose link was made or ended, with its place before the batch.
    before: Reports,
    /// Each ended report, with the account that held its transaction then.
    left: BTreeMap<Reported, Option<i64>>,
    /// Whether the bank itself withdrew each ended report, or another name of its purchase. Entries from before upgrade step 24 do not tell.
    itself: BTreeMap<Reported, bool>,
    /// The transactions that got other facts.
    changed: BTreeSet<i64>,
    /// The changes of categories, in their order.
    categories: Vec<Recategorized>,
    /// The accounts that were made, or got another feed.
    named: BTreeSet<i64>,
    /// The connection that was removed.
    removed: Option<ConnectionId>,
}

impl Step {
    /// Whether the batch corrected an account.
    fn corrects(&self) -> bool {
        self.operation == Operation::CorrectAccount.name()
    }

    /// Whether the batch merged a category into another one.
    fn merges(&self) -> bool {
        self.operation == Operation::ApproveCategoryRequest.name()
    }

    /// Whether the batch set the category of `change`, which it did not carry from another transaction. It did not when it gave a rule another category, or gave an earlier one back.
    fn sets(&self, change: &Recategorized) -> bool {
        change.new.is_some_and(|(_, setter)| match setter {
            Setter::Batch(batch) => batch.0 == self.batch,
            Setter::Rule(_) => change.old.is_none(),
        })
    }
}

impl History {
    fn feed(&self, place: usize) -> Feed<'_> {
        let (connection, account) = &self.feeds[place];
        Feed {
            connection: *connection,
            account,
        }
    }

    /// The purchase that a feed reported.
    fn purchased(&self, (place, identifier): &Reported) -> Purchased {
        (self.feeds[*place].0, identifier.clone())
    }

    /// The purchases that a correction of `feed`, which leaves the account `from`, concerns: those the feed ever reported, and in turn each one that ever had the same amount and date as one of them, when both belong to one account after the correction or belonged to `from` together before it (ADR-0006 decision 14). No other purchase can be taken for one of these, so its reports stay as they are. `holder` is the account each feed belongs to after the correction.
    fn concerned(
        &self,
        feed: Feed<'_>,
        from: AccountId,
        holder: impl Fn(usize) -> Option<AccountId>,
    ) -> BTreeSet<Purchased> {
        let mut equal: BTreeMap<Purchase, Vec<Purchased>> = BTreeMap::new();
        let mut had: BTreeMap<Purchased, Vec<Purchase>> = BTreeMap::new();
        for statement in &self.statements {
            let Some(facts) = &statement.facts else {
                continue;
            };
            let place = statement.reported.0;
            let left = (self.feed(place) == feed).then_some(from);
            for account in holder(place).into_iter().chain(left) {
                let purchase = Purchase {
                    account: account.0,
                    ..facts.purchase()
                };
                let purchased = self.purchased(&statement.reported);
                equal
                    .entry(purchase.clone())
                    .or_default()
                    .push(purchased.clone());
                had.entry(purchased).or_default().push(purchase);
            }
        }
        let reported = self
            .last
            .keys()
            .filter(|reported| self.feed(reported.0) == feed);
        let mut found: Vec<_> = reported.map(|reported| self.purchased(reported)).collect();
        let mut concerned = BTreeSet::new();
        while let Some(purchased) = found.pop() {
            for purchase in had.remove(&purchased).into_iter().flatten() {
                found.extend(equal.remove(&purchase).into_iter().flatten());
            }
            concerned.insert(purchased);
        }
        concerned
    }

    /// The bank of `connection`.
    fn bank(&self, connection: ConnectionId) -> Result<&Bank, StorageError> {
        self.banks
            .get(&connection)
            .ok_or(StorageError::ConnectionNotFound)
    }

    /// The accounts `feed` ever belonged to, the one it belongs to now last.
    fn holders(&self, feed: &FeedKey) -> &[AccountId] {
        self.holders.get(feed).map_or(&[], Vec::as_slice)
    }

    /// The account `feed` belongs to now.
    fn holder(&self, feed: &FeedKey) -> Option<AccountId> {
        self.holders(feed).last().copied()
    }

    /// Makes `feed` belong to `account` from here on.
    fn hold(&mut self, feed: FeedKey, account: AccountId) {
        let holders = self.holders.entry(feed).or_default();
        if holders.last() != Some(&account) {
            holders.push(account);
        }
    }

    /// Whether another account of the same bank connection belongs to `account`. Two such accounts are two at the bank, and one stored account would count an equal purchase of both only once (ADR-0006 decision 14).
    fn beside(&self, feed: &FeedKey, account: AccountId) -> bool {
        self.holders
            .keys()
            .any(|other| other.0 == feed.0 && other != feed && self.holder(other) == Some(account))
    }

    /// Reads the entry of a new account, of the feed it names, or of the bank's account it was given.
    fn name(&mut self, step: &mut Step, account: i64, field: Option<&str>, new: Value) {
        if matches!(field, None | Some(BANK_ACCOUNT))
            && let Some(feed) = feed_of(&new["provider_connection"], &new["provider_account"])
        {
            let text = |field: &str| new[field].as_str().map(str::to_owned);
            self.described.insert(
                feed.clone(),
                (text("name").unwrap_or_default(), text("last_four")),
            );
            if field.is_some() {
                self.hold(feed, AccountId(account));
                return;
            }
        }
        let (connection, provider_account) = self.named.entry(account).or_default();
        match field {
            None => {
                *connection = new["provider_connection"].clone();
                *provider_account = new["provider_account"].clone();
            }
            Some("provider_connection") => *connection = new,
            Some(_) => *provider_account = new,
        }
        step.named.insert(account);
    }

    /// The connections that were removed before `batch`.
    fn removed_before(&self, batch: i64) -> BTreeSet<ConnectionId> {
        let removed = self.removed.iter().filter(|(_, at)| **at < batch);
        removed.map(|(connection, _)| *connection).collect()
    }

    /// The provider accounts that the account rows of `connection` named in `batch`, as a JSON list.
    fn live_then(&self, connection: ConnectionId, batch: i64) -> String {
        let feeds = self.live_feeds.range(..=batch).next_back();
        let feeds = feeds.into_iter().flat_map(|(_, feeds)| feeds);
        let live: Vec<&str> = feeds
            .filter(|(of, _)| *of == connection)
            .map(|(_, account)| account.as_str())
            .collect();
        json!(live).to_string()
    }

    /// The account that holds `transaction` now.
    fn held(&self, transaction: i64) -> Option<i64> {
        self.transactions.get(&transaction)?["account"].as_i64()
    }

    /// Reads the entry of a link that was made, made live again, or `ended`.
    fn link(&mut self, step: &mut Step, reported: Reported, transaction: i64, ended: bool) {
        let before = if ended {
            let account = self.held(transaction);
            step.left.insert(reported.clone(), account);
            self.live.remove(&reported)
        } else {
            if let Some(left) = self.last.insert(reported.clone(), transaction)
                && left != transaction
            {
                self.reports.entry(left).or_default().remove(&reported);
                // A withdrawn purchase that is sent again on another transaction starts anew there.
                let moves = step.before.get(&reported).is_some_and(Option::is_some);
                if !moves && !step.corrects() {
                    self.set.remove(&Reporter::Feed(reported.clone()));
                }
            }
            let reports = self.reports.entry(transaction).or_default();
            reports.insert(reported.clone());
            self.live.insert(reported.clone(), transaction)
        };
        step.before.note(reported, before);
    }

    /// Reads the entry of a link whose name the bank withdrew after the withdrawal of another one had ended it.
    fn withdrawn(&self, step: &mut Step, reported: Reported, transaction: i64) {
        step.itself.insert(reported.clone(), true);
        step.left.insert(reported, self.held(transaction));
    }

    /// Whether another feed took the place of the feed at `place`: the row of its account does not name it.
    fn replaced(&self, place: usize) -> bool {
        let feed = &self.feeds[place];
        let row = self.holder(feed).and_then(|held| self.named.get(&held.0));
        row.is_some_and(|(connection, provider)| {
            feed_of(connection, provider).as_ref() != Some(feed)
        })
    }

    /// Reads the entry of a new transaction, or of one `field` of a transaction.
    fn transaction(
        &mut self,
        step: &mut Step,
        transaction: i64,
        field: Option<&str>,
        old: Value,
        new: Value,
    ) -> Result<(), StorageError> {
        match field {
            None => {
                self.transactions.insert(transaction, new);
            }
            Some("category") => {
                let category = |value: &Value| {
                    let text = (!value.is_null()).then(|| value.to_string());
                    parse_category(text.as_deref())
                };
                step.categories.push(Recategorized {
                    transaction,
                    from: new["carried_from"].as_i64(),
                    old: category(&old)?,
                    new: category(&new)?,
                });
            }
            Some(field) => {
                if let Some(facts) = self.transactions.get_mut(&transaction) {
                    facts[field] = new;
                    step.changed.insert(transaction);
                }
            }
        }
        Ok(())
    }

    /// Whether a report of the feed at `place` on a transaction of `account` is the word of its bank: the connection is not one of `removed`, and the feed belongs to that account.
    fn is_word(
        &self,
        removed: &BTreeSet<ConnectionId>,
        place: usize,
        account: Option<i64>,
    ) -> bool {
        let feed = &self.feeds[place];
        !removed.contains(&feed.0)
            && self
                .holder(feed)
                .is_none_or(|holder| Some(holder.0) == account)
    }

    /// Ends the batch `step`. What a sync did to a report is a statement of its feed when the report is the bank's word and the bank itself said it; every other report only went along with one that is (ADR-0006 decision 14).
    fn close(&mut self, mut step: Step) -> Result<(), StorageError> {
        if let Some(connection) = step.removed {
            self.removed.insert(connection, step.batch);
        }
        let renamed = !step.named.is_empty();
        for account in std::mem::take(&mut step.named) {
            let feed = self
                .named
                .get(&account)
                .and_then(|(connection, provider)| feed_of(connection, provider));
            if let Some(feed) = feed {
                self.hold(feed, AccountId(account));
            }
        }
        if renamed {
            let named = self.named.values();
            let feeds = named.filter_map(|(connection, provider)| feed_of(connection, provider));
            self.live_feeds.insert(step.batch, feeds.collect());
        }
        self.note_categories(&step);
        if step.operation != Operation::ProviderSync.name() {
            return Ok(());
        }
        let mut touched: BTreeSet<Reported> = step
            .before
            .iter()
            .map(|(reported, _)| reported.clone())
            .collect();
        touched.extend(step.left.keys().cloned());
        for transaction in &step.changed {
            touched.extend(self.reports.get(transaction).into_iter().flatten().cloned());
        }
        let removed = self.removed_before(step.batch);
        // As it was before the batch, which can bring back the reports of several replaced feeds under one identifier.
        let untold = self.untold.clone();
        for reported in touched {
            let (account, stored) = match (self.live.get(&reported), step.left.get(&reported)) {
                (Some(transaction), _) => {
                    (self.held(*transaction), self.transactions.get(transaction))
                }
                (None, Some(account)) => (*account, None),
                (None, None) => continue,
            };
            if !self.is_word(&removed, reported.0, account) {
                continue;
            }
            let itself = step.itself.get(&reported).copied();
            // A link that this sync made and that the bank's own withdrawal ended: the sync sent the purchase and withdrew it. An older feed's link under the name only came along.
            let sent_and_withdrawn = itself == Some(true)
                && step.before.get(&reported) == Some(&None)
                && !self.replaced(reported.0);
            // A report whose name the bank withdrew in this batch is live only because it came back along with another name of its purchase.
            let stored = if sent_and_withdrawn {
                let transaction = self.last.get(&reported);
                transaction.and_then(|transaction| self.transactions.get(transaction))
            } else {
                stored.filter(|_| itself != Some(true))
            };
            let facts = stored.map(facts).transpose()?;
            let name = (self.feeds[reported.0].0, reported.1.clone());
            let went_along = if facts.is_some() {
                self.replaced(reported.0) && !untold.contains(&name)
            } else {
                itself == Some(false)
            };
            if went_along {
                continue;
            }
            let gone = sent_and_withdrawn || facts.is_none();
            let said = (reported.0, facts.clone().filter(|_| !gone));
            let known = self.said.get(&name);
            if sent_and_withdrawn || known.map_or(!gone, |known| *known != said) {
                if gone && itself.is_none() {
                    self.untold.insert(name.clone());
                } else {
                    self.untold.remove(&name);
                }
                self.said.insert(name, said);
                self.statements.push(Statement {
                    time: step.time,
                    batch: step.batch,
                    reported,
                    facts,
                    gone,
                });
            }
        }
        Ok(())
    }

    /// Notes what the batch `step` set on each purchase (ADR-0006 decision 14). A correction sets nothing. A purchase that a sync reports for the first time, or sends again on another transaction, has what was set on the withdrawn one whose place it takes, or else what was set on the purchase whose category its transaction shows.
    fn note_categories(&mut self, step: &Step) {
        // The withdrawn report whose place a new one on each transaction takes: the last one there, in the order of the reports.
        let mut withdrawn = BTreeMap::new();
        for (other, left) in step.before.iter() {
            if let Some(left) = left
                && !self.live.contains_key(other)
            {
                withdrawn.insert(left, other);
            }
        }
        let new = step.before.iter().filter(|(_, left)| left.is_none());
        for (reported, _) in new {
            let Some(now) = self.live.get(reported).copied() else {
                continue;
            };
            let reporter = Reporter::Feed(reported.clone());
            let set = if let Some(other) = withdrawn.get(&now) {
                let other = Reporter::Feed((*other).clone());
                self.set.get(&other).cloned().unwrap_or_default()
            } else if self.set.contains_key(&reporter) {
                continue;
            } else {
                let shown = self.shown.get(&now).copied();
                shown.map_or_else(Vec::new, |shown| {
                    self.behind(now, shown, self.choice(now, shown.1))
                })
            };
            self.set.insert(reporter, set);
        }
        for change in &step.categories {
            let transaction = change.transaction;
            let choice = change.new.map(|(_, new)| self.whose(step, change, new));
            if let Some((_, old)) = change.old {
                let old = (old, self.choice(transaction, old));
                let replaced = self.replaced.entry(step.batch).or_default();
                for by in [
                    ReplacedBy::on(transaction, choice),
                    ReplacedBy::anywhere(choice),
                ] {
                    replaced.entry(by).or_insert(old);
                }
            }
            let Some((new, choice)) = change.new.zip(choice) else {
                // The undo of an exclusion takes back what the exclusion carried, with everything that came along. What was set stays, as an undo can itself be undone.
                if !step.corrects() {
                    let taken = change.old.map(|(_, old)| self.choice(transaction, old));
                    let carried = |set: &SetCategory| set.carried && Some(set.choice) == taken;
                    for reporter in self.purchases(transaction) {
                        if let Some(sets) = self.set.get_mut(&reporter)
                            && sets.iter().any(carried)
                        {
                            sets.retain(|set| !set.carried);
                        }
                    }
                }
                self.shown.remove(&transaction);
                continue;
            };
            if !step.corrects() {
                self.set_category(step, change, new, choice);
            }
            self.shown.insert(transaction, new);
            self.choices.insert((transaction, new.1), choice);
        }
    }

    /// The choice behind the category that `change` gave its transaction by `setter`. A choice belongs to the purchase it was made on, never to the transaction that shows it, so what the transaction, or the one the category came from, showed at another time does not tell it (ADR-0006 decision 14).
    fn whose(&self, step: &Step, change: &Recategorized, setter: Setter) -> Choice {
        let transaction = change.transaction;
        if step.corrects() {
            let origin = change.from.unwrap_or(transaction);
            let there = self.purchases(transaction);
            let mut sets = there.iter().filter_map(|on| self.set.get(on)).flatten();
            let brought = sets.find(|set| (set.transaction, set.setter) == (origin, setter));
            return brought.map_or((origin, setter, step.batch), |set| set.choice);
        }
        // A merge, and another category for a rule, change the category of a choice and not whose it is.
        if let Some((_, old)) = change.old
            && (step.merges() || old == setter)
        {
            return self.choice(transaction, old);
        }
        let undone = self.undoes.get(&step.batch);
        if let Some(choice) = undone.and_then(|undone| self.given_back(*undone, change, setter)) {
            return choice;
        }
        let from = change.from.map(|from| self.choice(from, setter));
        from.unwrap_or((transaction, setter, step.batch))
    }

    /// The choice behind the category of `setter` that the undo of the batch `undone` gives back by `change`: the one that this batch replaced by the choice shown until now, or, when an undo stands for what had set that one, the one that was replaced before it.
    fn given_back(&self, undone: i64, change: &Recategorized, setter: Setter) -> Option<Choice> {
        let shown = change
            .old
            .map(|(_, old)| self.choice(change.transaction, old));
        // One batch can replace several categories by one choice, or by none, each on its own transaction.
        let replaced = self.replaced.get(&undone)?;
        let mut old = replaced
            .get(&ReplacedBy::on(change.transaction, shown))
            .or_else(|| replaced.get(&ReplacedBy::anywhere(shown)))?;
        while old.0 != setter {
            let Setter::Batch(batch) = old.0 else {
                return None;
            };
            let before = self.replaced.get(&batch.0)?;
            old = before.get(&ReplacedBy::anywhere(Some(old.1)))?;
        }
        Some(old.1)
    }

    /// Notes the category `new` of `choice` that `step` gave a transaction. A category that is carried comes with everything set before it, unless a purchase there has it already. A merge counts for the purchases that have the merged category. Another category for a rule sets nothing: what was set is read as it stands (see [`Journal::own_category`]). Neither does an undo that gives a category back in place of the undone one, when a purchase there has the category it gives back. When none has it, it is that of another copy of the purchase, and each purchase that had the undone category then has it from directly before that one, so a later category counts, and so does the undone one when the undo is undone.
    fn set_category(
        &mut self,
        step: &Step,
        change: &Recategorized,
        new: (CategoryId, Setter),
        choice: Choice,
    ) {
        let there = self.purchases(change.transaction);
        let undoes = self.undoes.contains_key(&step.batch);
        if let Some((_, old)) = change.old.filter(|_| undoes) {
            let undone = self.choice(change.transaction, old);
            if there.iter().any(|reporter| self.has(reporter, choice)) {
                return;
            }
            for reporter in there {
                if let Some(sets) = self.set.get_mut(&reporter)
                    && let Some(place) = sets.iter().position(|set| set.choice == undone)
                {
                    let given_back = SetCategory {
                        transaction: choice.0,
                        category: new.0,
                        setter: new.1,
                        choice,
                        carried: false,
                    };
                    sets.insert(place, given_back);
                }
            }
        } else if let Some(from) = change.from {
            if !there.iter().any(|reporter| self.has(reporter, choice)) {
                let mut brought = self.behind(from, new, choice);
                for set in &mut brought {
                    set.carried = true;
                }
                for reporter in there {
                    self.set.entry(reporter).or_default().extend(&brought);
                }
            }
        } else if step.sets(change) {
            for reporter in there {
                if !step.merges() || self.has(&reporter, choice) {
                    self.set.entry(reporter).or_default().push(SetCategory {
                        transaction: change.transaction,
                        category: new.0,
                        setter: new.1,
                        choice,
                        carried: false,
                    });
                }
            }
        }
    }

    /// The purchase a file can report on `transaction`, and every one a feed reports there, or reported there last.
    fn purchases(&self, transaction: i64) -> Vec<Reporter> {
        let reports = self.reports.get(&transaction).into_iter().flatten();
        std::iter::once(Reporter::File(transaction))
            .chain(reports.cloned().map(Reporter::Feed))
            .collect()
    }

    /// The choice behind the category that `transaction` shows by `setter`.
    fn choice(&self, transaction: i64, setter: Setter) -> Choice {
        let known = self.choices.get(&(transaction, setter)).copied();
        known.unwrap_or((transaction, setter, 0))
    }

    /// Whether `choice` was made for the purchase of `reporter`.
    fn has(&self, reporter: &Reporter, choice: Choice) -> bool {
        let mut set = self.set.get(reporter).into_iter().flatten();
        set.any(|set| set.choice == choice)
    }

    /// Everything set on the purchase that has the `choice` behind the category `shown` of `transaction`, or that category alone when no purchase there has it.
    fn behind(
        &self,
        transaction: i64,
        (category, setter): (CategoryId, Setter),
        choice: Choice,
    ) -> Vec<SetCategory> {
        let mut there = self.purchases(transaction).into_iter();
        let has = there.find(|reporter| self.has(reporter, choice));
        if let Some(set) = has.and_then(|reporter| self.set.get(&reporter)) {
            return set.clone();
        }
        vec![SetCategory {
            transaction,
            category,
            setter,
            choice,
            carried: false,
        }]
    }

    /// The accounts, other than `to`, that may have reported a purchase that a feed of `from` or `to` reported while it belongs to another account: under the same identifier on one connection, or, where both can be one bank, with the same amount and posted date. `holder` is the account each feed belongs to now. It can name one account too many, never one too few.
    fn unsure(
        &self,
        from: AccountId,
        to: AccountId,
        holder: impl Fn(usize) -> Option<AccountId>,
    ) -> Result<BTreeSet<AccountId>, StorageError> {
        let mut identifiers: BTreeMap<_, BTreeSet<AccountId>> = BTreeMap::new();
        let mut purchases: BTreeMap<_, BTreeSet<(AccountId, ConnectionId)>> = BTreeMap::new();
        let bought = |statement: &Statement| {
            let facts = statement.facts.as_ref()?;
            (facts.state == "posted").then(|| (facts.amount, facts.posted_date.clone()))
        };
        for statement in &self.statements {
            let (place, identifier) = &statement.reported;
            let Some(ours) = holder(*place).filter(|held| [from, to].contains(held)) else {
                continue;
            };
            let connection = self.feeds[*place].0;
            let reported = identifiers.entry((connection, identifier)).or_default();
            reported.insert(ours);
            if let Some(purchase) = bought(statement) {
                let reported = purchases.entry(purchase).or_default();
                reported.insert((ours, connection));
            }
        }
        let mut unsure = BTreeSet::new();
        for statement in &self.statements {
            let (place, identifier) = &statement.reported;
            let Some(other) = holder(*place).filter(|other| *other != to) else {
                continue;
            };
            let connection = self.feeds[*place].0;
            let mut same = identifiers
                .get(&(connection, identifier))
                .is_some_and(|ours| ours.iter().any(|ours| *ours != other));
            let equal = bought(statement).and_then(|purchase| purchases.get(&purchase));
            for (ours, reporter) in equal.into_iter().flatten() {
                same |= *ours != other && self.bank(*reporter)?.may_be(self.bank(connection)?);
            }
            if same {
                unsure.insert(other);
            }
        }
        Ok(unsure)
    }
}

/// The feed that a connection and the provider's identifier for the account name in the journal, when both are there.
fn feed_of(connection: &Value, account: &Value) -> Option<FeedKey> {
    Some((
        ConnectionId(connection.as_i64()?),
        account.as_str()?.to_owned(),
    ))
}

/// The bank facts that the journal holds as `row`, of no account: the feed decides that.
fn facts(row: &Value) -> Result<Facts, StorageError> {
    let text = |field: &str| row[field].as_str().map(str::to_owned);
    let (Some(amount), Some(posted_date), Some(description), Some(name)) = (
        row["amount"].as_i64(),
        text("posted_date"),
        text("description"),
        row["state"].as_str(),
    ) else {
        return Err(StorageError::Internal(
            "a journaled transaction lacks a bank fact".into(),
        ));
    };
    Ok(Facts {
        account: 0,
        amount,
        posted_date,
        authorized_date: text("authorized_date"),
        description,
        state: state(name)?,
    })
}

/// Every stored account by its identifier, each with whether a connection that is not removed reports it.
fn stored_accounts(conn: &Connection) -> Result<Vec<(Account, bool)>, StorageError> {
    let mut statement = conn.prepare(
        "SELECT accounts.id, name, institution, last_four, closed,
             provider_connections.id IS NOT NULL AND provider_connections.removed_at IS NULL
         FROM accounts LEFT JOIN provider_connections ON provider_connections.id = accounts.provider_connection_id
         ORDER BY accounts.id",
    )?;
    let rows = statement.query_map([], |row| Ok((Account::stored(row)?, row.get(5)?)))?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// The stored account `id`, with whether a connection that is not removed reports it.
fn find(accounts: &[(Account, bool)], id: AccountId) -> Result<&(Account, bool), StorageError> {
    accounts
        .iter()
        .find(|(account, _)| account.id == id)
        .ok_or(StorageError::AccountNotFound)
}

/// The name and last digits the bank reports for `feed`. An account continued before the journal kept them has the ones of the first account it belonged to, which has the same last digits.
fn described(
    history: &History,
    feed: &FeedKey,
    accounts: &[(Account, bool)],
) -> Result<(String, Option<String>), StorageError> {
    if let Some(described) = history.described.get(feed) {
        return Ok(described.clone());
    }
    let first = history
        .holders(feed)
        .first()
        .ok_or(StorageError::BankAccountChanged)?;
    let (account, _) = find(accounts, *first)?;
    Ok((account.name.clone(), account.last_four.clone()))
}

impl Reader<'_> {
    /// Each account `connection` reports, then each one that a removed connection of the same bank reported, with the stored account it belongs to and the others the owner can choose with [`Journal::correct_account`].
    pub(crate) fn bank_accounts(
        &self,
        connection: ConnectionId,
    ) -> Result<Vec<BankAccount>, StorageError> {
        let history = history(self.conn)?;
        let accounts = stored_accounts(self.conn)?;
        let of_bank = accounts_of_bank(self.conn, connection)?;
        let bank = history.bank(connection)?;
        let mut feeds = Vec::new();
        for (feed, holders) in &history.holders {
            let reporter = history.bank(feed.0)?;
            if feed.0 == connection || (reporter.removed && reporter.is(bank)) {
                feeds.push((feed, holders, reporter.removed));
            }
        }
        feeds.sort_by_key(|(feed, ..)| feed.0 != connection);
        let mut listed = Vec::new();
        for (feed, holders, removed) in feeds {
            let Some(holder) = history.holder(feed) else {
                continue;
            };
            let choices = accounts
                .iter()
                .filter(|(choice, reported)| {
                    choice.id != holder
                        && (of_bank.contains(&choice.id) || holders.contains(&choice.id))
                        && (removed || !reported)
                        && !history.beside(feed, choice.id)
                })
                .map(|(choice, _)| choice.clone())
                .collect();
            let (name, last_four) = described(&history, feed, &accounts)?;
            listed.push(BankAccount {
                connection: feed.0,
                provider_account: feed.1.clone(),
                ended: removed,
                name,
                last_four,
                account: find(&accounts, holder)?.0.clone(),
                choices,
            });
        }
        Ok(listed)
    }
}

impl Journal<'_> {
    /// Makes the provider's `provider_account` of `connection` belong to the stored account `to`, or to a new one, instead of `from`, the account the list showed: `from` loses the feed and is closed, `to` gets it and is open, and the purchases the feed reports follow it. The feed of a removed connection moves the same way: its account stays closed, and an account that a live connection reports keeps that feed. When a new connection has reopened its account, only its purchases move. The answer is journaled also when no purchase moves. The answer that already holds changes nothing. A new one holds already when no other feed belongs to `from` and no other source ever reported a transaction of it. Answers with the account it belongs to now. While Plaid has not named the bank, `to` can only be an account that this bank's account belonged to before. An account that another one of the same connection belongs to is refused, as [`History::beside`] says, also after the connection was removed.
    pub(crate) fn correct_account(
        &mut self,
        connection: ConnectionId,
        provider_account: &str,
        from: AccountId,
        to: Option<AccountId>,
    ) -> Result<Corrected, StorageError> {
        let feed = Feed {
            connection,
            account: provider_account,
        };
        let key = (connection, provider_account.to_owned());
        let history = history(self.tx)?;
        let removed = history.bank(connection)?.removed;
        let holder = history.holder(&key);
        if let Some(to) = to
            && holder == Some(to)
        {
            return Ok(Corrected::unchanged(to));
        }
        if holder != Some(from) {
            return Err(StorageError::BankAccountChanged);
        }
        let accounts = stored_accounts(self.tx)?;
        let named = self.accounts_of(connection)?.get(provider_account) == Some(&from);
        let (name, last_four) = described(&history, &key, &accounts)?;
        let joined = if let Some(to) = to {
            let (chosen, reported) = find(&accounts, to)?;
            if !history.holders(&key).contains(&to)
                && !accounts_of_bank(self.tx, connection)?.contains(&chosen.id)
            {
                return Err(StorageError::AccountOfAnotherBank);
            }
            if (*reported && !removed) || history.beside(&key, to) {
                return Err(StorageError::AccountReportedAlready);
            }
            if named {
                self.set_feed(from, None, true)?;
                if !reported {
                    self.set_feed(to, Some((connection, provider_account)), removed)?;
                }
            }
            to
        } else {
            let alone = history
                .holders
                .keys()
                .all(|other| *other == key || history.holder(other) != Some(from));
            if alone && !self.has_other_source(feed, from)? {
                return Ok(Corrected::unchanged(from));
            }
            if named {
                self.set_feed(from, None, true)?;
            }
            let new = self.connected_account(
                connection,
                &NewAccount {
                    provider_account: provider_account.to_owned(),
                    name: name.clone(),
                    institution: find(&accounts, from)?.0.institution.clone(),
                    last_four: last_four.clone(),
                    reopen: None,
                },
            )?;
            if removed {
                self.set_feed(new, named.then_some((connection, provider_account)), true)?;
            }
            new
        };
        self.give_bank_account(
            joined,
            connection,
            provider_account,
            &name,
            last_four.as_deref(),
        )?;
        let unsure = self
            .replay(feed, from, joined, &history)?
            .into_iter()
            .map(|other| find(&accounts, other).map(|(account, _)| account.clone()))
            .collect::<Result<_, _>>()?;
        Ok(Corrected {
            account: joined,
            unsure,
        })
    }

    /// Whether a source other than `feed` ever reported a transaction of `account`.
    fn has_other_source(&self, feed: Feed<'_>, account: AccountId) -> Result<bool, StorageError> {
        Ok(self.tx.query_row(
            "SELECT EXISTS (
                 SELECT 1 FROM transaction_links JOIN transactions ON transactions.id = transaction_links.transaction_id
                 WHERE transactions.account_id = ?1
                     AND (provider_connection_id IS NOT ?2 OR provider_account IS NOT ?3)
             )",
            params![account.0, feed.connection.0, feed.account],
            |row| row.get(0),
        )?)
    }

    /// Says again what the feeds said of each purchase that the move of `feed` from the account `from` to `to` concerns (see [`History::concerned`]): every report of it ends, and what they said is repeated in the order of the syncs, by the rules of a sync, each statement judged by the connections that were removed by then (ADR-0006 decisions 6 and 14). Every other purchase keeps its reports. Returns the other accounts that may have reported a purchase of `from` or `to`, as [`History::unsure`] says.
    fn replay(
        &mut self,
        feed: Feed<'_>,
        from: AccountId,
        to: AccountId,
        history: &History,
    ) -> Result<BTreeSet<AccountId>, StorageError> {
        let holder = |place: usize| {
            if history.feed(place) == feed {
                Some(to)
            } else {
                history.holder(&history.feeds[place])
            }
        };
        let concerned = history.concerned(feed, from, holder);
        let moves = |reported: &Reported| {
            holder(reported.0).is_some() && concerned.contains(&history.purchased(reported))
        };

        let old: BTreeMap<&Reported, i64> = history
            .last
            .iter()
            .filter(|(reported, _)| moves(reported))
            .map(|(reported, transaction)| (reported, *transaction))
            .collect();
        let start = self.newest_link()?;
        let mut touched = BTreeSet::new();
        for reported in old.keys() {
            let feed = history.feed(reported.0);
            touched.extend(self.end_report(feed, &reported.1)?);
        }
        let now = self.now;
        let mut gone = BTreeSet::new();
        let said: Vec<Said> = history
            .statements
            .iter()
            .filter(|statement| moves(&statement.reported))
            .filter_map(|statement| {
                let place = statement.reported.0;
                Some((history.feed(place), holder(place)?, statement))
            })
            .collect();
        for sync in said.chunk_by(|(.., one), (.., next)| one.batch == next.batch) {
            let (said_by, _, first) = sync[0];
            let removed = history.removed_before(first.batch);
            self.end_with_removals(&removed, &mut gone, start)?;
            self.now = first.time;
            self.removed_then = Some(removed);
            self.live_then = Some(history.live_then(said_by.connection, first.batch));
            self.say_again(sync, start, &mut touched)?;
            self.now = now;
            self.live_then = None;
        }
        let removed = history.removed_before(i64::MAX);
        self.end_with_removals(&removed, &mut gone, start)?;
        self.removed_then = Some(removed);
        for purchase in &touched {
            self.settle_copies(purchase)?;
        }
        self.removed_then = None;
        self.move_categories(history, &old)?;
        history.unsure(from, to, holder)
    }

    /// Ends what the replay, which began after the link `start`, holds as pending for each connection of `removed`, as its removal did: no sync said so. `gone` holds the connections this was done for.
    fn end_with_removals(
        &mut self,
        removed: &BTreeSet<ConnectionId>,
        gone: &mut BTreeSet<ConnectionId>,
        start: i64,
    ) -> Result<(), StorageError> {
        for connection in removed {
            if gone.insert(*connection) {
                self.end_pending(*connection, start)?;
            }
        }
        Ok(())
    }

    /// Repeats what the feeds of one connection said in one sync: first the new identifiers of purchases that it otherwise left as they were, then the removals, a later name before the earlier ones, then the purchases that the connection still reports, then the others, these two by feed and identifier. [`Self::apply`] can have taken the others in another order (#585).
    fn say_again(
        &mut self,
        sync: &[Said<'_>],
        start: i64,
        touched: &mut BTreeSet<Purchase>,
    ) -> Result<(), StorageError> {
        let mut changed = BTreeSet::new();
        let mut held = Vec::new();
        let mut others = Vec::new();
        let mut sent_and_withdrawn = Vec::new();
        let connection = sync[0].0.connection;
        let withdrawn = sync
            .iter()
            .filter(|(.., statement)| statement.gone)
            .map(|(.., statement)| statement.reported.1.as_str());
        let withdrawn = self.later_names_first(connection, withdrawn)?;
        let sent = sync.iter().filter(|(.., statement)| !statement.gone);
        let sent = sent.filter_map(|(feed, account, statement)| {
            Some(Sent {
                account: feed.account,
                identifier: &statement.reported.1,
                facts: Facts {
                    account: account.0,
                    ..statement.facts.clone()?
                },
            })
        });
        let unread = &mut Applied::default();
        let renamed = self.rename(connection, &withdrawn, sent, start, &mut changed, unread)?;
        for identifier in withdrawn {
            if let Some(purchase) = self.withdraw(connection, identifier)? {
                changed.insert(purchase);
            }
        }
        for (feed, account, statement) in sync {
            let identifier = statement.reported.1.as_str();
            let Some(facts) = &statement.facts else {
                continue;
            };
            let facts = Facts {
                account: account.0,
                ..facts.clone()
            };
            if statement.gone {
                sent_and_withdrawn.push((*feed, identifier, facts));
                continue;
            }
            if renamed.contains_key(identifier) {
                continue;
            }
            let known = self.held(feed.connection, None, identifier)?;
            if known.is_some_and(|known| known.removed_at.is_none()) {
                held.push((*feed, identifier, facts));
            } else {
                others.push((*feed, identifier, facts));
            }
        }
        for (feed, identifier, facts) in held.into_iter().chain(others) {
            // A link that ended before is no report of this replay, which has not come to it yet.
            let held = self
                .held(feed.connection, Some(feed.account), identifier)?
                .filter(|held| held.removed_at.is_none() || held.link.0 > start);
            let earlier = if held.is_none() {
                self.earlier(feed, identifier, &facts)?
            } else {
                None
            };
            if let Some(earlier) = earlier {
                changed.insert(facts.purchase());
                self.link(feed, earlier.transaction, identifier)?;
                self.update(&earlier, &facts)?;
            } else {
                self.place(
                    feed,
                    identifier,
                    held,
                    &facts,
                    &mut changed,
                    &mut Applied::default(),
                )?;
            }
        }
        for (feed, identifier, facts) in sent_and_withdrawn {
            self.keep_withdrawn(feed, identifier, &facts, start, &mut changed)?;
        }
        for purchase in &changed {
            self.settle_copies(purchase)?;
        }
        touched.append(&mut changed);
        Ok(())
    }

    /// The transaction that `feed` had linked under `identifier` and that takes its report again, so a purchase keeps its transaction where it can: the newest with the same facts, which is pending or posted as the report is when something else reports it, or, when no copy that counts matches, one that nothing reports and that no file and no other connection ever linked (ADR-0006 decision 14), one of the same account first.
    pub(super) fn earlier(
        &self,
        feed: Feed<'_>,
        identifier: &str,
        facts: &Facts,
    ) -> Result<Option<Held>, StorageError> {
        let mut statement = self.tx.prepare(
            "SELECT max(links.id), transaction_id, account_id, amount, posted_date, authorized_date, description, state,
                 EXISTS (
                     SELECT 1 FROM transaction_links AS other
                     WHERE other.transaction_id = transactions.id AND other.removed_at IS NULL
                         AND other.provider_connection_id = ?1 AND other.provider_account = ?2
                 ),
                 EXISTS (
                     SELECT 1 FROM transaction_links AS other
                     WHERE other.transaction_id = transactions.id AND other.removed_at IS NULL
                 ),
                 EXISTS (
                     SELECT 1 FROM transaction_links AS other
                     WHERE other.transaction_id = transactions.id
                         AND (other.removed_at IS NULL OR other.provider_connection_id IS NOT ?1)
                 )
             FROM transaction_links AS links JOIN transactions ON transactions.id = links.transaction_id
             WHERE links.provider_connection_id = ?1 AND links.provider_account = ?2 AND links.source_identifier = ?3
             GROUP BY transaction_id
             ORDER BY max(links.id) DESC",
        )?;
        let rows = statement.query_map(
            params![feed.connection.0, feed.account, identifier],
            |row| {
                let held = Held {
                    link: LinkId(row.get(0)?),
                    own: true,
                    transaction: TransactionId(row.get(1)?),
                    removed_at: None,
                    ended_by: None,
                    facts: Facts {
                        account: row.get(2)?,
                        amount: row.get(3)?,
                        posted_date: row.get(4)?,
                        authorized_date: row.get(5)?,
                        description: row.get(6)?,
                        state: state(&row.get::<_, String>(7)?)?,
                    },
                };
                // A transaction holds one state, so another report keeps it from taking one of the other state.
                let own = row.get::<_, bool>(8)?;
                let taken = own || (row.get::<_, bool>(9)? && held.facts.state != facts.state);
                Ok((held, taken, row.get::<_, bool>(10)?))
            },
        )?;
        let mut rows: Vec<(Held, bool, bool)> = rows.collect::<Result<_, _>>()?;
        if let Some(same) = rows
            .iter()
            .position(|(held, taken, _)| !taken && held.facts.purchase() == facts.purchase())
        {
            return Ok(Some(rows.swap_remove(same).0));
        }
        if let Some(copy) = self.matching(feed, &[], facts)?
            && self.counted(copy)?
        {
            return Ok(None);
        }
        Ok(rows
            .into_iter()
            .filter(|(_, _, used)| !used)
            .map(|(held, _, _)| held)
            .min_by_key(|held| held.facts.account != facts.account))
    }

    /// Gives each transaction that a purchase left or came to its category, by one rule (ADR-0006 decision 14): a category belongs to the purchase it was set on, and a withdrawn purchase takes its own along too. `old` holds the transaction each purchase was on last.
    ///
    /// - A transaction that a source reported before the correction keeps the category it shows, unless a purchase that left has that one and none that is here does, or only a withdrawn purchase here has it and a live one has its own.
    /// - The row of a file keeps such a category too, until the purchase that left shows it where it is now and another purchase here has its own.
    /// - Otherwise it gets the first category that a purchase here has: that of a live report before that of an ended one, that of an older feed before that of a newer one, that of a file last. When none has one, it gets none.
    /// - When a purchase here was given that category, and another one later, the later one counts.
    /// - A transaction with only withdrawn purchases keeps a category that was set on it directly too, so that an undo finds it, until the purchase that left with it shows it where it is now. One that no purchase is on any more keeps it in any case.
    /// - A transaction with a live purchase that the correction does not concern is the exception to all of these: it keeps what it shows.
    ///
    /// Everything is read before anything is written, so the order of the transactions changes nothing.
    fn move_categories(
        &mut self,
        history: &History,
        old: &BTreeMap<&Reported, i64>,
    ) -> Result<(), StorageError> {
        let mut here: BTreeMap<i64, Vec<(bool, Reporter)>> = BTreeMap::new();
        let mut gone: BTreeMap<i64, Vec<(bool, Reporter, i64)>> = BTreeMap::new();
        let mut touched = BTreeSet::new();
        for (reported, left) in old {
            let (now, lives) = self.last_report(history.feed(reported.0), &reported.1)?;
            let reporter = Reporter::Feed((*reported).clone());
            if now != *left {
                touched.extend([now, *left]);
                let went = (lives, reporter.clone(), now);
                gone.entry(*left).or_default().push(went);
            }
            here.entry(now).or_default().push((lives, reporter));
        }
        // A live purchase that this correction does not concern can be on one of these transactions too, when an earlier correction moved it there. It keeps what its transaction shows.
        touched.retain(|transaction| {
            let reports = history.reports.get(transaction).into_iter().flatten();
            let mut others = reports.filter(|reported| !old.contains_key(reported));
            !others.any(|reported| history.live.contains_key(reported))
        });
        let mut given = BTreeMap::new();
        let mut giving_up = Vec::new();
        for transaction in touched {
            // One batch or one rule can give several purchases the same category, so the choice tells whose category it is.
            let held = self.held_category(history, transaction)?;
            let shows = |own: &SetCategory| held.2 == Some(own.choice);
            let mut reports = here.remove(&transaction).unwrap_or_default();
            reports.sort_by_key(|(lives, _)| !lives);
            let (mut owned, mut living) = (Vec::new(), 0);
            for (lives, reporter) in &reports {
                owned.extend(self.own_category(history, reporter)?);
                if *lives {
                    living = owned.len();
                }
            }
            let owns = owned.iter().any(shows);
            let first = owned.first().copied();
            let reported = owned.len();
            let row = self.has_file(transaction, true)?;
            if row {
                reports.push((true, Reporter::File(transaction)));
                owned.extend(self.own_category(history, &Reporter::File(transaction))?);
            }
            // A live purchase here has its own category, and none has the shown one.
            let mut others = owned[..living].iter().chain(&owned[reported..]);
            let overtaken = living > 0 && !others.any(shows);
            let unreported = !reports.iter().any(|(lives, _)| *lives);
            // An undo finds a category that is not shown meanwhile on the transaction it was set on.
            let kept = if unreported {
                self.own_category(history, &Reporter::File(transaction))?
            } else {
                None
            };
            let mut took = Vec::new();
            for (lives, reporter, now) in gone.get(&transaction).into_iter().flatten() {
                let own = self.own_category(history, reporter)?;
                took.extend(own.filter(shows).map(|_| (*lives, *now)));
            }
            let leaves = !took.is_empty() && !owned.iter().chain(&kept).any(shows);
            let reported = history.reports.get(&transaction).into_iter().flatten();
            let before = reported
                .into_iter()
                .any(|reported| history.live.contains_key(reported))
                || self.has_file(transaction, false)?;
            let mut gets = match owned.first() {
                Some(own) if !before || held.1.is_none() || leaves || overtaken => own.given(),
                None if leaves || (!before && !unreported) => (transaction, None, None),
                _ => held,
            };
            for (_, reporter) in &reports {
                if gets.2.is_some_and(|choice| history.has(reporter, choice))
                    && let Some(own) = self.own_category(history, reporter)?
                    && gets.2 != Some(own.choice)
                {
                    gets = own.given();
                }
            }
            if !owns && (row && first.is_some() || unreported && !reports.is_empty()) {
                let own = first.map_or((transaction, None, None), |own| own.given());
                giving_up.push((transaction, held.2, took, own));
            }
            given.insert(transaction, gets);
        }
        // A purchase has the category it took along where it is now, so none of these gives that one up in turn.
        giving_up.retain(|(_, held, took, _)| {
            let shown = |now| given.get(now).is_some_and(|(_, _, shown)| shown == held);
            took.iter().any(|(lives, now)| *lives && shown(now))
        });
        given.extend(giving_up.into_iter().map(|(at, _, _, own)| (at, own)));
        for (transaction, (from, category, choice)) in given {
            let (_, held, shown) = self.held_category(history, transaction)?;
            // The same category can be that of another purchase now, and the entry says so.
            if (held, shown) != (category, choice) {
                let from = Some(TransactionId(from)).filter(|from| from.0 != transaction);
                self.put_category(TransactionId(transaction), held, category, from)?;
            }
        }
        Ok(())
    }

    /// The category that `transaction` shows, with the choice behind it.
    fn held_category(&self, history: &History, transaction: i64) -> Result<Given, StorageError> {
        let held = self.category_of(TransactionId(transaction))?;
        let choice = held.map(|(_, setter)| history.choice(transaction, setter));
        Ok((transaction, held, choice))
    }

    /// Whether a file reports `transaction`, one that is `excluded` too when that is asked.
    fn has_file(&self, transaction: i64, excluded: bool) -> Result<bool, StorageError> {
        Ok(self.tx.query_row(
            "SELECT EXISTS (
                 SELECT 1 FROM transaction_links JOIN file_imports ON file_imports.id = file_import_id
                 WHERE transaction_id = ?1 AND (?2 OR NOT excluded)
             )",
            params![transaction, excluded],
            |row| row.get(0),
        )?)
    }

    /// The transaction that `feed` reports under `identifier`, or reported last, and whether that report is live.
    fn last_report(&self, feed: Feed<'_>, identifier: &str) -> Result<(i64, bool), StorageError> {
        Ok(self.tx.query_row(
            "SELECT transaction_id, removed_at IS NULL FROM transaction_links
             WHERE provider_connection_id = ?1 AND provider_account = ?2 AND source_identifier = ?3
             ORDER BY removed_at IS NOT NULL, id DESC LIMIT 1",
            params![feed.connection.0, feed.account, identifier],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?)
    }

    /// What set the category that the purchase of `reporter` has as things stand now: the last one whose setter stands, with the category that the setter gives now.
    fn own_category(
        &self,
        history: &History,
        reporter: &Reporter,
    ) -> Result<Option<SetCategory>, StorageError> {
        for set in history.set.get(reporter).into_iter().flatten().rev() {
            if let Some(category) = self.set_by(set.category, set.setter)? {
                return Ok(Some(SetCategory { category, ..*set }));
            }
        }
        Ok(None)
    }

    /// Ends the live link of `feed` under `identifier`, and returns the purchase it reported.
    fn end_report(
        &mut self,
        feed: Feed<'_>,
        identifier: &str,
    ) -> Result<Option<Purchase>, StorageError> {
        let held = self
            .held(feed.connection, Some(feed.account), identifier)?
            .filter(|held| held.own && held.removed_at.is_none());
        if let Some(held) = &held {
            self.end(held.link)?;
        }
        Ok(held.map(|held| held.facts.purchase()))
    }

    /// The identifier of the newest link.
    fn newest_link(&self) -> Result<i64, StorageError> {
        Ok(self.tx.query_row(
            "SELECT coalesce(max(id), 0) FROM transaction_links",
            [],
            |row| row.get(0),
        )?)
    }
}

/// Reads what every feed said and reports.
fn history(conn: &Connection) -> Result<History, StorageError> {
    let mut history = History::default();
    {
        let mut statement = conn.prepare(
            "SELECT id, environment, provider_institution, removed_at IS NOT NULL FROM provider_connections",
        )?;
        let rows = statement.query_map([], |row| {
            let bank = Bank {
                environment: row.get(1)?,
                institution: row.get(2)?,
                removed: row.get(3)?,
            };
            Ok((ConnectionId(row.get(0)?), bank))
        })?;
        history.banks = rows.collect::<Result<_, _>>()?;
    }
    {
        // A removed connection is older than one that is not; the feeds of one connection replaced each other in the order they first linked a purchase.
        let mut statement = conn.prepare(
            "SELECT provider_connection_id, provider_account
             FROM transaction_links JOIN provider_connections ON provider_connections.id = provider_connection_id
             GROUP BY provider_connection_id, provider_account
             ORDER BY provider_connections.removed_at IS NULL, provider_connections.removed_at, provider_connection_id,
                 min(transaction_links.id)",
        )?;
        let rows = statement.query_map([], |row| Ok((ConnectionId(row.get(0)?), row.get(1)?)))?;
        history.feeds = rows.collect::<Result<_, _>>()?;
    }
    {
        let mut statement = conn.prepare(
            "SELECT undone_by_batch_id, id FROM batches WHERE undone_by_batch_id IS NOT NULL",
        )?;
        let rows = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        history.undoes = rows.collect::<Result<_, _>>()?;
    }
    let places: BTreeMap<FeedKey, usize> = history.feeds.iter().cloned().zip(0..).collect();
    let mut statement = conn.prepare(
        "SELECT entries.batch_id, batches.operation, batches.created_at,
             coalesce(links.transaction_id, entries.transaction_id), entries.field, entries.new_value,
             links.provider_connection_id, links.provider_account, links.source_identifier, entries.account_id,
             entries.provider_connection_id, entries.old_value,
             withdrawn.source_identifier IS links.source_identifier
         FROM journal_entries AS entries
         JOIN batches ON batches.id = entries.batch_id
         LEFT JOIN transaction_links AS links ON links.id = entries.transaction_link_id
         LEFT JOIN transaction_links AS withdrawn ON entries.field = 'ended_by' AND withdrawn.id = entries.new_value
         WHERE (links.provider_connection_id IS NOT NULL
                 AND (entries.field IS NULL OR entries.field IN ('removed_at', 'ended_by', 'withdrawn')))
             OR (entries.transaction_id IS NOT NULL
                 AND (entries.field IS NULL OR entries.field IN
                     ('amount', 'posted_date', 'authorized_date', 'description', 'state', 'account', 'category')))
             OR (entries.account_id IS NOT NULL
                 AND (entries.field IS NULL OR entries.field IN ('provider_connection', 'provider_account', 'bank_account')))
             OR (entries.provider_connection_id IS NOT NULL AND entries.field = 'removed_at')
         ORDER BY entries.id",
    )?;
    let mut rows = statement.query([])?;
    let mut step = Step::default();
    while let Some(row) = rows.next()? {
        let batch: i64 = row.get(0)?;
        if batch != step.batch {
            history.close(std::mem::take(&mut step))?;
            step.batch = batch;
            step.operation = row.get(1)?;
            step.time = row.get(2)?;
        }
        let field: Option<String> = row.get(4)?;
        let value = |column: usize| -> Result<Value, StorageError> {
            let text: Option<String> = row.get(column)?;
            text.map_or(Ok(Value::Null), |text| serde_json::from_str(&text))
                .map_err(|error| StorageError::Internal(Box::new(error)))
        };
        let new = value(5)?;
        if let Some(connection) = row.get(6)? {
            let feed = (ConnectionId(connection), row.get(7)?);
            if let Some(place) = places.get(&feed) {
                let (reported, transaction) = ((*place, row.get(8)?), row.get(3)?);
                let ended = field.is_some() && !new.is_null();
                match field.as_deref() {
                    Some("ended_by") if ended => {
                        step.itself.insert(reported, row.get(12)?);
                    }
                    // A report that comes back takes nothing from what the bank said in the same batch.
                    Some("ended_by") => {}
                    Some("withdrawn") => history.withdrawn(&mut step, reported, transaction),
                    _ => history.link(&mut step, reported, transaction, ended),
                }
            }
        } else if let Some(account) = row.get(9)? {
            history.name(&mut step, account, field.as_deref(), new);
        } else if let Some(connection) = row.get(10)? {
            step.removed = Some(ConnectionId(connection));
        } else {
            history.transaction(&mut step, row.get(3)?, field.as_deref(), value(11)?, new)?;
        }
    }
    history.close(step)?;
    Ok(history)
}
