//! One bank that is connected once and never removed (issue #575). Each count, amount, day and account has one right value: what the bank said last. It is compared without a bound and without an exception. An agent sorts purchases in between and takes a category back, and each purchase is compared too: one that the bank did not withdraw or replace since it was sorted has the category set last, and any other has none or one that the history gives it. The exact rules for equal purchases that share a place are in the fixed tests.
use super::*;
use crate::storage::testing::StoredTransaction;
use crate::storage::{Actor, BatchId};
use prop::sample::Index;
use std::collections::HashMap;

/// What the bank, the owner or the agent does.
#[derive(Clone, Debug)]
enum Deed {
    Update(Vec<Said>),
    /// The agent sorts one of the posted purchases into one of the categories.
    Sort(Index, usize),
    /// The last sorting that was not taken back yet is taken back.
    Undo,
    /// The owner says that one of the bank's two accounts belongs to another stored account, or to a new one.
    Correct(usize, usize),
}

/// What one update says of one of the bank's purchases.
#[derive(Clone, Debug)]
enum Said {
    Report(usize, Facts),
    Withdraw(usize),
    /// The update reports the purchase and withdraws it, and the withdrawal decides (ADR-0006 decision 6).
    Both(usize, Facts),
    /// The bank withdraws the purchase and sends it as posted under a new identifier.
    Post(usize, Facts),
}

/// A purchase as the bank reports it.
#[derive(Clone, Copy, Debug)]
struct Facts {
    /// Which of the bank's two accounts it is in.
    side: usize,
    amount: i64,
    day: &'static str,
    pending: bool,
}

/// An identifier the bank sent, as it stands now.
#[derive(Clone, Debug)]
struct Purchase {
    facts: Facts,
    reported: bool,
    /// The categories the purchase showed or was given, and those of the pending purchase it replaced.
    had: BTreeSet<i64>,
    /// Each transaction it was on: how many sortings there were when it was first seen there, and whether it had then the account, amount and day of the purchase there just before.
    on: BTreeMap<TransactionId, (usize, bool)>,
    /// The category it showed before the first sorting and after each one that stands, the last one last. It is empty for a purchase that nobody sorted since the bank last withdrew or replaced it. A purchase that took over a sorted transaction has the category from before here too, once that sorting is taken back.
    sorted: Vec<(Option<BatchId>, Option<i64>)>,
}

/// A stored account, an amount and a day.
type Place = (AccountId, i64, &'static str);

/// A sorting that was not taken back.
struct Call {
    batch: BatchId,
    transaction: TransactionId,
    category: i64,
    /// Whether it gave the transaction its first category.
    first: bool,
    /// How many sortings there were before it.
    before: usize,
}

/// The categories of a purchase that is gone from a stored account as it was.
struct Gone {
    account: AccountId,
    side: usize,
    amount: i64,
    day: &'static str,
    had: BTreeSet<i64>,
}

fn facts() -> impl Strategy<Value = Facts> {
    let amount = prop_oneof![3 => Just(500_i64), 1 => Just(600)];
    let day = prop_oneof![3 => Just("2026-12-01"), 1 => Just("2026-12-02")];
    let pending = prop::bool::weighted(0.15);
    (0..2_usize, amount, day, pending).prop_map(|(side, amount, day, pending)| Facts {
        side,
        amount,
        day,
        pending,
    })
}

fn deed() -> impl Strategy<Value = Deed> {
    let said = prop_oneof![
        6 => (0..4_usize, facts()).prop_map(|(at, facts)| Said::Report(at, facts)),
        2 => (0..4_usize).prop_map(Said::Withdraw),
        1 => (0..4_usize, facts()).prop_map(|(at, facts)| Said::Both(at, facts)),
        1 => (0..4_usize, facts()).prop_map(|(at, facts)| Said::Post(at, facts)),
    ];
    prop_oneof![
        5 => prop::collection::vec(said, 1..4).prop_map(Deed::Update),
        2 => (any::<Index>(), 0..3_usize).prop_map(|(row, category)| Deed::Sort(row, category)),
        1 => (0..2_usize, 0..4_usize).prop_map(|(side, to)| Deed::Correct(side, to)),
        1 => Just(Deed::Undo),
    ]
}

/// Why the check accepts a category on a purchase that nobody holds to one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Accepted {
    /// The history of the purchase, or of a purchase that is gone from its place, gives it.
    ByTheHistory,
    /// Only the exception for the open fault #614.
    ByTheOpenFault,
}

/// The bank and its owner, with what they and the agent said and did.
struct Once {
    world: World,
    categories: [i64; 3],
    /// The stored account that each of the bank's two accounts belongs to, as the owner said last.
    holders: [AccountId; 2],
    said: BTreeMap<String, Purchase>,
    /// How often each purchase got a new identifier.
    renamed: [usize; 4],
    /// The key that sorts.
    agent: Actor,
    /// The sortings that were not taken back, in order.
    calls: Vec<Call>,
    /// The account, amount and day of the purchase last seen on each transaction.
    last_on: BTreeMap<TransactionId, Place>,
    gone: Vec<Gone>,
    /// Each sorting: the transaction, the purchase and the category. One that is taken back is `None`.
    set_on: Vec<Option<(TransactionId, String, i64)>>,
    /// Each purchase that shows a category only by the exception for #614: the transaction and the category.
    excepted: BTreeMap<String, (TransactionId, i64)>,
    /// The categories that a purchase ever showed by that exception. None of them enters `had`, so no other purchase takes it from this one.
    by_the_fault: BTreeSet<(String, i64)>,
    /// How many sortings there were when the bank last withdrew each identifier.
    left: BTreeMap<String, usize>,
}

impl Once {
    fn new() -> Self {
        let mut world = World::new();
        world.act(Act::Connect {
            named: true,
            answers: [5, 5],
            again: false,
        });
        let path = &world.setup.path;
        let categories = ["Food", "Rent", "Fun"].map(|name| add_spending_category(path, name));
        let holders = world.banks[0].holders;
        let (_, key) = world
            .setup
            .owner(Operation::CreateKey, |journal| {
                journal.create_key("claude", KeyKind::Full, &[1; 32])
            })
            .unwrap();
        Self {
            world,
            categories,
            holders,
            said: BTreeMap::new(),
            renamed: [0; 4],
            agent: Actor::Agent(key),
            calls: Vec::new(),
            last_on: BTreeMap::new(),
            gone: Vec::new(),
            set_on: Vec::new(),
            excepted: BTreeMap::new(),
            by_the_fault: BTreeSet::new(),
            left: BTreeMap::new(),
        }
    }

    fn act(&mut self, deed: Deed) {
        self.world.minute += 1;
        self.remember();
        match deed {
            Deed::Update(words) => self.update(words),
            Deed::Sort(row, category) => {
                let names: Vec<String> = self.posted().map(|(name, _)| name.clone()).collect();
                if !names.is_empty() {
                    self.sort(row.get(&names), self.categories[category]);
                }
            }
            Deed::Undo => self.undo(),
            Deed::Correct(side, to) => {
                let to = self.world.accounts.get(to).copied();
                self.correct(side, to.filter(|to| *to != self.holders[side]));
            }
        }
    }

    /// Notes where each reported purchase is, and the category it shows, which the check accepted.
    fn remember(&mut self) {
        let held = self.held();
        let (holders, sortings) = (self.holders, self.set_on.len());
        let shown: Vec<(String, TransactionId, Option<i64>)> = self
            .said
            .iter()
            .filter(|(_, one)| one.reported)
            .filter_map(|(name, _)| {
                let row = held.get(name)?;
                Some((name.clone(), row.id, row.category))
            })
            .collect();
        for (name, row, category) in shown {
            let one = &self.said[&name];
            let why = category.and_then(|category| {
                if one.sorted.is_empty() {
                    return self.accepts(&name, row, category);
                }
                let by_the_fault = self.by_the_fault.contains(&(name.clone(), category));
                (!by_the_fault).then_some(Accepted::ByTheHistory)
            });
            let place = (holders[one.facts.side], one.facts.amount, one.facts.day);
            // The exception ends when the purchase shows another category, or is on another transaction.
            let excepted = self.excepted.get(&name);
            if excepted.is_some_and(|&of| Some(of) != category.map(|category| (row, category))) {
                self.excepted.remove(&name);
            }
            let followed = self.last_on.insert(row, place) == Some(place);
            let one = self.said.get_mut(&name).unwrap();
            one.on.entry(row).or_insert((sortings, followed));
            match (why, category) {
                (Some(Accepted::ByTheHistory), Some(category)) => {
                    one.had.insert(category);
                }
                (Some(Accepted::ByTheOpenFault), Some(category)) => {
                    self.excepted.insert(name.clone(), (row, category));
                    self.by_the_fault.insert((name, category));
                }
                _ => {}
            }
        }
    }

    /// Why the check accepts `category` on the purchase `name`, on the transaction `row`, when nobody holds it to one.
    fn accepts(&self, name: &str, row: TransactionId, category: i64) -> Option<Accepted> {
        let one = &self.said[name];
        let account = self.holders[one.facts.side];
        let of_the_place = self.gone.iter().any(|gone| {
            (gone.account == account || self.holders[gone.side] == account)
                && (gone.amount, gone.day) == (one.facts.amount, one.facts.day)
                && gone.had.contains(&category)
        });
        if one.had.contains(&category) || of_the_place {
            return Some(Accepted::ByTheHistory);
        }
        self.open_fault_614(name, row, category)
            .then_some(Accepted::ByTheOpenFault)
    }

    /// The owner says that the bank's account `side` belongs to the stored account `to`, or to a new one. It is refused only when the other account of the bank belongs to `to`: the two are two at the bank (ADR-0006 decision 14).
    fn correct(&mut self, side: usize, to: Option<AccountId>) {
        let from = self.holders[side];
        let (connection, name) = (self.world.banks[0].id, feed(0, side));
        let setup = &self.world.setup;
        let given = setup.owner(Operation::CorrectAccount, move |journal| {
            journal.correct_account(connection, &name, from, to)
        });
        if to == Some(self.holders[1 - side]) {
            let refused = matches!(given, Err(StorageError::AccountReportedAlready));
            assert!(refused, "one account for both of the bank: {given:?}");
            return;
        }
        let account = given.unwrap().1.account;
        let accounts = &mut self.world.accounts;
        if let Some(to) = to {
            assert_eq!(account, to, "the account that the owner named");
        } else if accounts.contains(&account) {
            // It stays where it is an account of its own already. Two fixed tests hold when it stays and when it leaves.
            assert_eq!(account, from, "a new account");
        } else {
            accounts.push(account);
        }
        self.holders[side] = account;
    }

    /// Notes that the purchase `facts` with the categories `had` is gone as it was.
    fn lose(&mut self, facts: Facts, had: BTreeSet<i64>) {
        self.gone.push(Gone {
            account: self.holders[facts.side],
            side: facts.side,
            amount: facts.amount,
            day: facts.day,
            had,
        });
    }

    /// Sends one update, which says one thing of each purchase.
    fn update(&mut self, words: Vec<Said>) {
        let (mut sent, mut withdrawn) = (Vec::new(), Vec::new());
        let mut arrived = Vec::new();
        let mut spoken = BTreeSet::new();
        for word in words {
            let (Said::Report(at, _) | Said::Withdraw(at) | Said::Both(at, _) | Said::Post(at, _)) =
                word;
            if !spoken.insert(at) {
                continue;
            }
            let known = format!("{at}-{}", self.renamed[at]);
            match word {
                Said::Report(_, facts) => {
                    sent.push(facts.sent(&known, None));
                    arrived.push((known, facts));
                }
                Said::Withdraw(_) => withdrawn.push(known),
                Said::Both(_, facts) => {
                    sent.push(facts.sent(&known, None));
                    // It is gone in the account the update says, too (ADR-0006 decision 6).
                    let had = self.said.get(&known).map(|one| one.had.clone());
                    self.lose(facts, had.unwrap_or_default());
                    // It is the last the bank said of the purchase on its transaction.
                    let reported = self.said.get(&known).is_some_and(|one| one.reported);
                    if let Some(row) = self.held().get(&known).filter(|_| reported) {
                        let place = (self.holders[facts.side], facts.amount, facts.day);
                        self.last_on.insert(row.id, place);
                    }
                    withdrawn.push(known);
                }
                Said::Post(_, facts) => {
                    let facts = Facts {
                        pending: false,
                        ..facts
                    };
                    self.renamed[at] += 1;
                    let next = format!("{at}-{}", self.renamed[at]);
                    // The bank names the earlier identifier only when it was a pending purchase.
                    let pending = |one: &Purchase| one.facts.pending;
                    let replaced = self.said.get(&known).is_some_and(pending);
                    let replaced = replaced.then(|| known.clone());
                    sent.push(facts.sent(&next, replaced.as_deref()));
                    withdrawn.push(known);
                    arrived.push((next, facts));
                }
            }
        }
        for name in &withdrawn {
            // A purchase that is gone already does not leave again.
            if self.said.get(name).is_some_and(|one| one.reported) || !self.left.contains_key(name)
            {
                self.left.insert(name.clone(), self.set_on.len());
            }
            if let Some(purchase) = self.said.get_mut(name) {
                let was = purchase
                    .reported
                    .then(|| (purchase.facts, purchase.had.clone()));
                purchase.reported = false;
                purchase.sorted.clear();
                if let Some((facts, had)) = was {
                    self.lose(facts, had);
                }
            }
        }
        for (name, facts) in arrived {
            // A posted purchase that the bank names in the place of a pending one may take over its category (ADR-0006 decision 10).
            let replaced = sent
                .iter()
                .find(|one| one.transaction_id == name)
                .and_then(|one| one.pending_transaction_id.as_ref());
            let replaced = replaced.and_then(|earlier| self.said.get(earlier));
            let mut had = replaced.map(|one| one.had.clone()).unwrap_or_default();
            let (mut on, mut sorted) = (BTreeMap::new(), Vec::new());
            if let Some(one) = self.said.remove(&name) {
                had.extend(one.had);
                on = one.on;
                sorted = one.sorted;
            }
            let reported = true;
            let one = Purchase {
                facts,
                reported,
                had,
                on,
                sorted,
            };
            self.said.insert(name, one);
        }
        let withdrawn: Vec<&str> = withdrawn.iter().map(String::as_str).collect();
        let changes = update(sent, vec![], &withdrawn, &format!("c{}", self.world.minute));
        let (setup, bank) = (&self.world.setup, &self.world.banks[0]);
        let from = connection(&setup.path, bank.id).cursor;
        let at = now(self.world.minute);
        setup
            .database
            .apply_changes(bank.id, bank.item.clone(), from, changes, at)
            .blocking_recv()
            .unwrap()
            .unwrap();
    }

    /// The purchases that the bank reports as posted, each with its identifier.
    fn posted(&self) -> impl Iterator<Item = (&String, &Purchase)> {
        let said = self.said.iter();
        said.filter(|(_, purchase)| purchase.reported && !purchase.facts.pending)
    }

    /// The agent gives the purchase `name` its first category, or changes the one it has.
    fn sort(&mut self, name: &str, category: i64) {
        let row = &self.held()[name];
        let (transaction, before) = (row.id, row.category);
        let to = CategoryId(category);
        let setup = &self.world.setup;
        let (batch, ()) = match before.map(CategoryId) {
            None => setup.by(self.agent, Operation::Classify, move |journal| {
                journal.classify(transaction, to, None).map(|_| ())
            }),
            Some(from) => setup.by(self.agent, Operation::Correct, move |journal| {
                let changed = journal.correct_transaction(transaction, from, to);
                changed.map(|_| ())
            }),
        }
        .unwrap();
        let sortings = self.set_on.len();
        self.set_on
            .push(Some((transaction, name.to_owned(), category)));
        // A category of its own ends the exception for this purchase.
        self.excepted.remove(name);
        // The same category again changes nothing and has no batch to take back.
        let one = self.said.get_mut(name).unwrap();
        one.had.insert(category);
        if one.sorted.is_empty() {
            one.sorted.push((None, before));
        }
        if let Some(batch) = batch {
            one.sorted.push((Some(batch), Some(category)));
            self.calls.push(Call {
                batch,
                transaction,
                category,
                first: before.is_none(),
                before: sortings,
            });
        }
    }

    /// The agent takes the last sorting back. Each purchase that it sorted by that batch shows the category from before. So does a purchase that took the transaction of the batch over afterwards with the same account, amount and day: what the agent set there before. Any other purchase on that transaction is no longer held to what it showed.
    fn undo(&mut self) {
        let Some(call) = self.calls.pop() else {
            return;
        };
        let held = self.held();
        let batch = call.batch;
        // What is taken back excepts nothing any more.
        self.set_on[call.before] = None;
        self.excepted.retain(|_, (row, _)| *row != call.transaction);
        let setup = &self.world.setup;
        setup
            .by(self.agent, Operation::Undo, move |journal| {
                journal.undo(batch).map(|_| ())
            })
            .unwrap();
        // What the transaction had before, as far as the sortings say it.
        let mut earlier = self.calls.iter().rev();
        let earlier = earlier.find(|one| one.transaction == call.transaction);
        let from_before = if call.first {
            Some(None)
        } else {
            earlier.map(|one| Some(one.category))
        };
        for (name, one) in &mut self.said {
            if one.sorted.last().is_some_and(|(by, _)| *by == Some(batch)) {
                one.sorted.pop();
            } else if held.get(name).is_some_and(|row| row.id == call.transaction) {
                one.sorted.clear();
                let on = one.on.get(&call.transaction);
                let took_over =
                    on.is_some_and(|&(since, followed)| since > call.before && followed);
                if let Some(category) = from_before.filter(|_| took_over) {
                    one.sorted.push((None, category));
                }
            }
        }
    }

    /// The stored transaction that the bank reports under each identifier.
    fn held(&self) -> BTreeMap<String, StoredTransaction> {
        let path = &self.world.setup.path;
        let stored = transactions(path).into_iter().map(|row| (row.id, row));
        let stored: HashMap<TransactionId, StoredTransaction> = stored.collect();
        // Only the links of the bank: a file import links its transactions too.
        let raw = self.world.setup.raw();
        let mut live = raw
            .prepare(
                "SELECT source_identifier, transaction_id FROM transaction_links
                 WHERE provider_connection_id IS NOT NULL AND removed_at IS NULL ORDER BY id",
            )
            .unwrap();
        live.query_map([], |row| Ok((row.get(0)?, TransactionId(row.get(1)?))))
            .unwrap()
            .map(|link| {
                let (identifier, transaction): (String, TransactionId) = link.unwrap();
                (identifier, stored[&transaction].clone())
            })
            .collect()
    }

    /// The one exception of the check, for the open fault #614, which shows a wrong category and leaves every count and total right: a purchase that comes back shows the category that was set on `transaction`, its own again, for another purchase after the bank last withdrew `name`. The category stays on the transaction, so the same purchase may show it there again after another withdrawal.
    fn open_fault_614(&self, name: &str, transaction: TransactionId, category: i64) -> bool {
        if self.excepted.get(name) == Some(&(transaction, category)) {
            return true;
        }
        let Some(&since) = self.left.get(name) else {
            return false;
        };
        let mut meanwhile = self.set_on[since..].iter().flatten();
        meanwhile.any(|(on, by, set)| (*on, *set) == (transaction, category) && by != name)
    }

    /// Compares what is counted, and the lines of the overview, with what the bank, the owner and the agent said last.
    fn check(&self) -> Result<(), TestCaseError> {
        let setup = &self.world.setup;
        let holders = self.holders;
        let mut expected: Vec<(i64, i64, &str)> = self
            .posted()
            .map(|(_, one)| (holders[one.facts.side].0, one.facts.amount, one.facts.day))
            .collect();
        expected.sort_unstable();
        let stored = transactions(&setup.path);
        let mut counted: Vec<(i64, i64, &str)> = stored
            .iter()
            .filter(|row| row.counted)
            .map(|row| (row.account.0, row.amount, row.posted_date.as_str()))
            .collect();
        counted.sort_unstable();
        prop_assert_eq!(&counted, &expected, "account, amount and day");

        let held = self.held();
        for (name, one) in self.said.iter().filter(|(_, one)| one.reported) {
            let row = held.get(name);
            let row = row.map(|row| (row.account.0, row.amount, row.posted_date.as_str()));
            let facts = (holders[one.facts.side].0, one.facts.amount, one.facts.day);
            prop_assert_eq!(row, Some(facts), "{}", name);
        }
        for (name, one) in self.said.iter().filter(|(_, one)| one.reported) {
            let shown = held[name].category;
            if let Some((_, last)) = one.sorted.last() {
                prop_assert_eq!(shown, *last, "the category set last on {}", name);
                continue;
            }
            let Some(category) = shown else { continue };
            prop_assert!(
                self.accepts(name, held[name].id, category).is_some(),
                "a category from nowhere on {}: {}",
                name,
                category
            );
        }
        let totals = setup
            .database
            .read(|reader| reader.overview(day("2026-12-01"), day("2026-12-02")))
            .blocking_recv()
            .unwrap()
            .unwrap();
        let spent = totals.spending.iter().map(|one| one.total.count());
        let shown = spent.sum::<i64>() + totals.uncategorized.total.count();
        let all: i64 = expected.iter().map(|(_, amount, _)| amount).sum();
        prop_assert_eq!(shown, all, "the total of the overview");
        let pending = self.said.values();
        let pending = pending.filter(|one| one.reported && one.facts.pending);
        let pending: Vec<i64> = pending.map(|one| one.facts.amount).collect();
        prop_assert_eq!(
            (totals.pending.total.count(), totals.pending.count),
            (pending.iter().sum(), u64::try_from(pending.len()).unwrap()),
            "the pending line"
        );
        Ok(())
    }
}

impl Facts {
    /// The purchase as the bank sends it under `name`, in the place of the identifier `replaced`.
    fn sent(self, name: &str, replaced: Option<&str>) -> Transaction {
        Transaction {
            account_id: feed(0, self.side),
            date: day(self.day),
            pending: self.pending,
            pending_transaction_id: replaced.map(str::to_owned),
            ..from_first_feed(name, self.amount)
        }
    }
}

proptest! {
    #![proptest_config(crate::proptest_cases::config(48))]

    #[test]
    fn a_bank_connected_once_counts_exactly_what_it_said_last(
        deeds in prop::collection::vec(deed(), 4..16),
    ) {
        let mut once = Once::new();
        for deed in deeds {
            once.act(deed);
            once.check()?;
        }
    }
}

/// A posted purchase in one of the bank's accounts.
fn bought(side: usize, amount: i64, day: &'static str) -> Facts {
    Facts {
        side,
        amount,
        day,
        pending: false,
    }
}

/// The bank reports `first`, which the agent sorts, and says `then`. Returns whether the purchase `0-0`, which nobody sorted, has the category of `first` after that.
fn takes_the_category(first: Said, then: [Said; 2]) -> bool {
    let mut once = Once::new();
    once.act(Deed::Update(vec![first]));
    once.sort("1-0", once.categories[0]);
    for said in then {
        once.act(Deed::Update(vec![said]));
        once.check().unwrap();
    }
    once.held()["0-0"].category == Some(once.categories[0])
}

/// The withdrawal decides over what the same update sends (ADR-0006 decision 6): the purchase is gone as it was, and an equal one with a new identifier takes its place and its category.
#[test]
fn a_known_purchase_that_an_update_sends_and_withdraws_is_gone_as_it_was() {
    let was = bought(0, 500, "2026-12-01");
    let changed = Said::Both(1, bought(0, 500, "2026-12-02"));
    let first = Said::Report(1, was);
    assert!(takes_the_category(first, [changed, Said::Report(0, was)]));
}

/// The other account of the bank did not send the purchase before, so it is stored there as withdrawn (ADR-0006 decision 6), and an equal one with a new identifier takes its place and its category.
#[test]
fn a_purchase_that_an_update_sends_in_the_other_account_and_withdraws_is_gone_there() {
    let there = bought(0, 500, "2026-12-01");
    let first = Said::Report(1, bought(1, 600, "2026-12-01"));
    let then = [Said::Both(1, there), Said::Report(0, there)];
    assert!(takes_the_category(first, then));
}

/// A purchase that comes back is matched like a new one when another one has its place (ADR-0006 decision 6): it takes the place of an equal purchase that is gone, and its category.
#[test]
fn a_purchase_whose_place_is_taken_comes_back_in_the_place_of_an_equal_one_that_is_gone() {
    let facts = bought(0, 500, "2026-12-01");
    let mut once = Once::new();
    let both = vec![Said::Report(0, facts), Said::Report(1, facts)];
    once.act(Deed::Update(both));
    once.act(Deed::Update(vec![Said::Withdraw(0)]));
    once.act(Deed::Update(vec![Said::Report(2, facts)]));
    once.sort("1-0", once.categories[0]);
    once.act(Deed::Update(vec![
        Said::Withdraw(1),
        Said::Report(0, facts),
    ]));
    once.check().unwrap();
    assert_eq!(once.held()["0-0"].category, Some(once.categories[0]));
}

/// A purchase that comes back unchanged beside an equal one that has its place is a second purchase, which the engine sees for the first time (ADR-0006 decision 14): the category stays with the other one.
#[test]
fn a_sorted_purchase_that_comes_back_beside_an_equal_one_in_its_place_has_no_category() {
    let facts = bought(0, 500, "2026-12-01");
    let mut once = Once::new();
    once.act(Deed::Update(vec![Said::Report(0, facts)]));
    once.act(Deed::Update(vec![Said::Withdraw(0)]));
    once.act(Deed::Update(vec![Said::Report(1, facts)]));
    once.sort("1-0", once.categories[0]);
    once.act(Deed::Update(vec![
        Said::Withdraw(1),
        Said::Report(0, facts),
    ]));
    once.act(Deed::Update(vec![Said::Report(1, facts)]));
    once.check().unwrap();
    let held = once.held();
    let categories = ["0-0", "1-0"].map(|name| held[name].category);
    assert_eq!(categories, [Some(once.categories[0]), None]);
}

/// The transaction that the two shared is the one of the other purchase, so the one that the update sends in the other account and withdraws is stored there on its own, without a category (ADR-0006 decision 6). An equal purchase takes that place.
#[test]
fn a_purchase_whose_place_is_taken_is_gone_in_the_other_account_without_a_category() {
    let (here, there) = (bought(0, 500, "2026-12-01"), bought(1, 500, "2026-12-01"));
    let mut once = Once::new();
    once.act(Deed::Update(vec![Said::Report(0, here)]));
    once.sort("0-0", once.categories[0]);
    let second = vec![Said::Withdraw(0), Said::Report(1, here)];
    once.act(Deed::Update(second));
    let back = vec![Said::Both(1, there), Said::Report(0, here)];
    once.act(Deed::Update(back));
    let account = once.holders[1];
    let mut stored = transactions(&once.world.setup.path).into_iter();
    let gone = stored.find(|row| row.account == account).unwrap();
    assert_eq!((gone.counted, gone.category), (false, None));
    once.act(Deed::Update(vec![Said::Report(2, there)]));
    once.check().unwrap();
    let held = once.held();
    assert_eq!(held["2-0"].id, gone.id, "it takes the place");
    let categories = ["0-0", "2-0"].map(|name| held[name].category);
    assert_eq!(categories, [Some(once.categories[0]), None]);
}

/// Nothing else has the place of a purchase that comes back, so its own report is live again (ADR-0006 decision 6), with its own category, also when an equal purchase with another category is gone.
#[test]
fn a_purchase_that_comes_back_to_its_own_place_has_its_own_category() {
    let facts = bought(0, 500, "2026-12-01");
    let mut once = Once::new();
    let both = vec![Said::Report(0, facts), Said::Report(1, facts)];
    once.act(Deed::Update(both));
    once.sort("0-0", once.categories[0]);
    once.sort("1-0", once.categories[1]);
    let place = once.held()["1-0"].id;
    let gone = vec![Said::Withdraw(0), Said::Withdraw(1)];
    once.act(Deed::Update(gone));
    once.act(Deed::Update(vec![Said::Report(1, facts)]));
    once.check().unwrap();
    let back = &once.held()["1-0"];
    assert_eq!((back.id, back.category), (place, Some(once.categories[1])));
}

/// A file reports the purchase too, so the transaction keeps the facts of the file when the bank changes the amount. The purchase of the bank moves to a transaction of its own and takes its category along (ADR-0006 decision 14).
#[test]
fn a_purchase_that_moves_to_another_transaction_takes_its_category_along() {
    let mut once = Once::new();
    let bought = |amount| Said::Report(1, bought(0, amount, "2026-12-01"));
    once.act(Deed::Update(vec![bought(500)]));
    once.sort("1-0", once.categories[0]);
    once.world.import(0, vec![500]);
    let food = Some(once.categories[0]);
    assert_eq!(counted_categories(&once.world.setup), [(500, food)]);
    once.act(Deed::Update(vec![bought(600)]));
    let categories = counted_categories(&once.world.setup);
    assert_eq!(categories, [(500, food), (600, food)]);
}

/// The category of a pending purchase fills the posted one that replaces it only when that has none (ADR-0006 decision 10). Here the posted one takes the place of an equal purchase that is gone, so it has the category of that one, if there is one.
#[test]
fn a_posted_purchase_has_the_category_of_its_place_before_that_of_the_pending_one() {
    let was = bought(0, 500, "2026-12-01");
    let pending = Facts {
        pending: true,
        ..was
    };
    for sorted in [false, true] {
        let mut once = Once::new();
        once.act(Deed::Update(vec![Said::Report(0, was)]));
        once.act(Deed::Update(vec![Said::Report(1, was)]));
        once.sort("1-0", once.categories[0]);
        if sorted {
            once.sort("0-0", once.categories[1]);
        }
        once.act(Deed::Update(vec![Said::Report(1, pending)]));
        once.act(Deed::Update(vec![Said::Withdraw(0), Said::Post(1, was)]));
        once.check().unwrap();
        let expected = once.categories[usize::from(sorted)];
        assert_eq!(once.held()["1-1"].category, Some(expected));
    }
}

/// No other account ever reported a purchase in the one it belongs to, so it is one of its own already: a new one is no other, and nothing is closed or moved.
#[test]
fn a_bank_account_stays_in_the_one_where_nothing_else_reported_when_a_new_one_is_asked_for() {
    let mut once = Once::new();
    let before = once.holders;
    let both = [0, 1].map(|side| Said::Report(side, bought(side, 500, "2026-12-01")));
    once.act(Deed::Update(both.into()));
    for side in [0, 1] {
        once.correct(side, None);
        once.check().unwrap();
    }
    assert_eq!(once.holders, before);
    assert!(
        before
            .iter()
            .all(|account| !account_closed(&once.world.setup.path, *account))
    );
}

/// Both accounts of the bank belonged to one stored account, one after the other, and each reported a purchase in it. So when the owner says that the one it belongs to now is a new one, it leaves.
#[test]
fn a_bank_account_leaves_the_one_that_the_other_reported_in_for_a_new_one() {
    let mut once = Once::new();
    let [first, second] = once.holders;
    for side in [1, 0] {
        let sent = Said::Report(1, bought(side, 500, "2026-12-01"));
        once.act(Deed::Update(vec![sent]));
    }
    once.correct(0, None);
    once.correct(1, Some(first));
    let sent = Said::Report(2, bought(1, 600, "2026-12-01"));
    once.act(Deed::Update(vec![sent]));
    once.correct(1, Some(second));
    once.correct(0, Some(first));
    once.check().unwrap();
    once.correct(0, None);
    assert!(![first, second].contains(&once.holders[0]), "a new one");
    once.check().unwrap();
}

/// The message of the check after `fault` in the database of two equal purchases.
fn found(fault: &str) -> String {
    let facts = bought(0, 500, "2026-12-01");
    let mut once = Once::new();
    let both = vec![Said::Report(0, facts), Said::Report(1, facts)];
    once.act(Deed::Update(both));
    once.sort("0-0", once.categories[0]);
    once.check().unwrap();
    assert_eq!(once.world.setup.raw().execute(fault, []).unwrap(), 1);
    once.check().unwrap_err().to_string()
}

#[test]
fn a_purchase_that_is_not_counted_is_found() {
    let why = found("UPDATE transaction_links SET removed_at = 1 WHERE source_identifier = '1-0'");
    assert!(why.contains("account, amount and day"), "{why}");
}

#[test]
fn a_category_that_is_replaced_is_found() {
    let why = found(
        "UPDATE transactions SET category_id = (SELECT id FROM categories WHERE name = 'Rent')
         WHERE id = 1",
    );
    assert!(why.contains("the category set last"), "{why}");
}

/// A category that no purchase of the history had.
#[test]
fn a_category_from_nowhere_is_found() {
    let why = found(
        "UPDATE transactions SET category_id = (SELECT id FROM categories WHERE name = 'Fun'),
             category_set_by_batch_id = (SELECT category_set_by_batch_id FROM transactions WHERE id = 1)
         WHERE id = 2",
    );
    assert!(why.contains("a category from nowhere"), "{why}");
}

#[test]
fn an_undo_gives_the_category_from_before() {
    let mut once = Once::new();
    let facts = bought(0, 500, "2026-12-01");
    once.act(Deed::Update(vec![Said::Report(0, facts)]));
    let [food, rent, _] = once.categories;
    once.sort("0-0", food);
    once.sort("0-0", rent);
    for before in [Some(food), None] {
        once.act(Deed::Undo);
        once.check().unwrap();
        assert_eq!(once.held()["0-0"].category, before);
    }
}

#[test]
fn a_purchase_with_another_amount_is_found() {
    let why = found("UPDATE transactions SET amount = 501 WHERE id = 1");
    assert!(why.contains("account, amount and day"), "{why}");
}

/// The other account of the bank withdrew all that it reported in the stored account. A withdrawn report counts too: the bank account leaves for a new one.
#[test]
fn a_bank_account_leaves_the_one_where_the_other_withdrew_all_it_reported_for_a_new_one() {
    let mut once = Once::new();
    let [first, second] = once.holders;
    for side in [1, 0] {
        let sent = Said::Report(1, bought(side, 500, "2026-12-01"));
        once.act(Deed::Update(vec![sent]));
    }
    once.correct(0, None);
    once.correct(1, Some(first));
    let sent = Said::Report(2, bought(1, 600, "2026-12-01"));
    once.act(Deed::Update(vec![sent]));
    once.correct(1, Some(second));
    once.correct(0, Some(first));
    let gone = vec![Said::Withdraw(1), Said::Withdraw(2)];
    once.act(Deed::Update(gone));
    once.check().unwrap();
    once.correct(0, None);
    assert!(![first, second].contains(&once.holders[0]), "a new one");
    once.check().unwrap();
}

/// The exception for #614 allows only the category that was set on the purchase that held the transaction meanwhile: not one that was set on another transaction, not one that nobody set, and nothing on a purchase that did not come back.
#[test]
fn the_exception_for_a_purchase_that_came_back_allows_only_the_category_of_its_transaction() {
    let at = |side| bought(side, 500, "2026-12-01");
    let mut once = Once::new();
    let [food, rent, _] = once.categories;
    once.act(Deed::Update(vec![Said::Report(2, at(1))]));
    once.act(Deed::Update(vec![
        Said::Report(0, at(1)),
        Said::Withdraw(2),
    ]));
    once.sort("0-0", food);
    let other = bought(0, 600, "2026-12-02");
    once.act(Deed::Update(vec![Said::Report(3, other)]));
    once.sort("3-0", rent);
    let unsorted = bought(0, 700, "2026-12-02");
    once.act(Deed::Update(vec![Said::Report(1, unsorted)]));
    let back = vec![Said::Withdraw(0), Said::Report(2, at(0))];
    once.act(Deed::Update(back));
    once.check().unwrap();
    let row = once.held()["2-0"].id;
    for category in ["Rent", "Fun"] {
        set_category(&once, row, category);
        let why = once.check().unwrap_err().to_string();
        assert!(why.contains("a category from nowhere"), "{category}: {why}");
        set_category(&once, row, "Food");
        once.check().unwrap();
    }
    let never_gone = once.held()["1-0"].id;
    set_category(&once, never_gone, "Food");
    let why = once.check().unwrap_err().to_string();
    assert!(why.contains("a category from nowhere on 1-0"), "{why}");
}

/// The message of the check after `fault`, a change of the row of `2-0`, which took a sorted transaction over, once the last sorting is taken back.
fn found_after_undo(fault: &str) -> String {
    let bought = |amount| bought(0, amount, "2026-12-01");
    let mut once = Once::new();
    let [food, rent, _] = once.categories;
    once.act(Deed::Update(vec![Said::Report(0, bought(500))]));
    once.sort("0-0", rent);
    once.sort("0-0", food);
    once.act(Deed::Update(vec![Said::Both(0, bought(500))]));
    once.act(Deed::Update(vec![Said::Report(2, bought(500))]));
    once.act(Deed::Update(vec![Said::Report(2, bought(600))]));
    once.act(Deed::Undo);
    once.check().unwrap();
    let row = &once.held()["2-0"];
    assert_eq!(row.category, Some(rent));
    let fault = format!("UPDATE transactions SET {fault} WHERE id = {}", row.id.0);
    assert_eq!(once.world.setup.raw().execute(&fault, []).unwrap(), 1);
    once.check().unwrap_err().to_string()
}

/// A purchase that took a sorted transaction over shows what the agent set there before once the last sorting is taken back: not the category taken back, not none, and not another one.
#[test]
fn an_undo_is_checked_on_the_purchase_that_took_the_transaction_over() {
    for fault in [
        "category_id = (SELECT id FROM categories WHERE name = 'Food')",
        "category_id = NULL, category_set_by_batch_id = NULL",
        "category_id = (SELECT id FROM categories WHERE name = 'Fun')",
    ] {
        let why = found_after_undo(fault);
        assert!(why.contains("the category set last"), "{fault}: {why}");
    }
}

/// Histories that random runs found: updates, then the sorting of one purchase, then updates. In each, a purchase comes back and shows the category set on the one that held its transaction meanwhile (issue #614).
#[test]
fn the_histories_in_which_a_purchase_came_back_with_another_category_stay_checked() {
    use Said::{Both, Post, Report, Withdraw};
    let (a, b) = (bought(0, 500, "2026-12-01"), bought(1, 500, "2026-12-01"));
    let later = bought(0, 500, "2026-12-02");
    let more = bought(0, 600, "2026-12-01");
    let pending = Facts { pending: true, ..a };
    let histories = [
        (
            vec![vec![Report(2, b)], vec![Report(0, b), Withdraw(2)]],
            "0-0",
            vec![vec![Withdraw(0), Report(2, a)]],
        ),
        (
            vec![vec![Both(0, a)], vec![Post(1, a)]],
            "1-1",
            vec![vec![Withdraw(1), Report(0, more)]],
        ),
        (
            vec![vec![Both(1, a)], vec![Report(2, a)]],
            "2-0",
            vec![vec![Post(2, a), Report(1, b)]],
        ),
        (
            vec![vec![Both(2, a)], vec![Report(3, a)]],
            "3-0",
            vec![vec![Withdraw(3)], vec![Report(2, b)]],
        ),
        (
            vec![
                vec![Both(0, a)],
                vec![Report(3, a)],
                vec![Report(1, pending)],
            ],
            "3-0",
            vec![vec![Withdraw(3), Report(0, b)]],
        ),
        (
            vec![vec![Both(1, a)], vec![Report(2, a)]],
            "2-0",
            vec![vec![Report(2, a)], vec![Report(1, b), Post(2, a)]],
        ),
        (
            vec![vec![Both(1, b)], vec![Report(2, b)]],
            "2-0",
            vec![vec![Withdraw(1)], vec![Withdraw(2), Report(1, a)]],
        ),
        (
            vec![vec![Both(2, a)], vec![Report(1, a)]],
            "1-0",
            vec![vec![Post(1, later)], vec![Both(2, a)], vec![Report(2, b)]],
        ),
    ];
    for (before, sorted, after) in histories {
        let mut once = Once::new();
        for words in before {
            once.act(Deed::Update(words));
            once.check().unwrap();
        }
        once.sort(sorted, once.categories[0]);
        for words in after {
            once.act(Deed::Update(words));
            once.check().unwrap();
        }
    }
}

/// Two purchases, the second in the place of the first, with the categories that are set on it one after the other, and the first back: it shows the last of them, by the exception for #614.
fn came_back(set: &[usize]) -> (Once, TransactionId) {
    let at = |side| bought(side, 500, "2026-12-01");
    let mut once = Once::new();
    once.act(Deed::Update(vec![Said::Report(2, at(1))]));
    once.act(Deed::Update(vec![
        Said::Report(0, at(1)),
        Said::Withdraw(2),
    ]));
    for category in set {
        once.sort("0-0", once.categories[*category]);
    }
    let back = vec![Said::Withdraw(0), Said::Report(2, at(0))];
    once.act(Deed::Update(back));
    once.check().unwrap();
    let row = once.held()["2-0"].id;
    let last = once.categories[set[set.len() - 1]];
    assert_eq!(
        once.accepts("2-0", row, last),
        Some(Accepted::ByTheOpenFault)
    );
    (once, row)
}

/// The bank withdraws `2-0` and sends it again.
fn withdraw_and_send_again(once: &mut Once) {
    once.act(Deed::Update(vec![Said::Withdraw(2)]));
    let again = bought(0, 500, "2026-12-01");
    once.act(Deed::Update(vec![Said::Report(2, again)]));
    once.check().unwrap();
}

/// The check is red once `2-0` shows the category `name`.
fn assert_red(once: &Once, row: TransactionId, name: &str) {
    set_category(once, row, name);
    let why = once.check().unwrap_err().to_string();
    assert!(why.contains("a category from nowhere"), "{name}: {why}");
}

/// The wrong category stays on the transaction, so the same purchase shows it again after another withdrawal. No other category does, nobody else inherits it, and it is excepted on no other transaction.
#[test]
fn the_exception_is_one_category_of_one_purchase_on_one_transaction() {
    let (mut once, row) = came_back(&[0]);
    let food = once.categories[0];
    withdraw_and_send_again(&mut once);
    once.act(Deed::Update(vec![Said::Withdraw(2)]));
    assert!(!once.said["2-0"].had.contains(&food));
    assert!(
        once.gone
            .iter()
            .all(|gone| gone.side == 1 || !gone.had.contains(&food))
    );
    let elsewhere = TransactionId(row.0 + 1);
    once.act(Deed::Update(vec![Said::Report(
        2,
        bought(0, 500, "2026-12-01"),
    )]));
    assert_eq!(once.accepts("2-0", elsewhere, food), None);
    assert_red(&once, row, "Rent");
}

/// A category of its own ends the exception: from then on the purchase shows only that one.
#[test]
fn the_exception_ends_when_the_purchase_gets_a_category_of_its_own() {
    let (mut once, row) = came_back(&[0]);
    once.sort("2-0", once.categories[1]);
    withdraw_and_send_again(&mut once);
    assert_red(&once, row, "Food");
}

/// An undo that brings another category to the transaction ends the exception.
#[test]
fn the_exception_ends_when_an_undo_brings_another_category_to_the_transaction() {
    let (mut once, row) = came_back(&[1, 0]);
    once.act(Deed::Undo);
    once.check().unwrap();
    assert_eq!(once.held()["2-0"].category, Some(once.categories[1]));
    assert_red(&once, row, "Food");
}

/// Writes the category `name` on `transaction`, as a fault of the program would.
fn set_category(once: &Once, transaction: TransactionId, name: &str) {
    let fault = "UPDATE transactions SET category_id = (SELECT id FROM categories WHERE name = ?1),
             category_set_by_batch_id = (SELECT max(id) FROM batches)
         WHERE id = ?2";
    let raw = once.world.setup.raw();
    let changed = raw.execute(fault, rusqlite::params![name, transaction.0]);
    assert_eq!(changed.unwrap(), 1);
}

/// The sorted purchase moves to the other account before the bank replaces it, and the one that takes its transaction over moves back. Taking the last sorting back gives what was set there before.
#[test]
fn an_undo_after_a_move_and_a_new_identifier_gives_the_category_from_before() {
    let at = |side| bought(side, 500, "2026-12-01");
    let mut once = Once::new();
    let [food, rent, _] = once.categories;
    once.act(Deed::Update(vec![Said::Report(3, at(0))]));
    once.sort("3-0", rent);
    once.sort("3-0", food);
    for said in [
        Said::Report(3, at(1)),
        Said::Post(3, at(1)),
        Said::Report(3, at(0)),
    ] {
        once.act(Deed::Update(vec![said]));
        once.check().unwrap();
    }
    once.act(Deed::Undo);
    once.check().unwrap();
    assert_eq!(once.held()["3-1"].category, Some(rent));
}

/// The sorted purchase moves or changes its amount, and a new one arrives with the facts it had when it was sorted. That one did not take the transaction over with the facts it had right before, so a category that is taken back is not expected on it, and showing one is red.
#[test]
fn a_purchase_with_the_facts_of_the_time_of_the_sorting_is_not_held_to_an_undo() {
    for moved in [bought(1, 500, "2026-12-01"), bought(0, 600, "2026-12-01")] {
        let old = bought(0, 500, "2026-12-01");
        let mut once = Once::new();
        let [food, rent, _] = once.categories;
        once.act(Deed::Update(vec![Said::Report(3, old)]));
        once.sort("3-0", rent);
        once.sort("3-0", food);
        once.act(Deed::Update(vec![Said::Report(3, moved)]));
        once.act(Deed::Update(vec![Said::Withdraw(3), Said::Report(1, old)]));
        once.act(Deed::Undo);
        once.check().unwrap();
        let row = once.held()["1-0"].id;
        let fault = "UPDATE transactions SET category_id = ?1,
                 category_set_by_batch_id = (SELECT max(id) FROM batches)
             WHERE id = ?2";
        let raw = once.world.setup.raw();
        assert_eq!(
            raw.execute(fault, rusqlite::params![rent, row.0]).unwrap(),
            1
        );
        let why = once.check().unwrap_err().to_string();
        assert!(why.contains("a category from nowhere"), "{why}");
    }
}

/// The bank sends the sorted purchase in the other account and withdraws it in the same update. That is the last it said of it, so a new one with those facts takes the transaction over, and taking the last sorting back gives what was set there before.
#[test]
fn an_undo_after_a_purchase_was_sent_and_withdrawn_in_another_account_gives_the_category_from_before()
 {
    let at = |side, amount| bought(side, amount, "2026-12-01");
    let mut once = Once::new();
    let [food, rent, _] = once.categories;
    once.act(Deed::Update(vec![Said::Report(0, at(1, 500))]));
    once.sort("0-0", rent);
    once.sort("0-0", food);
    let updates = [
        Said::Both(0, at(0, 500)),
        Said::Report(2, at(0, 500)),
        Said::Report(2, at(0, 600)),
    ];
    for said in updates {
        once.act(Deed::Update(vec![said]));
        once.check().unwrap();
    }
    once.act(Deed::Undo);
    once.check().unwrap();
    assert_eq!(once.held()["2-0"].category, Some(rent));
}
