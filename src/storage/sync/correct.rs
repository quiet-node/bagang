//! The owner's correction of which stored account a bank's account belongs to (issue #329). A feed moves to another account, and what every feed of the two accounts said is said again, as the journal holds it, so the purchases are the ones the right answer would have given from the start (ADR-0013 decision 5). Nothing is asked from the bank.

use super::{Applied, ConnectionId, Facts, Feed, Held, LinkId, Purchase, TransactionId, state};
use crate::storage::journal::{Journal, Operation};
use crate::storage::sign_in::NewAccount;
use crate::storage::undo::Category;
use crate::storage::{Account, AccountId, Reader, StorageError};
use rusqlite::{Connection, OptionalExtension, params};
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
    /// The name and last digits the bank reports, also when the account it belongs to has others.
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
    /// Other accounts that reported a purchase of this one: while one of them belongs to the wrong account, a total can be too high.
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
    reported: Reported,
    facts: Option<Facts>,
    /// Whether the feed was live then, not one that a repair had already replaced.
    live: bool,
}

/// What every feed said, and what it reports now, as the journal holds it.
#[derive(Default)]
struct History {
    /// Every feed that linked a purchase, the oldest first.
    feeds: Vec<(ConnectionId, String)>,
    /// The account of each feed: the one it last spoke for in a sync, or the one a later correction gave it.
    accounts: BTreeMap<usize, i64>,
    /// The feed each account row names, a connection and the provider's identifier for the account: a live one.
    named: BTreeMap<i64, (Value, Value)>,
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
    /// What each feed said last of each purchase.
    said: BTreeMap<Reported, Option<Facts>>,
    /// Everything the feeds said, in the order of the syncs.
    statements: Vec<Statement>,
}

/// What the entries of one batch did.
#[derive(Default)]
struct Step {
    batch: i64,
    operation: String,
    time: i64,
    /// Each report whose link was made or ended, with its place before the batch.
    before: BTreeMap<Reported, Option<Place>>,
    /// The transaction each ended report left last.
    left: BTreeMap<Reported, i64>,
    /// The transactions that got other facts.
    changed: BTreeSet<i64>,
    /// Each transaction that got its category from another one, with that one.
    carried: BTreeMap<i64, i64>,
    /// The account of the first purchase each feed linked.
    accounts: BTreeMap<usize, i64>,
    /// The feed that linked a purchase last, with the transaction, whose account may still change with the same report.
    linked: Option<(usize, i64)>,
}

impl History {
    fn feed(&self, place: usize) -> Feed<'_> {
        let (connection, account) = &self.feeds[place];
        Feed {
            connection: *connection,
            account,
        }
    }

    /// The account of a transaction.
    fn account(&self, transaction: i64) -> Option<i64> {
        self.transactions.get(&transaction)?["account"].as_i64()
    }

    /// Reads the entry of a new account, or of one `field` of the feed it names.
    fn name(&mut self, account: i64, field: Option<&str>, new: Value) {
        let (connection, provider_account) = self.named.entry(account).or_default();
        match field {
            None => {
                *connection = new["provider_connection"].clone();
                *provider_account = new["provider_account"].clone();
            }
            Some("provider_connection") => *connection = new,
            Some(_) => *provider_account = new,
        }
    }

    /// Whether an account names the feed.
    fn is_live(&self, place: usize) -> bool {
        let (connection, account) = &self.feeds[place];
        self.named.values().any(|(named, provider_account)| {
            *named == connection.0 && *provider_account == *account
        })
    }

    /// Ends the report that linked a purchase last.
    fn settle(&self, step: &mut Step) {
        if let Some((place, transaction)) = step.linked.take()
            && let Some(account) = self.account(transaction)
        {
            step.accounts.entry(place).or_insert(account);
        }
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
        self.settle(step);
        if !ended {
            step.linked = Some((reported.0, transaction));
        }
        let reports = self.reports.entry(transaction).or_default();
        let before = if ended {
            reports.remove(&reported);
            step.left.insert(reported.clone(), transaction);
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

    /// Ends the batch `step`. In a sync, a purchase's newest feed speaks; the older reports of the same transaction only follow it (ADR-0013 decision 13).
    fn close(&mut self, mut step: Step) -> Result<(), StorageError> {
        self.settle(&mut step);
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
        for reported in touched {
            let live = self.live.get(&reported).map(|(transaction, _)| transaction);
            let account = live.and_then(|transaction| self.account(*transaction));
            let Some(transaction) = live.or_else(|| step.left.get(&reported)) else {
                continue;
            };
            let left = step.left.iter().filter(|(_, left)| *left == transaction);
            let newer = self
                .reports
                .get(transaction)
                .into_iter()
                .flatten()
                .chain(left.map(|(other, _)| other))
                .any(|other| other.0 > reported.0);
            if let Some(account) = account {
                let known = self.accounts.entry(reported.0).or_insert(account);
                if !newer {
                    *known = account;
                }
            }
            if newer {
                continue;
            }
            let facts = live
                .and_then(|transaction| self.transactions.get(transaction))
                .map(facts)
                .transpose()?;
            if self.said.get(&reported).unwrap_or(&None) != &facts {
                self.said.insert(reported.clone(), facts.clone());
                let live = self.is_live(reported.0);
                self.statements.push(Statement {
                    time: step.time,
                    batch: step.batch,
                    reported,
                    facts,
                    live,
                });
            }
        }
        Ok(())
    }

    /// Ends a correction: each feed that spoke again belongs to the account it spoke for, a report that is where it was before counts as linked there since then, and a category it brought belongs to the reports that came along.
    fn close_correction(&mut self, mut step: Step) {
        // A pending purchase changes its account and keeps its link.
        for transaction in &step.changed {
            if let Some((place, _)) = self.reports.get(transaction).and_then(BTreeSet::last)
                && let Some(account) = self.account(*transaction)
            {
                step.accounts.entry(*place).or_insert(account);
            }
        }
        self.accounts.extend(step.accounts);
        for (transaction, from) in step.carried {
            let came = step
                .before
                .iter()
                .filter(|(reported, before)| {
                    before.is_some_and(|(before, _)| before == from)
                        && self
                            .live
                            .get(*reported)
                            .is_some_and(|(now, _)| *now == transaction)
                })
                .map(|(reported, _)| reported.clone())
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

/// Whether the connection was removed.
fn is_removed(conn: &Connection, connection: ConnectionId) -> Result<bool, StorageError> {
    conn.query_row(
        "SELECT removed_at IS NOT NULL FROM provider_connections WHERE id = ?1",
        params![connection.0],
        |row| row.get(0),
    )
    .optional()?
    .ok_or(StorageError::ConnectionNotFound)
}

/// The account `feed` belongs to: the one whose row names it, or else, for a feed that another one replaced on its account, the one that `history` holds.
fn holder(
    conn: &Connection,
    history: &History,
    feed: Feed<'_>,
) -> Result<Option<AccountId>, StorageError> {
    let named: Option<i64> = conn
        .query_row(
            "SELECT id FROM accounts WHERE provider_connection_id = ?1 AND provider_account = ?2",
            params![feed.connection.0, feed.account],
            |row| row.get(0),
        )
        .optional()?;
    let told = || {
        history
            .accounts
            .iter()
            .find(|(place, _)| history.feed(**place) == feed)
            .map(|(_, account)| *account)
    };
    Ok(named.or_else(told).map(AccountId))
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

/// Whether two stored accounts are of one bank. A missing name matches nothing, as in [`Reader::closed_matches`].
fn same_bank(one: &Account, other: &Account) -> bool {
    one.institution.is_some() && one.institution == other.institution
}

/// The stored account `id`, with whether a connection that is not removed reports it.
fn find(accounts: &[(Account, bool)], id: AccountId) -> Result<&(Account, bool), StorageError> {
    accounts
        .iter()
        .find(|(account, _)| account.id == id)
        .ok_or(StorageError::AccountNotFound)
}

/// The stored account whose name and last digits are the ones the bank reports for `feed`: the one that the connection's sign-in gave the feed to, or else `holder`, which has it now.
fn described<'a>(
    conn: &Connection,
    feed: Feed<'_>,
    holder: AccountId,
    accounts: &'a [(Account, bool)],
) -> Result<&'a Account, StorageError> {
    let first = conn.query_row(
        "SELECT coalesce(
             (SELECT account_id FROM journal_entries
              WHERE batch_id = (SELECT created_batch_id FROM provider_connections WHERE id = ?1)
                  AND account_id IS NOT NULL
                  AND ((field IS NULL AND json_extract(new_value, '$.provider_account') = ?2)
                      OR (field = 'provider_account' AND json_extract(new_value, '$') = ?2))
              LIMIT 1),
             ?3
         )",
        params![feed.connection.0, feed.account, holder.0],
        |row| row.get(0).map(AccountId),
    )?;
    find(accounts, first).map(|(account, _)| account)
}

impl Reader<'_> {
    /// Each account `connection` reports, with the ones whose identifier a repair replaced, then each one that a removed connection of the same bank reported, with the stored account it belongs to and the others the owner can choose with [`Journal::correct_account`].
    pub(crate) fn bank_accounts(
        &self,
        connection: ConnectionId,
    ) -> Result<Vec<BankAccount>, StorageError> {
        is_removed(self.conn, connection)?;
        let accounts = stored_accounts(self.conn)?;
        let history = history(self.conn)?;
        let feeds: Vec<(i64, String, bool)> = {
            let mut statement = self.conn.prepare(
                "SELECT provider_connections.id, feeds.provider_account,
                     provider_connections.removed_at IS NOT NULL OR NOT EXISTS (
                         SELECT 1 FROM accounts
                         WHERE accounts.provider_connection_id = provider_connections.id
                             AND accounts.provider_account = feeds.provider_account
                     )
                 FROM (
                     SELECT provider_connection_id, provider_account FROM accounts WHERE provider_connection_id IS NOT NULL
                     UNION
                     SELECT provider_connection_id, provider_account FROM transaction_links
                     WHERE provider_connection_id IS NOT NULL
                 ) AS feeds
                 JOIN provider_connections ON provider_connections.id = feeds.provider_connection_id
                 WHERE provider_connections.id = ?1 OR provider_connections.removed_at IS NOT NULL
                 ORDER BY provider_connections.id <> ?1, provider_connections.id, feeds.provider_account",
            )?;
            let rows = statement.query_map(params![connection.0], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })?;
            rows.collect::<Result<_, _>>()?
        };
        let mut banks = Vec::new();
        let mut listed = Vec::new();
        for (id, provider_account, ended) in feeds {
            let feed = Feed {
                connection: ConnectionId(id),
                account: &provider_account,
            };
            let Some(holder) = holder(self.conn, &history, feed)? else {
                continue;
            };
            let (account, _) = find(&accounts, holder)?;
            if feed.connection == connection {
                banks.push(account);
            } else if !banks.iter().any(|bank| same_bank(bank, account)) {
                continue;
            }
            let choices = accounts
                .iter()
                .filter(|(choice, reported)| {
                    choice.id != holder && same_bank(choice, account) && (ended || !reported)
                })
                .map(|(choice, _)| choice.clone())
                .collect();
            let bank = described(self.conn, feed, holder, &accounts)?;
            listed.push(BankAccount {
                connection: feed.connection,
                name: bank.name.clone(),
                last_four: bank.last_four.clone(),
                account: account.clone(),
                ended,
                choices,
                provider_account,
            });
        }
        Ok(listed)
    }
}

impl Journal<'_> {
    /// Makes the provider's `provider_account` of `connection` belong to the stored account `to`, or to a new one, instead of `from`, the account the list showed: `from` loses the feed and is closed, `to` gets it and is open, and the purchases the feed reports follow it. The feed of a removed connection moves the same way: its account stays closed, and an account that a live connection reports keeps that feed. A feed that another one replaced on its account, as a repair or a reconnect does, has no account to open or close: only its purchases move, also to an account that a live connection reports. Answers with the account it belongs to now. The answer that already holds changes nothing.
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
        let removed = is_removed(self.tx, connection)?;
        let history = history(self.tx)?;
        let holder = holder(self.tx, &history, feed)?;
        if let Some(to) = to
            && holder == Some(to)
        {
            return Ok(Corrected::unchanged(to));
        }
        if holder != Some(from) {
            return Err(StorageError::BankAccountChanged);
        }
        let accounts = stored_accounts(self.tx)?;
        let (left, left_reported) = find(&accounts, from)?;
        let mut places = BTreeMap::new();
        for place in 0..history.feeds.len() {
            if let Some(holder) = self::holder(self.tx, &history, history.feed(place))? {
                places.insert(place, holder);
            }
        }
        let named = self.account_of(connection, provider_account)? == Some(from);
        let live = named && !removed;
        let joined = if let Some(to) = to {
            let (chosen, reported) = find(&accounts, to)?;
            if !same_bank(chosen, left) {
                return Err(StorageError::AccountOfAnotherBank);
            }
            if *reported && live {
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
            if (named || !*left_reported) && !self.has_other_source(feed, from)? {
                return Ok(Corrected::unchanged(from));
            }
            if named {
                self.set_feed(from, None, true)?;
            }
            let bank = described(self.tx, feed, from, &accounts)?;
            let new = self.connected_account(
                connection,
                &NewAccount {
                    provider_account: provider_account.to_owned(),
                    name: bank.name.clone(),
                    institution: bank.institution.clone(),
                    last_four: bank.last_four.clone(),
                    reopen: None,
                },
            )?;
            if !live {
                self.set_feed(new, named.then_some((connection, provider_account)), true)?;
            }
            new
        };
        let unsure = self
            .replay(feed, from, joined, &history, &places)?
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

    /// Says again what the feeds of the accounts `from` and `to` said, with `feed` as one of `to`: every report of theirs ends, and each feed, the oldest first, repeats its syncs as they came, by the rules of a sync (ADR-0006 decision 6). `places` holds the account each feed had before. A purchase that a feed of another account spoke of last stays as it is. Returns the accounts of the other feeds that reported a purchase of these.
    fn replay(
        &mut self,
        feed: Feed<'_>,
        from: AccountId,
        to: AccountId,
        history: &History,
        places: &BTreeMap<usize, AccountId>,
    ) -> Result<Vec<AccountId>, StorageError> {
        let account = |place: usize| {
            let held = places.get(&place).copied();
            if history.feed(place) == feed {
                Some(to)
            } else {
                held.filter(|held| [from, to].contains(held))
            }
        };
        let name = |(place, identifier): &Reported| (history.feeds[*place].0, identifier.clone());
        let mut last = BTreeMap::new();
        for statement in &history.statements {
            last.insert(name(&statement.reported), statement.reported.0);
        }
        let ours: BTreeSet<_> = history
            .said
            .keys()
            .filter(|(place, _)| account(*place).is_some())
            .map(name)
            .collect();
        let unsure: BTreeSet<AccountId> = history
            .said
            .keys()
            .filter(|reported| account(reported.0).is_none() && ours.contains(&name(reported)))
            .filter_map(|(place, _)| places.get(place).copied())
            .collect();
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
        let moves = |reported: &Reported| {
            let name = name(reported);
            account(reported.0).is_some()
                && !still.contains(&name)
                && last.get(&name).is_some_and(|last| account(*last).is_some())
        };
        self.move_pending(feed, to)?;

        let old: BTreeMap<&Reported, Place> = history
            .live
            .iter()
            .filter(|(reported, _)| moves(reported))
            .map(|(reported, place)| (reported, *place))
            .collect();
        let counted: BTreeSet<i64> = {
            let mut statement = self
                .tx
                .prepare("SELECT id FROM counted_transactions WHERE account_id IN (?1, ?2)")?;
            let rows = statement.query_map(params![from.0, to.0], |row| row.get(0))?;
            rows.collect::<Result<_, _>>()?
        };
        let start = self.newest_link()?;
        let mut touched = BTreeSet::new();
        for reported in old.keys() {
            let feed = history.feed(reported.0);
            touched.extend(self.end_report(feed, &reported.1)?);
        }
        let now = self.now;
        for place in 0..history.feeds.len() {
            let Some(account) = account(place) else {
                continue;
            };
            let said: Vec<&Statement> = history
                .statements
                .iter()
                .filter(|statement| statement.reported.0 == place && moves(&statement.reported))
                .collect();
            for sync in said.chunk_by(|one, next| one.batch == next.batch) {
                self.now = sync[0].time;
                self.say_again(history.feed(place), account, sync, start, &mut touched)?;
            }
        }
        self.now = now;
        for purchase in &touched {
            self.settle_copies(purchase)?;
        }
        self.move_categories(history, &old, &counted)?;
        Ok(unsure.into_iter().collect())
    }

    /// Repeats what `feed` said in one sync, for its account `account`, in the order of [`Self::apply`].
    fn say_again(
        &mut self,
        feed: Feed<'_>,
        account: AccountId,
        sync: &[&Statement],
        start: i64,
        touched: &mut BTreeSet<Purchase>,
    ) -> Result<(), StorageError> {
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
                        let decided = statement.live.then_some(held.transaction);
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

    /// The transaction that `feed` had linked under `identifier` and that takes its report again, so a purchase keeps its transaction where it can: the newest with the same facts, or, when no copy that counts matches, one that nothing reports and that no file and no other connection ever linked (ADR-0006 decision 14), one of the same account first.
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
                     WHERE other.transaction_id = transactions.id
                         AND (other.removed_at IS NULL OR other.provider_connection_id IS NOT ?1)
                 )
             FROM transaction_links AS links JOIN transactions ON transactions.id = links.transaction_id
             WHERE links.provider_connection_id = ?1 AND links.provider_account = ?2 AND links.source_identifier = ?3
                 AND state = 'posted'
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
                Ok((held, row.get::<_, bool>(8)?, row.get::<_, bool>(9)?))
            },
        )?;
        let mut rows: Vec<(Held, bool, bool)> = rows.collect::<Result<_, _>>()?;
        if let Some(same) = rows
            .iter()
            .position(|(held, reported, _)| !reported && held.facts.purchase() == facts.purchase())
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

    /// Moves the pending purchases that `feed` alone, or as the newest of its connection, reports to the account `to`. A pending purchase matches no copy, so nothing else changes (ADR-0006 decision 10).
    fn move_pending(&mut self, feed: Feed<'_>, to: AccountId) -> Result<(), StorageError> {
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
    let places: BTreeMap<(i64, String), usize> = history
        .feeds
        .iter()
        .enumerate()
        .map(|(place, (connection, account))| ((connection.0, account.clone()), place))
        .collect();
    let mut statement = conn.prepare(
        "SELECT entries.batch_id, batches.operation, batches.created_at, entries.id,
             coalesce(links.transaction_id, entries.transaction_id), entries.field, entries.new_value,
             links.provider_connection_id, links.provider_account, links.source_identifier, entries.account_id
         FROM journal_entries AS entries
         JOIN batches ON batches.id = entries.batch_id
         LEFT JOIN transaction_links AS links ON links.id = entries.transaction_link_id
         WHERE (links.provider_connection_id IS NOT NULL AND (entries.field IS NULL OR entries.field = 'removed_at'))
             OR (entries.transaction_id IS NOT NULL
                 AND (entries.field IS NULL OR entries.field IN
                     ('account', 'amount', 'posted_date', 'authorized_date', 'description', 'state', 'category')))
             OR (entries.account_id IS NOT NULL
                 AND (entries.field IS NULL OR entries.field IN ('provider_connection', 'provider_account')))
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
        let entry = row.get(3)?;
        let field: Option<String> = row.get(5)?;
        let new: Option<String> = row.get(6)?;
        let new = new
            .map_or(Ok(Value::Null), |new| serde_json::from_str(&new))
            .map_err(|error| StorageError::Internal(Box::new(error)))?;
        if let Some(connection) = row.get(7)? {
            let feed: (i64, String) = (connection, row.get(8)?);
            if let Some(place) = places.get(&feed) {
                let ended = field.is_some() && !new.is_null();
                history.link(&mut step, (*place, row.get(9)?), row.get(4)?, entry, ended);
            }
        } else if let Some(account) = row.get(10)? {
            history.name(account, field.as_deref(), new);
        } else {
            history.transaction(&mut step, row.get(4)?, entry, field.as_deref(), new);
        }
    }
    history.close(step)?;
    Ok(history)
}
