//! The owner's correction of which stored account a bank's account belongs to (issue #329). A feed moves to another account, and what the feeds of the two accounts said is said again, in the order the journal holds it, so the purchases are the ones the right answer would have given from the start (ADR-0013 decision 5). Nothing is asked from the bank.

use super::{Applied, ConnectionId, Facts, Feed, Held, LinkId, Purchase, TransactionId, state};
use crate::storage::accounts::{BANK_ACCOUNT, accounts_of_bank};
use crate::storage::journal::{Journal, Operation};
use crate::storage::sign_in::NewAccount;
use crate::storage::undo::Category;
use crate::storage::{Account, AccountId, Reader, StorageError};
use rusqlite::{Connection, params};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

/// One account a bank reports, the stored account it belongs to, and the stored accounts it may belong to instead.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct BankAccount {
    pub(crate) connection: ConnectionId,
    /// The provider's identifier for the account.
    pub(crate) provider_account: String,
    /// Whether the bank reports nothing more for this account, because its connection was removed or a repair gave the account another identifier.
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
    /// Other accounts that may have reported a purchase of this one: while the bank's account of one of them belongs to the wrong account, a total can be too high.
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

/// Where a purchase is reported: its transaction, and the journal entry that linked it there.
type Place = (i64, i64);

/// What a feed said of a purchase in one sync: its bank facts, or that it is gone.
struct Statement {
    /// The time of the sync, which tells the reports that ended together.
    time: i64,
    batch: i64,
    /// The newest link that was made before the sync.
    newest: i64,
    reported: Reported,
    facts: Option<Facts>,
}

/// What a feed said, with the account it belongs to after the correction.
type Said<'a> = (Feed<'a>, AccountId, &'a Statement);

/// A feed by its connection and the provider's identifier for the account.
type FeedKey = (ConnectionId, String);

/// The feeds that nobody spoke for at one moment.
#[derive(Clone, Default)]
struct Silent {
    /// The connections that were removed.
    removed: BTreeSet<ConnectionId>,
    /// The feeds that an account had named and none named any more.
    replaced: BTreeSet<FeedKey>,
}

/// The moment of a sync that a correction says again.
pub(in crate::storage) struct Moment {
    silent: Silent,
    /// The account each feed belongs to after the correction, as far as the journal tells.
    accounts: BTreeMap<FeedKey, AccountId>,
    /// The newest link that was made before the sync.
    newest: i64,
    /// The newest link that was made before the correction.
    start: i64,
}

impl Moment {
    /// Whether the feed spoke and belongs to `account`. One whose account the journal does not tell may belong to it.
    pub(super) fn belongs(&self, feed: Feed<'_>, account: AccountId) -> bool {
        let key = (feed.connection, feed.account.to_owned());
        !self.silent.replaced.contains(&key)
            && self.accounts.get(&key).is_none_or(|held| *held == account)
    }

    /// Whether the connection was removed.
    pub(super) fn removed(&self, connection: ConnectionId) -> bool {
        self.silent.removed.contains(&connection)
    }

    /// Whether the feed was replaced by another one of its connection.
    pub(super) fn replaced(&self, feed: Feed<'_>) -> bool {
        self.silent
            .replaced
            .contains(&(feed.connection, feed.account.to_owned()))
    }

    /// The links that were made by then: those up to the first one, and those after the second one, which the correction made again.
    pub(super) fn links(&self) -> (i64, i64) {
        (self.newest, self.start)
    }
}

/// A connection's bank, and whether the connection was removed.
struct Bank {
    environment: String,
    /// Plaid's identifier for the bank, when Plaid named one.
    institution: Option<String>,
    removed: bool,
}

impl Bank {
    /// Whether both are surely one bank. A bank Plaid has not named is no other connection's.
    fn is(&self, other: &Self) -> bool {
        self.may_be(other) && self.institution.is_some() && other.institution.is_some()
    }

    /// Whether both can be one bank, as far as Plaid has named them.
    fn may_be(&self, other: &Self) -> bool {
        self.environment == other.environment
            && (self.institution == other.institution
                || self.institution.is_none()
                || other.institution.is_none())
    }
}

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
    /// The connections removed so far.
    removed: BTreeSet<ConnectionId>,
    /// The feeds nobody spoke for after each batch that changed what an account names or removed a connection.
    silent: BTreeMap<i64, Silent>,
    /// Each transaction's bank facts, under their journal names.
    transactions: BTreeMap<i64, Value>,
    /// Each live report.
    live: BTreeMap<Reported, Place>,
    /// The live reports of each transaction.
    reports: BTreeMap<i64, BTreeSet<Reported>>,
    /// The journal entry that last set each transaction's category.
    categories: BTreeMap<i64, i64>,
    /// The transactions whose category a correction brought, with the reports that came along with it.
    brought: BTreeMap<i64, BTreeSet<Reported>>,
    /// What was said last under each of a connection's identifiers, and the feed that said it.
    said: BTreeMap<(ConnectionId, String), (usize, Option<Facts>)>,
    /// Everything the feeds said, in the order of the syncs.
    statements: Vec<Statement>,
    /// The newest link read so far.
    newest: i64,
}

/// What the entries of one batch did.
#[derive(Default)]
struct Step {
    batch: i64,
    operation: String,
    time: i64,
    /// The newest link that was made before the batch.
    newest: i64,
    /// Each report whose link was made or ended, with its place before the batch.
    before: BTreeMap<Reported, Option<Place>>,
    /// The transaction each ended report left last, with the journal entry that ended it and the account that held the transaction then.
    left: BTreeMap<Reported, (Place, Option<i64>)>,
    /// The transactions that got other facts.
    changed: BTreeSet<i64>,
    /// Each transaction that got its category from another one, with that one.
    carried: BTreeMap<i64, i64>,
    /// The accounts that were made, or got another feed.
    named: BTreeSet<i64>,
    /// The connection that was removed.
    removed: Option<ConnectionId>,
}

impl History {
    fn feed(&self, place: usize) -> Feed<'_> {
        let (connection, account) = &self.feeds[place];
        Feed {
            connection: *connection,
            account,
        }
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

    /// Whether another account of the same bank connection belongs to `account`, and the bank listed it beside the one of `feed`: at the last moment the connection was there, neither had been replaced. Two such accounts are two at the bank, and one stored account would count an equal purchase of both only once (ADR-0006 decision 14).
    fn beside(&self, feed: &FeedKey, account: AccountId) -> bool {
        let mut moments = self.silent.values().rev();
        let last = moments.find(|silent| !silent.removed.contains(&feed.0));
        let replaced = |feed: &FeedKey| last.is_some_and(|last| last.replaced.contains(feed));
        !replaced(feed)
            && self.holders.keys().any(|other| {
                other.0 == feed.0
                    && other != feed
                    && self.holder(other) == Some(account)
                    && !replaced(other)
            })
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

    /// Whether an account names the feed.
    fn is_named(&self, feed: &FeedKey) -> bool {
        self.named
            .values()
            .any(|(connection, account)| *connection == feed.0.0 && *account == feed.1)
    }

    /// The feeds nobody spoke for just before `batch`, by the order of the journal.
    fn silent_before(&self, batch: i64) -> Silent {
        let last = self.silent.range(..batch).next_back();
        let mut silent = last.map(|(_, silent)| silent.clone()).unwrap_or_default();
        if std::env::var("REPL").is_ok() {
            silent.replaced.clear();
        }
        silent
    }

    /// The account that holds `transaction` now.
    fn held(&self, transaction: i64) -> Option<i64> {
        self.transactions.get(&transaction)?["account"].as_i64()
    }

    /// Reads the entry of a link that was made, made live again, or `ended`.
    fn link(
        &mut self,
        step: &mut Step,
        reported: Reported,
        transaction: i64,
        entry: i64,
        ended: bool,
    ) {
        let reports = self.reports.entry(transaction).or_default();
        let before = if ended {
            reports.remove(&reported);
            let account = self.held(transaction);
            step.left
                .insert(reported.clone(), ((transaction, entry), account));
            self.live.remove(&reported)
        } else {
            reports.insert(reported.clone());
            self.live.insert(reported.clone(), (transaction, entry))
        };
        step.before.entry(reported).or_insert(before);
    }

    /// Reads the entry of a new transaction, or of one `field` of a transaction.
    fn transaction(
        &mut self,
        step: &mut Step,
        transaction: i64,
        entry: i64,
        field: Option<&str>,
        new: Value,
    ) {
        match field {
            None => {
                self.transactions.insert(transaction, new);
            }
            Some("category") => {
                self.categories.insert(transaction, entry);
                self.brought.remove(&transaction);
                match new["carried_from"].as_i64() {
                    Some(from) => step.carried.insert(transaction, from),
                    None => step.carried.remove(&transaction),
                };
            }
            Some(field) => {
                if let Some(facts) = self.transactions.get_mut(&transaction) {
                    facts[field] = new;
                    step.changed.insert(transaction);
                }
            }
        }
    }

    /// Whether a report of the feed at `place` on a transaction of `account` is what the bank says: somebody spoke for the feed, and it belongs to that account.
    fn is_word(&self, silent: &Silent, place: usize, account: Option<i64>) -> bool {
        let feed = &self.feeds[place];
        !silent.removed.contains(&feed.0)
            && !silent.replaced.contains(feed)
            && (std::env::var("MOVED").is_ok()
                || self
                    .holder(feed)
                    .is_none_or(|holder| Some(holder.0) == account))
    }

    /// Ends the batch `step`. In a sync, a feed that somebody spoke for at the time says its own reports; a report of a silent feed only follows such a report of the same transaction (ADR-0006 decision 14). A silent feed's report that ended follows only one that ended before it: a withdrawal ends its own report first, then those that go along. Any other end is a withdrawal of the report itself. Of two feeds that report one purchase under one identifier, the one whose account holds it said so: the bank moved the purchase there (ADR-0006 decision 1).
    fn close(&mut self, mut step: Step) -> Result<(), StorageError> {
        let feeds_changed = !step.named.is_empty() || step.removed.is_some();
        self.removed.extend(step.removed);
        for account in std::mem::take(&mut step.named) {
            let feed = self
                .named
                .get(&account)
                .and_then(|(connection, provider)| feed_of(connection, provider));
            if let Some(feed) = feed {
                self.hold(feed, AccountId(account));
            }
        }
        if feeds_changed {
            let replaced = self
                .holders
                .keys()
                .filter(|feed| !self.is_named(feed))
                .cloned()
                .collect();
            let removed = self.removed.clone();
            self.silent.insert(step.batch, Silent { removed, replaced });
        }
        if step.operation == Operation::CorrectAccount.name() {
            self.close_correction(step);
            return Ok(());
        }
        if step.operation != Operation::ProviderSync.name() {
            return Ok(());
        }
        let mut touched: BTreeSet<Reported> = step.before.into_keys().collect();
        for transaction in &step.changed {
            touched.extend(self.reports.get(transaction).into_iter().flatten().cloned());
        }
        let silent = self.silent_before(step.batch);
        let spoke = |place: usize| {
            let feed = &self.feeds[place];
            !silent.removed.contains(&feed.0) && !silent.replaced.contains(feed)
        };
        // The transactions that a report of a feed that spoke left, with the first entry that ended one.
        let mut left: BTreeMap<i64, i64> = BTreeMap::new();
        for ((feed, _), ((transaction, entry), _)) in &step.left {
            if spoke(*feed) {
                let first = left.entry(*transaction).or_insert(*entry);
                *first = (*first).min(*entry);
            }
        }
        // The transactions that the word of the bank left, with the first entry that ended one.
        let mut new_left: BTreeMap<i64, i64> = BTreeMap::new();
        for ((feed, _), ((transaction, entry), account)) in &step.left {
            if self.is_word(&silent, *feed, *account) {
                let first = new_left.entry(*transaction).or_insert(*entry);
                *first = (*first).min(*entry);
            }
        }
        let mut spoken = Vec::new();
        for reported in touched {
            let live = self.live.get(&reported).map(|(transaction, _)| transaction);
            let ended = step.left.get(&reported).map(|(place, _)| place);
            let Some(transaction) = live.or(ended.map(|(transaction, _)| transaction)) else {
                continue;
            };
            let ended = ended.filter(|_| live.is_none()).map(|(_, entry)| *entry);
            let feed = &self.feeds[reported.0];
            let follows = if std::env::var("PUSHED").is_ok() {
                step.left.iter().any(|((feed, _), ((from, entry), _))| {
                    from == transaction
                        && *feed > reported.0
                        && ended.is_none_or(|ended| *entry < ended)
                }) || (ended.is_none()
                    && self
                        .reports
                        .get(transaction)
                        .into_iter()
                        .flatten()
                        .any(|(feed, _)| *feed > reported.0))
            } else if silent.removed.contains(&feed.0) && std::env::var("BELOW").is_err() {
                // The bank said nothing more for a removed connection: its report went along.
                true
            } else if spoke(reported.0) {
                let holds = self.transactions.get(transaction);
                std::env::var("MOVED").is_err()
                    && live.is_some()
                    && holds.is_some_and(|facts| {
                        self.holder(feed)
                            .is_some_and(|held| facts["account"].as_i64() != Some(held.0))
                    })
            } else if std::env::var("PLACE").is_ok() {
                step.left.iter().any(|((feed, _), ((from, entry), _))| {
                    from == transaction
                        && (spoke(*feed), *feed) > (false, reported.0)
                        && ended.is_none_or(|ended| *entry < ended)
                }) || (ended.is_none()
                    && self
                        .reports
                        .get(transaction)
                        .into_iter()
                        .flatten()
                        .any(|(feed, _)| (spoke(*feed), *feed) > (false, reported.0)))
            } else {
                left.get(transaction)
                    .is_some_and(|left| ended.is_none_or(|ended| *left < ended))
                    || (ended.is_none()
                        && self
                            .reports
                            .get(transaction)
                            .into_iter()
                            .flatten()
                            .any(|(feed, _)| spoke(*feed)))
            };
            let connection = self.feeds[reported.0].0;
            let follows = if ["READ", "PUSHED", "PLACE"]
                .iter()
                .any(|one| std::env::var(one).is_ok())
            {
                follows
            } else {
                match (live, step.left.get(&reported)) {
                    (None, None) => continue,
                    // The bank said nothing more for a removed connection: its report went along.
                    _ if silent.removed.contains(&connection)
                        && std::env::var("BELOW").is_err() =>
                    {
                        true
                    }
                    (Some(transaction), _) => {
                        let account = self.held(*transaction);
                        !self.is_word(&silent, reported.0, account)
                            && (std::env::var("LIVEWORD").is_ok()
                                || new_left.contains_key(transaction)
                                || self
                                    .reports
                                    .get(transaction)
                                    .into_iter()
                                    .flatten()
                                    .any(|(feed, _)| self.is_word(&silent, *feed, account)))
                    }
                    (None, Some(((transaction, entry), account))) => {
                        !self.is_word(&silent, reported.0, *account)
                            && (std::env::var("ENDWORD").is_ok()
                                || new_left.get(transaction).is_some_and(|left| left < entry)
                                || (0..self.feeds.len()).any(|feed| {
                                    self.feeds[feed].0 == connection
                                        && self.live.contains_key(&(feed, reported.1.clone()))
                                }))
                    }
                }
            };
            if follows {
                continue;
            }
            let facts = live
                .and_then(|transaction| self.transactions.get(transaction))
                .map(facts)
                .transpose()?;
            spoken.push((reported, facts));
        }
        // In one update an identifier is withdrawn once: when one of its reports has a feed that an account still names, only that one is said again.
        let name = |reported: &Reported| (self.feeds[reported.0].0, reported.1.clone());
        let withdrawn: BTreeSet<_> = spoken
            .iter()
            .filter(|(reported, facts)| facts.is_none() && spoke(reported.0))
            .map(|(reported, _)| name(reported))
            .collect();
        if std::env::var("ONCE").is_err() {
            spoken.retain(|(reported, facts)| {
                facts.is_some() || spoke(reported.0) || !withdrawn.contains(&name(reported))
            });
        }
        if std::env::var("RANK").is_ok() {
            // The withdrawal of the feed whose account held the transaction, else of one that an account still names.
            let rank = |reported: &Reported| match step.left.get(reported) {
                Some((_, account)) if self.is_word(&silent, reported.0, *account) => 2,
                _ => u8::from(spoke(reported.0)),
            };
            let mut best: BTreeMap<_, u8> = BTreeMap::new();
            for (reported, _) in spoken.iter().filter(|(_, facts)| facts.is_none()) {
                let best = best.entry(name(reported)).or_default();
                *best = rank(reported).max(*best);
            }
            spoken.retain(|(reported, facts)| {
                facts.is_some() || best.get(&name(reported)) == Some(&rank(reported))
            });
        }
        for (reported, facts) in spoken {
            let name = name(&reported);
            let said = (reported.0, facts.clone());
            let known = self.said.get(&name);
            if known.map_or(facts.is_some(), |known| *known != said) {
                self.said.insert(name, said);
                self.statements.push(Statement {
                    time: step.time,
                    batch: step.batch,
                    newest: step.newest,
                    reported,
                    facts,
                });
            }
        }
        Ok(())
    }

    /// Ends a correction: a report that is where it was before counts as linked there since then, and a category it brought belongs to the reports that came along.
    fn close_correction(&mut self, step: Step) {
        let mut left: BTreeMap<i64, Vec<&Reported>> = BTreeMap::new();
        for (reported, before) in &step.before {
            if let Some((transaction, _)) = before {
                left.entry(*transaction).or_default().push(reported);
            }
        }
        for (transaction, from) in step.carried {
            let came = left
                .get(&from)
                .into_iter()
                .flatten()
                .filter(|reported| {
                    self.live
                        .get(**reported)
                        .is_some_and(|(now, _)| *now == transaction)
                })
                .map(|reported| (*reported).clone())
                .collect();
            self.brought.insert(transaction, came);
        }
        for (reported, before) in step.before {
            if let (Some(before), Some(now)) = (before, self.live.get_mut(&reported))
                && now.0 == before.0
            {
                *now = before;
            }
        }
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
    /// Each account `connection` reports, with the ones whose identifier a repair replaced, then each one that a removed connection of the same bank reported, with the stored account it belongs to and the others the owner can choose with [`Journal::correct_account`].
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
            let ended = removed || (std::env::var("ENDED").is_err() && !history.is_named(feed));
            let choices = accounts
                .iter()
                .filter(|(choice, reported)| {
                    choice.id != holder
                        && (of_bank.contains(&choice.id) || holders.contains(&choice.id))
                        && (ended || !reported)
                        && (std::env::var("SHARE").is_ok() || !history.beside(feed, choice.id))
                })
                .map(|(choice, _)| choice.clone())
                .collect();
            let (name, last_four) = described(&history, feed, &accounts)?;
            listed.push(BankAccount {
                connection: feed.0,
                provider_account: feed.1.clone(),
                ended,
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
    /// Makes the provider's `provider_account` of `connection` belong to the stored account `to`, or to a new one, instead of `from`, the account the list showed: `from` loses the feed and is closed, `to` gets it and is open, and the purchases the feed reports follow it. The feed of a removed connection moves the same way: its account stays closed, and an account that a live connection reports keeps that feed. A feed that another one replaced on its account, as a repair or a reconnect does, has no account to open or close: only its purchases move, also to an account that a live connection reports. The answer is journaled also when no purchase moves, and the answer that already holds changes nothing. Answers with the account it belongs to now. While Plaid has not named the bank, `to` can only be an account that this bank's account belonged to before. An account that another one of the same connection belongs to is refused, as [`History::beside`] says, also after the connection was removed.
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
        let named = self.account_of(connection, provider_account)? == Some(from);
        let live = named && !removed;
        let (name, last_four) = described(&history, &key, &accounts)?;
        let joined = if let Some(to) = to {
            let (chosen, reported) = find(&accounts, to)?;
            if !history.holders(&key).contains(&to)
                && !accounts_of_bank(self.tx, connection)?.contains(&chosen.id)
            {
                return Err(StorageError::AccountOfAnotherBank);
            }
            if (*reported && live) || (std::env::var("SHARE").is_err() && history.beside(&key, to))
            {
                return Err(StorageError::AccountReportedAlready);
            }
            if named {
                self.set_feed(from, None, true)?;
                if !reported {
                    let closed = removed && std::env::var("CLOSED").is_err();
                    self.set_feed(to, Some((connection, provider_account)), closed)?;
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
            if !live {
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

    /// Says again what the feeds of the accounts `from` and `to` said, with `feed` as one of `to`, and what those of each account said that the bank moved a purchase of these to or from: every report of theirs ends, and what they said is repeated in the order of the syncs, by the rules of a sync, each statement judged by the feeds that were silent at that moment (ADR-0006 decisions 6 and 14). Returns the other accounts that may have reported a purchase of these, as [`History::unsure`] says.
    fn replay(
        &mut self,
        feed: Feed<'_>,
        from: AccountId,
        to: AccountId,
        history: &History,
    ) -> Result<BTreeSet<AccountId>, StorageError> {
        if std::env::var("PENDING").is_ok_and(|value| value == "old") {
            return self.replay_before(feed, from, to, history);
        }
        let holder = |place: usize| {
            if history.feed(place) == feed {
                Some(to)
            } else {
                history.holder(&history.feeds[place])
            }
        };
        let name = |(place, identifier): &Reported| (history.feeds[*place].0, identifier.clone());
        let mut holders: BTreeMap<_, BTreeSet<AccountId>> = BTreeMap::new();
        for statement in &history.statements {
            let held = holder(statement.reported.0);
            let holders = holders.entry(name(&statement.reported)).or_default();
            holders.extend(held);
        }
        let mut accounts = BTreeSet::from([from, to]);
        if std::env::var("HOP").is_ok() {
            let start = accounts.clone();
            for held in holders.values() {
                if !held.is_disjoint(&start) {
                    accounts.extend(held);
                }
            }
            holders.clear();
        }
        if std::env::var("ALL").is_ok() {
            for held in holders.values() {
                accounts.extend(held);
            }
        }
        loop {
            let known = accounts.len();
            for holders in holders.values() {
                if !holders.is_disjoint(&accounts) {
                    accounts.extend(holders);
                }
            }
            if accounts.len() == known {
                break;
            }
        }
        let mut last = BTreeMap::new();
        for statement in &history.statements {
            last.insert(name(&statement.reported), statement.reported.0);
        }
        if std::env::var("TWO").is_ok() {
            accounts = BTreeSet::from([from, to]);
        }
        let account = |place: usize| holder(place).filter(|held| accounts.contains(held));
        let moves = |reported: &Reported| {
            if std::env::var("TWO").is_ok()
                && !last
                    .get(&name(reported))
                    .is_some_and(|last| account(*last).is_some())
            {
                return false;
            }
            account(reported.0).is_some()
        };

        let old: BTreeMap<&Reported, Place> = history
            .live
            .iter()
            .filter(|(reported, _)| moves(reported))
            .map(|(reported, place)| (reported, *place))
            .collect();
        let counted: BTreeSet<i64> = {
            let mut statement = self
                .tx
                .prepare("SELECT id FROM counted_transactions WHERE account_id = ?1")?;
            let mut counted = BTreeSet::new();
            for account in &accounts {
                let rows = statement.query_map([account.0], |row| row.get(0))?;
                for transaction in rows {
                    counted.insert(transaction?);
                }
            }
            counted
        };
        let start = self.newest_link()?;
        let mut touched = BTreeSet::new();
        for reported in old.keys() {
            let feed = history.feed(reported.0);
            touched.extend(self.end_report(feed, &reported.1)?);
        }
        let belongs: BTreeMap<FeedKey, AccountId> = (0..history.feeds.len())
            .filter_map(|place| Some((history.feeds[place].clone(), holder(place)?)))
            .collect();
        let now = self.now;
        let mut gone = BTreeSet::new();
        let mut said: Vec<Said> = history
            .statements
            .iter()
            .filter(|statement| moves(&statement.reported))
            .filter_map(|statement| {
                let place = statement.reported.0;
                Some((history.feed(place), account(place)?, statement))
            })
            .collect();
        if std::env::var("OLD").is_ok() {
            said.sort_by_key(|(.., statement)| statement.reported.0);
        }
        for sync in said.chunk_by(|(.., one), (.., next)| one.batch == next.batch) {
            let (.., first) = sync[0];
            let silent = history.silent_before(first.batch);
            self.end_with_removals(&silent, &mut gone, start)?;
            self.now = first.time;
            self.moment = Some(Moment {
                silent,
                accounts: belongs.clone(),
                newest: first.newest,
                start,
            });
            self.say_again(sync, start, &mut touched)?;
            self.now = now;
        }
        self.moment = None;
        self.end_with_removals(&history.silent_before(i64::MAX), &mut gone, start)?;
        for purchase in &touched {
            self.settle_copies(purchase)?;
        }
        self.move_categories(history, &old, &counted)?;
        history.unsure(from, to, holder)
    }

    /// The code before the fix of the pending statements, for the red proofs of this throwaway branch.
    fn replay_before(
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
        let name = |(place, identifier): &Reported| (history.feeds[*place].0, identifier.clone());
        let mut holders: BTreeMap<_, BTreeSet<AccountId>> = BTreeMap::new();
        for statement in &history.statements {
            let held = holder(statement.reported.0);
            let holders = holders.entry(name(&statement.reported)).or_default();
            holders.extend(held);
        }
        let mut accounts = BTreeSet::from([from, to]);
        loop {
            let known = accounts.len();
            for holders in holders.values() {
                if !holders.is_disjoint(&accounts) {
                    accounts.extend(holders);
                }
            }
            if accounts.len() == known {
                break;
            }
        }
        let account = |place: usize| holder(place).filter(|held| accounts.contains(held));
        let pending = |transaction: &i64| {
            history
                .transactions
                .get(transaction)
                .is_some_and(|facts| facts["state"] == "pending")
        };
        let still: BTreeSet<_> = history
            .live
            .iter()
            .filter(|(_, (transaction, _))| pending(transaction))
            .map(|(reported, _)| name(reported))
            .collect();
        let moves =
            |reported: &Reported| account(reported.0).is_some() && !still.contains(&name(reported));
        self.move_pending_before(feed, to)?;

        let old: BTreeMap<&Reported, Place> = history
            .live
            .iter()
            .filter(|(reported, _)| moves(reported))
            .map(|(reported, place)| (reported, *place))
            .collect();
        let counted: BTreeSet<i64> = {
            let mut statement = self
                .tx
                .prepare("SELECT id FROM counted_transactions WHERE account_id = ?1")?;
            let mut counted = BTreeSet::new();
            for account in &accounts {
                let rows = statement.query_map([account.0], |row| row.get(0))?;
                for transaction in rows {
                    counted.insert(transaction?);
                }
            }
            counted
        };
        let start = self.newest_link()?;
        let mut touched = BTreeSet::new();
        for reported in old.keys() {
            let feed = history.feed(reported.0);
            touched.extend(self.end_report(feed, &reported.1)?);
        }
        let now = self.now;
        let said: Vec<&Statement> = history
            .statements
            .iter()
            .filter(|statement| moves(&statement.reported))
            .collect();
        for sync in
            said.chunk_by(|one, next| (one.batch, one.reported.0) == (next.batch, next.reported.0))
        {
            let place = sync[0].reported.0;
            let Some(account) = account(place) else {
                continue;
            };
            self.now = sync[0].time;
            self.moment = Some(Moment {
                silent: history.silent_before(sync[0].batch),
                accounts: BTreeMap::new(),
                newest: i64::MAX,
                start,
            });
            self.say_again_before(history.feed(place), account, sync, start, &mut touched)?;
        }
        self.now = now;
        self.moment = None;
        for purchase in &touched {
            self.settle_copies(purchase)?;
        }
        self.move_categories(history, &old, &counted)?;
        history.unsure(from, to, holder)
    }

    /// The code before the fix of the pending statements, for the red proofs of this throwaway branch.
    fn say_again_before(
        &mut self,
        feed: Feed<'_>,
        account: AccountId,
        sync: &[&Statement],
        start: i64,
        touched: &mut BTreeSet<Purchase>,
    ) -> Result<(), StorageError> {
        let live = !self
            .moment
            .as_ref()
            .is_some_and(|moment| moment.replaced(feed));
        let mut changed = BTreeSet::new();
        let mut held = Vec::new();
        let mut others = Vec::new();
        for statement in sync {
            let identifier = statement.reported.1.as_str();
            match &statement.facts {
                None => {
                    // The feed may have been replaced since: what it ended when it was live ends again.
                    let held = self.held(feed.connection, None, identifier)?;
                    if let Some(held) = held.filter(|held| held.removed_at.is_none()) {
                        let decided = live.then_some(held.transaction);
                        for link in self.reports_of(feed.connection, identifier, decided)? {
                            self.end(link.link)?;
                        }
                        changed.insert(held.facts.purchase());
                    }
                }
                Some(facts) if facts.state == "posted" => {
                    let facts = Facts {
                        account: account.0,
                        ..facts.clone()
                    };
                    let known = self.held(feed.connection, None, identifier)?;
                    if known.is_some_and(|known| known.removed_at.is_none()) {
                        held.push((identifier, facts));
                    } else {
                        others.push((identifier, facts));
                    }
                }
                Some(_) => {}
            }
        }
        for (identifier, facts) in held.into_iter().chain(others) {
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
        for purchase in &changed {
            self.settle_copies(purchase)?;
        }
        touched.append(&mut changed);
        Ok(())
    }

    /// The code before the fix of the pending statements, for the red proofs of this throwaway branch.
    fn move_pending_before(&mut self, feed: Feed<'_>, to: AccountId) -> Result<(), StorageError> {
        let identifiers: Vec<String> = {
            let mut statement = self.tx.prepare(
                "SELECT source_identifier
                 FROM transaction_links AS links JOIN transactions ON transactions.id = links.transaction_id
                 WHERE provider_connection_id = ?1 AND provider_account = ?2 AND removed_at IS NULL AND state = 'pending'
                     AND NOT EXISTS (
                         SELECT 1 FROM transaction_links AS newer
                         WHERE newer.transaction_id = links.transaction_id AND newer.removed_at IS NULL AND newer.id > links.id
                     )
                 ORDER BY links.id",
            )?;
            let rows =
                statement.query_map(params![feed.connection.0, feed.account], |row| row.get(0))?;
            rows.collect::<Result<_, _>>()?
        };
        for identifier in identifiers {
            if let Some(held) = self.held(feed.connection, Some(feed.account), &identifier)? {
                let facts = Facts {
                    account: to.0,
                    ..held.facts.clone()
                };
                self.update(&held, &facts)?;
            }
        }
        Ok(())
    }

    /// Ends what the replay, which began after the link `start`, holds as pending for each connection of `silent` that was removed, as its removal did: no sync said so. `gone` holds the connections this was done for.
    fn end_with_removals(
        &mut self,
        silent: &Silent,
        gone: &mut BTreeSet<ConnectionId>,
        start: i64,
    ) -> Result<(), StorageError> {
        for connection in &silent.removed {
            if gone.insert(*connection) {
                self.end_pending(*connection, start)?;
            }
        }
        Ok(())
    }

    /// Repeats what the feeds of one connection said in one sync, in the order of [`Self::apply`].
    fn say_again(
        &mut self,
        sync: &[Said<'_>],
        start: i64,
        touched: &mut BTreeSet<Purchase>,
    ) -> Result<(), StorageError> {
        let mut changed = BTreeSet::new();
        let mut held = Vec::new();
        let mut others = Vec::new();
        for (feed, _, statement) in sync {
            let identifier = statement.reported.1.as_str();
            if statement.facts.is_some() {
                continue;
            }
            // The feed may have been replaced since: what it ended when it was live ends again.
            let live = !self
                .moment
                .as_ref()
                .is_some_and(|moment| moment.replaced(*feed));
            let held = self.held(feed.connection, None, identifier)?;
            if let Some(held) = held.filter(|held| held.removed_at.is_none()) {
                let decided = live.then_some(held.transaction);
                for link in self.reports_of(feed.connection, identifier, decided)? {
                    self.end(link.link)?;
                }
                changed.insert(held.facts.purchase());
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
        for purchase in &changed {
            self.settle_copies(purchase)?;
        }
        touched.append(&mut changed);
        Ok(())
    }

    /// The transaction that `feed` had linked under `identifier` and that takes its report again, so a purchase keeps its transaction where it can: the newest with the same facts, which is pending or posted as the report is when something else reports it, or, when no copy that counts matches, one that nothing reports and that no file and no other connection ever linked (ADR-0006 decision 14), one of the same account first.
    fn earlier(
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

    /// Gives each category to the purchase it was set on. The replay moves none: what it carried is taken back first. Then a purchase that has another transaction now takes the category of the one it left, when that one counts no longer or got its category while this purchase was reported there. A category the transaction has of its own stays, and of two that a new transaction would take, the older feed's. `old` holds where each report was, and `counted` the transactions that counted. A category an earlier correction brought leaves a transaction that still counts together with the purchase that brought it.
    fn move_categories(
        &mut self,
        history: &History,
        old: &BTreeMap<&Reported, Place>,
        counted: &BTreeSet<i64>,
    ) -> Result<(), StorageError> {
        let carried: Vec<TransactionId> = {
            let mut statement = self.tx.prepare(
                "SELECT DISTINCT transaction_id FROM journal_entries WHERE batch_id = ?1 AND field = 'category' ORDER BY transaction_id",
            )?;
            let rows =
                statement.query_map(params![self.batch.0], |row| row.get(0).map(TransactionId))?;
            rows.collect::<Result<_, _>>()?
        };
        for transaction in carried {
            let category = self.category_of(transaction)?;
            if category.is_some() {
                self.put_category(transaction, category, None, None)?;
            }
        }
        let mut categories: BTreeMap<i64, Category> = BTreeMap::new();
        for (transaction, _) in old.values() {
            categories.insert(*transaction, self.category_of(TransactionId(*transaction))?);
        }
        let mut given = BTreeSet::new();
        for place in (0..history.feeds.len()).rev() {
            for (reported, (left, since)) in old.iter().filter(|(reported, _)| reported.0 == place)
            {
                let Some(joined) = self.reported_on(history.feed(place), &reported.1)? else {
                    continue;
                };
                let category = categories.get(left).copied().flatten();
                if joined.0 == *left || category.is_none() {
                    continue;
                }
                let held = self.category_of(joined)?;
                let brought = given.contains(&joined.0) || history.brought.contains_key(&joined.0);
                let free = held.is_none() || (brought && !counted.contains(&joined.0));
                let came_along = history.categories.get(left).is_some_and(|set| set >= since);
                if free && (came_along || !self.counted(TransactionId(*left))?) {
                    self.put_category(joined, held, category, Some(TransactionId(*left)))?;
                    given.insert(joined.0);
                }
            }
        }
        for (transaction, came) in &history.brought {
            let transaction = TransactionId(*transaction);
            let category = self.category_of(transaction)?;
            if given.contains(&transaction.0) || category.is_none() || !self.counted(transaction)? {
                continue;
            }
            let mut stays = false;
            for (place, identifier) in came {
                stays |= self.reported_on(history.feed(*place), identifier)? == Some(transaction);
            }
            if !stays {
                self.put_category(transaction, category, None, None)?;
            }
        }
        Ok(())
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

    /// The transaction that `feed` reports under `identifier`.
    fn reported_on(
        &self,
        feed: Feed<'_>,
        identifier: &str,
    ) -> Result<Option<TransactionId>, StorageError> {
        Ok(self
            .held(feed.connection, Some(feed.account), identifier)?
            .filter(|held| held.own && held.removed_at.is_none())
            .map(|held| held.transaction))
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
    let places: BTreeMap<FeedKey, usize> = history.feeds.iter().cloned().zip(0..).collect();
    let mut statement = conn.prepare(
        "SELECT entries.batch_id, batches.operation, batches.created_at, entries.id,
             coalesce(links.transaction_id, entries.transaction_id), entries.field, entries.new_value,
             links.provider_connection_id, links.provider_account, links.source_identifier, entries.account_id,
             entries.provider_connection_id, links.id
         FROM journal_entries AS entries
         JOIN batches ON batches.id = entries.batch_id
         LEFT JOIN transaction_links AS links ON links.id = entries.transaction_link_id
         WHERE (links.provider_connection_id IS NOT NULL AND (entries.field IS NULL OR entries.field = 'removed_at'))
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
            step.newest = history.newest;
        }
        let entry = row.get(3)?;
        let field: Option<String> = row.get(5)?;
        let new: Option<String> = row.get(6)?;
        let new = new
            .map_or(Ok(Value::Null), |new| serde_json::from_str(&new))
            .map_err(|error| StorageError::Internal(Box::new(error)))?;
        if let Some(connection) = row.get(7)? {
            history.newest = history.newest.max(row.get(12)?);
            let feed = (ConnectionId(connection), row.get(8)?);
            if let Some(place) = places.get(&feed) {
                let ended = field.is_some() && !new.is_null();
                history.link(&mut step, (*place, row.get(9)?), row.get(4)?, entry, ended);
            }
        } else if let Some(account) = row.get(10)? {
            history.name(&mut step, account, field.as_deref(), new);
        } else if let Some(connection) = row.get(11)? {
            step.removed = Some(ConnectionId(connection));
        } else {
            history.transaction(&mut step, row.get(4)?, entry, field.as_deref(), new);
        }
    }
    history.close(step)?;
    Ok(history)
}
