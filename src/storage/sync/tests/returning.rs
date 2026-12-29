//! A purchase that the bank withdrew comes back while another one has its place: the category there belongs to the other one (ADR-0006 decision 14, issue #576).
use super::*;
use crate::storage::testing::{StoredTransaction, journal_feed};

/// One bank. It sent `t-1` at 5.00 and withdrew it, so `t-2`, an equal purchase, took its place. Then it withdrew `t-2` and sent `t-1` again, changed.
struct Places {
    setup: Setup,
    food: i64,
    rent: i64,
    minute: i64,
}

impl Places {
    /// The owner sorts `t-2` into Rent before the bank withdraws it when `sorted` says so. `t-1` comes back as `other` and is sorted into Food.
    fn new(sorted: bool, other: Transaction) -> Self {
        let setup = setup();
        journal_feed(path(&setup), setup.account, setup.connection, FIRST_FEED);
        add_account(path(&setup), setup.connection, SAVINGS);
        let [food, rent] = ["Food", "Rent"].map(|name| add_spending_category(path(&setup), name));
        let mut places = Self {
            setup,
            food,
            rent,
            minute: 0,
        };
        places.say(vec![from_first_feed("t-1", 500)], &[]);
        places.say(vec![], &["t-1"]);
        places.say(vec![from_first_feed("t-2", 500)], &[]);
        if sorted {
            places.sort("t-2", rent);
        }
        places.say(vec![other], &["t-2"]);
        places.sort("t-1", food);
        places
    }

    /// One update sends `sent` and withdraws `withdrawn`.
    fn say(&mut self, sent: Vec<Transaction>, withdrawn: &[&str]) {
        self.minute += 1;
        let cursor = format!("c{}", self.minute);
        let changes = update(sent, vec![], withdrawn, &cursor);
        self.setup.apply(changes, self.minute);
        assert_journal_explains(&self.setup);
    }

    /// The transaction that the bank reports under `identifier`.
    fn reported(&self, identifier: &str) -> StoredTransaction {
        let links = links(path(&self.setup));
        let live = |link: &&StoredLink| !link.removed && link.identifier == identifier;
        let link = links.iter().find(live).unwrap();
        let mut stored = transactions(path(&self.setup)).into_iter();
        stored.find(|row| row.id == link.transaction).unwrap()
    }

    fn sort(&self, identifier: &str, category: i64) {
        let row = self.reported(identifier);
        let to = CategoryId(category);
        self.setup
            .owner(Operation::Correct, move |journal| match row.category {
                None => journal.classify(row.id, to, None).map(|_| ()),
                Some(from) => {
                    let changed = journal.correct_transaction(row.id, CategoryId(from), to);
                    changed.map(|_| ())
                }
            })
            .unwrap();
    }

    /// The amount and the category of the purchase that the bank reports under `identifier`.
    fn shows(&self, identifier: &str) -> (i64, Option<i64>) {
        let row = self.reported(identifier);
        (row.amount, row.category)
    }

    /// Checks that `t-1` has Food at `other`, that `t-2` has no category at `amount` and waits for one, and that nothing else is counted.
    fn check(&self, other: i64, amount: i64) {
        assert_eq!(self.shows("t-1"), (other, Some(self.food)));
        assert_eq!(self.shows("t-2"), (amount, None));
        assert_eq!(waiting(&self.setup), [self.reported("t-2").id.0]);
        let mut amounts = [other, amount];
        amounts.sort_unstable();
        let categories = counted_categories(&self.setup);
        assert_eq!(
            categories.iter().map(|one| one.0).collect::<Vec<_>>(),
            amounts
        );
    }
}

#[test]
fn a_purchase_that_was_never_sorted_takes_no_category_from_the_one_in_its_place() {
    let mut places = Places::new(false, from_first_feed("t-1", 600));
    places.say(vec![from_first_feed("t-2", 500)], &[]);
    places.check(600, 500);
}

#[test]
fn a_purchase_that_was_sorted_takes_no_category_from_the_one_in_its_place() {
    let mut places = Places::new(true, from_first_feed("t-1", 600));
    places.say(vec![from_first_feed("t-2", 500)], &[]);
    places.check(600, 500);
}

#[test]
fn a_purchase_takes_no_category_from_the_one_in_its_place_that_moved_to_another_account() {
    let mut places = Places::new(false, sent_by(SAVINGS, "t-1", 500));
    places.say(vec![from_first_feed("t-2", 500)], &[]);
    places.check(500, 500);
}

#[test]
fn a_purchase_that_comes_back_at_another_amount_takes_no_category_from_the_one_in_its_place() {
    let mut places = Places::new(false, from_first_feed("t-1", 600));
    places.say(vec![from_first_feed("t-2", 700)], &[]);
    places.check(600, 700);
}

/// The two are equal but for the state, so the bank reports the other one unchanged.
#[test]
fn a_purchase_that_comes_back_pending_takes_no_category_from_the_one_in_its_place() {
    let mut places = Places::new(false, from_first_feed("t-1", 500));
    places.say(vec![pending("t-2", 500, "2026-12-01", "SHOP")], &[]);
    assert_eq!(places.shows("t-2"), (500, None));
    places.say(vec![from_first_feed("t-2", 500)], &[]);
    places.check(500, 500);
}

#[test]
fn two_purchases_that_come_back_at_once_take_no_category_from_those_in_their_places() {
    let mut places = Places::new(false, from_first_feed("t-1", 600));
    places.say(vec![from_first_feed("t-3", 700)], &[]);
    places.say(vec![], &["t-3"]);
    places.say(vec![from_first_feed("t-4", 700)], &[]);
    places.say(vec![from_first_feed("t-3", 800)], &["t-4"]);
    places.sort("t-3", places.rent);
    let both = [("t-2", 500), ("t-4", 700)].map(|(id, amount)| from_first_feed(id, amount));
    places.say(both.into(), &[]);
    assert_eq!(
        counted_categories(&places.setup),
        [
            (500, None),
            (600, Some(places.food)),
            (700, None),
            (800, Some(places.rent))
        ]
    );
}

/// The purchase that comes back is new to the owner's rules, as one that comes back unchanged beside an equal one is.
#[test]
fn a_purchase_that_comes_back_beside_the_one_in_its_place_takes_the_rule_it_matches() {
    let mut places = Places::new(false, from_first_feed("t-1", 600));
    add_rule(path(&places.setup), "bakery", places.food);
    add_rule(path(&places.setup), "shop", places.rent);
    places.say(vec![from_first_feed("t-2", 500)], &[]);
    assert_eq!(places.shows("t-2"), (500, Some(places.rent)));
    assert_eq!(places.shows("t-1"), (600, Some(places.food)));
}

#[test]
fn a_purchase_that_comes_back_beside_the_one_in_its_place_waits_when_no_rule_fits() {
    let mut places = Places::new(false, from_first_feed("t-1", 600));
    add_rule(path(&places.setup), "bakery", places.food);
    places.say(vec![from_first_feed("t-2", 500)], &[]);
    places.check(600, 500);
}

/// A correction of the account says the updates again, and back. Each purchase keeps what it had.
#[test]
fn a_correction_leaves_the_categories_of_a_purchase_and_of_the_one_in_its_place_as_they_are() {
    let mut places = Places::new(true, from_first_feed("t-1", 600));
    places.say(vec![from_first_feed("t-2", 500)], &[]);
    let (connection, first) = (places.setup.connection, places.setup.account);
    let correct = |from, to| {
        let corrected = places
            .setup
            .owner(Operation::CorrectAccount, move |journal| {
                journal.correct_account(connection, FIRST_FEED, from, to)
            });
        corrected.unwrap().1.account
    };
    let moved = correct(first, None);
    places.check(600, 500);
    correct(moved, Some(first));
    places.check(600, 500);
}

/// Two reports of one purchase, one by each feed. The bank changes it under its older name and never withdrew it.
#[test]
fn a_purchase_that_changes_takes_its_category_along_when_its_other_name_stays() {
    let setup = both_feeds_sent(
        vec![from_first_feed("t-1", 500)],
        vec![from_new_feed("n-1", 500)],
    );
    let coffee = add_spending_category(path(&setup), "Test coffee");
    categorize(&setup, 1, coffee);
    let changed = vec![from_new_feed("t-1", 600)];
    setup.apply(update(vec![], changed, &[], "c3"), 2);
    assert_eq!(
        counted_categories(&setup),
        [(500, Some(coffee)), (600, Some(coffee))]
    );
}

/// The file still counts the purchase as it was. The bank reports no other purchase there, so the category is the one of the purchase that comes back.
#[test]
fn a_purchase_that_comes_back_at_another_amount_keeps_its_category_beside_the_copy_of_a_file() {
    let setup = setup();
    let sent = |amount| vec![from_first_feed("t-1", amount)];
    setup.apply(update(sent(500), vec![], &[], "c1"), 0);
    setup.import(&[500]);
    let coffee = add_spending_category(path(&setup), "Test coffee");
    categorize(&setup, 1, coffee);
    setup.apply(update(vec![], vec![], &["t-1"], "c2"), 1);
    setup.apply(update(sent(600), vec![], &[], "c3"), 2);
    assert_eq!(
        counted_categories(&setup),
        [(500, Some(coffee)), (600, Some(coffee))]
    );
}
