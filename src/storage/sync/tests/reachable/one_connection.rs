//! One bank that is connected once and never removed (issue #575). Each count, amount, day and account has one right value: what the bank said last. It is compared without a bound and without an exception. The owner sorts purchases in between, because a purchase that comes back is matched by its category too, but only the fixed tests compare categories.
use super::*;
use crate::storage::testing::StoredTransaction;
use prop::sample::Index;
use std::collections::HashMap;

/// What the bank or the owner does.
#[derive(Clone, Debug)]
enum Deed {
    Update(Vec<Said>),
    /// The owner sorts one of the posted purchases into one of the categories.
    Sort(Index, usize),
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
    ]
}

/// The bank and its owner, with what they said and did.
struct Once {
    world: World,
    categories: [i64; 3],
    /// The stored account that each of the bank's two accounts belongs to, as the owner said last.
    holders: [AccountId; 2],
    said: BTreeMap<String, Purchase>,
    /// How often each purchase got a new identifier.
    renamed: [usize; 4],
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
        Self {
            world,
            categories,
            holders,
            said: BTreeMap::new(),
            renamed: [0; 4],
        }
    }

    fn act(&mut self, deed: Deed) {
        self.world.minute += 1;
        match deed {
            Deed::Update(words) => self.update(words),
            Deed::Sort(row, category) => {
                let names: Vec<String> = self.posted().map(|(name, _)| name.clone()).collect();
                if !names.is_empty() {
                    self.sort(row.get(&names), self.categories[category]);
                }
            }
            Deed::Correct(side, to) => {
                let to = self.world.accounts.get(to).copied();
                self.correct(side, to.filter(|to| *to != self.holders[side]));
            }
        }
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
            if let Some(purchase) = self.said.get_mut(name) {
                purchase.reported = false;
            }
        }
        for (name, facts) in arrived {
            let reported = true;
            self.said.insert(name, Purchase { facts, reported });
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

    /// The owner gives the purchase `name` its first category, or changes the one it has.
    fn sort(&mut self, name: &str, category: i64) {
        let setup = &self.world.setup;
        let row = &self.held()[name];
        let transaction = row.id;
        let to = CategoryId(category);
        match row.category.map(CategoryId) {
            None => setup.owner(Operation::Classify, move |journal| {
                journal.classify(transaction, to, None).map(|_| ())
            }),
            Some(from) => setup.owner(Operation::Correct, move |journal| {
                let changed = journal.correct_transaction(transaction, from, to);
                changed.map(|_| ())
            }),
        }
        .unwrap();
    }

    /// The stored transaction that the bank reports under each identifier.
    fn held(&self) -> BTreeMap<String, StoredTransaction> {
        let path = &self.world.setup.path;
        let stored = transactions(path).into_iter().map(|row| (row.id, row));
        let stored: HashMap<TransactionId, StoredTransaction> = stored.collect();
        let live = links(path).into_iter().filter(|link| !link.removed);
        live.map(|link| (link.identifier, stored[&link.transaction].clone()))
            .collect()
    }

    /// Compares what is counted, and the lines of the overview, with what the bank and the owner said last.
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

/// The bank reports `first`, which the owner sorts, and says `then`. Returns whether the purchase `0-0`, which nobody sorted, has the category of `first` after that.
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
fn a_purchase_with_another_amount_is_found() {
    let why = found("UPDATE transactions SET amount = 501 WHERE id = 1");
    assert!(why.contains("account, amount and day"), "{why}");
}
