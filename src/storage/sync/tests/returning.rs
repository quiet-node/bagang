//! A purchase that the bank withdrew comes back while another one has its place: the category there belongs to the other one (ADR-0006 decision 14, issue #576).
use super::*;
use crate::storage::testing::{StoredTransaction, journal_feed};

/// One bank. It sent `t-1` at 5.00 and withdrew it, so `t-2`, an equal purchase, took its place. Then it withdrew `t-2` and sent `t-1` again, changed or as it was.
struct Places {
    setup: Setup,
    food: i64,
    rent: i64,
    minute: i64,
}

impl Places {
    /// The owner sorts `t-2` into Rent before the bank withdraws it when `sorted` says so. `t-1` comes back as `other` and is sorted into Food. What is counted is checked after each step.
    fn new(sorted: bool, other: Transaction) -> Self {
        let mut places = Self::before(false);
        places.say(vec![from_first_feed("t-2", 500)], &[]);
        places.counts([(500, None)]);
        let shared = sorted.then_some(places.rent);
        if let Some(rent) = shared {
            places.sort("t-2", rent);
            places.counts([(500, Some(rent))]);
        }
        let amount = other.amount.count();
        places.say(vec![other], &["t-2"]);
        // Until `t-2` comes back, the two can be one purchase, so the category stays (ADR-0006 decision 6).
        places.counts([(amount, shared)]);
        places.sort("t-1", places.food);
        places.counts([(amount, Some(places.food))]);
        places
    }

    /// The bank sent `t-1` and withdrew it. After that the provider gave the account a new identifier when `replaced` says so.
    fn before(replaced: bool) -> Self {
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
        places.counts([(500, None)]);
        places.say(vec![], &["t-1"]);
        places.counts([]);
        if replaced {
            places.setup.replace_feed();
        }
        places
    }

    /// Checks the amount and the category of every counted purchase.
    fn counts<const N: usize>(&self, expected: [(i64, Option<i64>); N]) {
        assert_eq!(counted_categories(&self.setup), expected);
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
        let links = self.setup.feed_links().into_iter();
        let mut live = links.filter(|(_, _, name, ended)| !ended && name == identifier);
        let (transaction, ..) = live.next().unwrap();
        let mut stored = transactions(path(&self.setup)).into_iter();
        stored.find(|row| row.id.0 == transaction).unwrap()
    }

    /// When the bank withdrew `identifier`, as the last report under that name says, in milliseconds.
    fn withdrawn_at(&self, identifier: &str) -> i64 {
        let sql = "SELECT removed_at FROM transaction_links WHERE source_identifier = ?1 ORDER BY id DESC LIMIT 1";
        let conn = self.setup.raw();
        conn.query_row(sql, [identifier], |row| row.get(0)).unwrap()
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

    /// The owner says that the account of the bank is a new one, and takes that back. `check` runs before, between and after.
    fn correct_and_back(&mut self, check: impl Fn(&Self)) {
        // The other account of the bank reported in this one too, so a new one is another one.
        self.say(vec![sent_by(SAVINGS, "t-3", 900)], &[]);
        self.say(vec![from_first_feed("t-3", 900)], &[]);
        self.say(vec![], &["t-3"]);
        check(self);
        let (connection, first) = (self.setup.connection, self.setup.account);
        let correct = |from, to| {
            let corrected = self.setup.owner(Operation::CorrectAccount, move |journal| {
                journal.correct_account(connection, FIRST_FEED, from, to)
            });
            corrected.unwrap().1.account
        };
        let moved = correct(first, None);
        assert_ne!(moved, first, "the purchases move");
        check(self);
        assert_eq!(correct(moved, Some(first)), first);
        check(self);
    }

    /// Checks that `t-1` has Food at `other`, that `t-2` has no category at `amount` and waits for one, and that nothing else is counted.
    fn check(&self, other: i64, amount: i64) {
        assert_eq!(self.shows("t-1"), (other, Some(self.food)));
        assert_eq!(self.shows("t-2"), (amount, None));
        assert_eq!(waiting(&self.setup), [self.reported("t-2").id.0]);
        let mut expected = [(other, Some(self.food)), (amount, None)];
        expected.sort_unstable();
        self.counts(expected);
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

/// The place is asked for in the whole connection: the other purchase is reported there under the account's new identifier.
#[test]
fn a_purchase_takes_no_category_from_the_one_in_its_place_under_the_account_s_new_identifier() {
    let mut places = Places::before(true);
    places.say(vec![from_new_feed("t-2", 500)], &[]);
    places.say(vec![sent_by(SAVINGS, "t-1", 600)], &["t-2"]);
    places.counts([(600, None)]);
    places.sort("t-1", places.food);
    places.say(vec![from_new_feed("t-2", 500)], &[]);
    places.check(600, 500);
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

/// A pending purchase is not counted, but its category is still its own.
#[test]
fn a_purchase_takes_no_category_from_a_pending_one_in_its_place() {
    let mut places = Places::before(false);
    places.say(vec![from_first_feed("t-2", 500)], &[]);
    let other = pending("t-1", 500, "2026-12-01", "SHOP");
    places.say(vec![other], &["t-2"]);
    places.sort("t-1", places.food);
    places.counts([]);
    places.say(vec![from_first_feed("t-2", 500)], &[]);
    places.counts([(500, None)]);
    assert_eq!(places.shows("t-1"), (500, Some(places.food)));
}

/// The owner sorted `t-1` itself before the bank withdrew it. The category went to the equal purchase that took the place, and stays there, also when the owner did not change it since.
#[test]
fn a_purchase_that_left_its_category_to_the_one_in_its_place_comes_back_without_one() {
    for sorted_again in [false, true] {
        let mut places = Places::before(false);
        places.say(vec![from_first_feed("t-1", 500)], &[]);
        places.sort("t-1", places.food);
        places.say(vec![], &["t-1"]);
        places.say(vec![from_first_feed("t-2", 500)], &[]);
        places.counts([(500, Some(places.food))]);
        let mut there = places.food;
        if sorted_again {
            there = places.rent;
            places.sort("t-2", there);
        }
        places.say(vec![from_first_feed("t-1", 600)], &[]);
        places.counts([(500, Some(there)), (600, None)]);
        assert_eq!(waiting(&places.setup), [places.reported("t-1").id.0]);
    }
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
    places.counts([
        (500, None),
        (600, Some(places.food)),
        (700, None),
        (800, Some(places.rent)),
    ]);
}

/// Three purchases had the place one after the other, and the owner sorted the last one into Rent. The bank sends all of them again in one update, in any order, and changes some. The one that had the place last has it again, with its category.
#[test]
fn the_purchase_that_had_the_place_last_keeps_its_category_in_whatever_order_all_come_back() {
    let orders = [
        [0, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ];
    for order in orders {
        for last in [500, 800] {
            let mut places = Places::before(false);
            for name in ["t-2", "t-3"] {
                places.say(vec![from_first_feed(name, 500)], &[]);
                if name == "t-3" {
                    places.sort(name, places.rent);
                }
                places.say(vec![], &[name]);
            }
            let back = order.map(|at| match at {
                0 => from_first_feed("t-1", 600),
                1 => sent_by(SAVINGS, "t-2", 700),
                _ => from_first_feed("t-3", last),
            });
            places.say(back.into(), &[]);
            let shown = ["t-1", "t-2", "t-3"].map(|name| places.shows(name));
            let rent = Some(places.rent);
            assert_eq!(shown, [(600, None), (700, None), (last, rent)], "{order:?}");
        }
    }
}

/// `t-2` had the place first here and `t-1` had it again after it, although the report of `t-1` is the older one. The clock of the computer goes on, shows the same time, or was set back between the two withdrawals. A correction of the account can come before both return.
#[test]
fn the_purchase_withdrawn_last_has_the_place_whatever_the_clock_says() {
    for (clock, corrected, changed_first) in [
        (1, false, false),
        (1, false, true),
        (-1, false, false),
        (-1, false, true),
        (-60, false, false),
        (-60, false, true),
        (1, true, false),
        (1, true, true),
    ] {
        let mut places = Places::before(false);
        places.say(vec![from_first_feed("t-2", 500)], &[]);
        places.say(vec![], &["t-2"]);
        places.say(vec![from_first_feed("t-1", 500)], &[]);
        places.sort("t-1", places.rent);
        places.minute += clock - 1;
        places.say(vec![], &["t-1"]);
        let [first, second] = ["t-2", "t-1"].map(|name| places.withdrawn_at(name));
        // The update that sends `t-1` again takes one minute between the two.
        assert_eq!(second - first, 60_000 * (clock + 1));
        if corrected {
            places.correct_and_back(|_| ());
        }
        let mut back = vec![from_first_feed("t-1", 500), from_first_feed("t-2", 600)];
        if changed_first {
            back.reverse();
        }
        places.say(back, &[]);
        let shown = ["t-1", "t-2"].map(|name| places.shows(name));
        let case = (clock, corrected, changed_first);
        assert_eq!(shown, [(500, Some(places.rent)), (600, None)], "{case:?}");
    }
}

/// A file reports three equal purchases too, so each place is free for any of them. One update withdraws all three, and one brings them back. Each has the transaction and the category that it had, whatever the order of the bank's two lists.
#[test]
fn purchases_that_one_update_withdrew_have_their_own_places_in_whatever_order_they_come_back() {
    let names = ["t-1", "t-2", "t-3"];
    let reversed = ["t-3", "t-2", "t-1"];
    for (withdrawn, back) in [
        (names, names),
        (names, reversed),
        (reversed, names),
        (reversed, reversed),
    ] {
        let mut places = Places::before(false);
        places.setup.import(&[500; 3]);
        places.say(names.map(|name| from_first_feed(name, 500)).into(), &[]);
        places.sort("t-1", places.food);
        places.sort("t-2", places.rent);
        let held = |places: &Places| {
            let rows = names.map(|name| places.reported(name));
            rows.map(|row| (row.id, row.category))
        };
        let before = held(&places);
        assert_eq!(
            before.map(|(_, category)| category),
            [Some(places.food), Some(places.rent), None]
        );
        places.say(vec![], &withdrawn);
        places.say(back.map(|name| from_first_feed(name, 500)).into(), &[]);
        assert_eq!(held(&places), before, "{withdrawn:?} {back:?}");
        places.counts([
            (500, None),
            (500, Some(places.food)),
            (500, Some(places.rent)),
        ]);
    }
}

/// A new purchase in the same update does not take the place of one that comes back.
#[test]
fn a_purchase_that_comes_back_has_its_place_before_a_new_one_in_the_same_update() {
    for new_first in [false, true] {
        let mut places = Places::before(false);
        places.say(vec![from_first_feed("t-1", 500)], &[]);
        places.sort("t-1", places.food);
        places.say(vec![], &["t-1"]);
        let mut sent = vec![from_first_feed("t-1", 500), from_first_feed("t-2", 500)];
        if new_first {
            sent.reverse();
        }
        places.say(sent, &[]);
        let shown = ["t-1", "t-2"].map(|name| places.shows(name));
        assert_eq!(
            shown,
            [(500, Some(places.food)), (500, None)],
            "{new_first}"
        );
    }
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
    places.correct_and_back(|places| places.check(600, 500));
}

/// The same after one update that brings back both and sends a new one, in either order.
#[test]
fn a_correction_leaves_the_categories_of_purchases_that_came_back_in_one_update_as_they_are() {
    for reversed in [false, true] {
        for last in [500, 800] {
            let mut places = Places::before(false);
            places.say(vec![from_first_feed("t-2", 500)], &[]);
            places.sort("t-2", places.rent);
            places.say(vec![], &["t-2"]);
            let mut back = vec![
                from_first_feed("t-1", 600),
                from_first_feed("t-2", last),
                from_first_feed("t-4", 500),
            ];
            if reversed {
                back.reverse();
            }
            places.say(back, &[]);
            places.correct_and_back(|places| {
                let shown = ["t-1", "t-2", "t-4"].map(|name| places.shows(name));
                let rent = Some(places.rent);
                assert_eq!(
                    shown,
                    [(600, None), (last, rent), (500, None)],
                    "{reversed}"
                );
            });
        }
    }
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

/// Two purchases, and two files, of which the second one has only one of them. The one that comes back as it was goes to the copy that both files report. The first file still counts the copy it leaves, so the category stays there: the two cannot be told apart, and each category is counted once.
#[test]
fn a_purchase_that_comes_back_to_the_copy_of_another_file_leaves_its_category_on_the_counted_copy()
{
    let setup = setup();
    let sent = |id: &str| from_first_feed(id, 500);
    setup.import(&[500, 500]);
    setup.apply(update(vec![sent("t-1"), sent("t-2")], vec![], &[], "c1"), 0);
    let coffee = add_spending_category(path(&setup), "Test coffee");
    categorize(&setup, 2, coffee);
    setup.apply(update(vec![], vec![], &["t-1", "t-2"], "c2"), 1);
    setup.import(&[500]);
    setup.apply(update(vec![sent("t-2")], vec![], &[], "c3"), 2);
    assert_eq!(
        counted_categories(&setup),
        [(500, None), (500, Some(coffee))]
    );
    let on = setup.feed_links();
    assert!(
        on.contains(&feed_link(1, FIRST_FEED, "t-2", false)),
        "{on:?}"
    );
}

/// The bank withdrew two equal purchases, and a file then reports one of them: it counts the first one, and the agent that sorted that one undoes it. The second one comes back to that copy, and nothing is counted any more where it was, so its category comes along.
#[test]
fn a_purchase_that_comes_back_to_the_copy_of_a_file_takes_its_category_from_a_place_where_nothing_is_counted()
 {
    let setup = setup();
    let sent = |id: &str| from_first_feed(id, 500);
    setup.apply(update(vec![sent("t-1"), sent("t-2")], vec![], &[], "c1"), 0);
    let [coffee, lunch] = ["Coffee", "Lunch"].map(|name| add_spending_category(path(&setup), name));
    let (_, agent) = setup
        .owner(Operation::CreateKey, |journal| {
            journal.create_key("claude", KeyKind::Full, &[1; 32])
        })
        .unwrap();
    let (first, _) = setup
        .by(Actor::Agent(agent), Operation::Classify, move |journal| {
            journal.classify(TransactionId(1), CategoryId(coffee), None)
        })
        .unwrap();
    let first = first.unwrap();
    categorize(&setup, 2, lunch);
    setup.apply(update(vec![], vec![], &["t-1", "t-2"], "c2"), 1);
    setup.import(&[500]);
    assert_eq!(counted_categories(&setup), [(500, Some(coffee))]);
    setup
        .by(Actor::Agent(agent), Operation::Undo, move |journal| {
            journal.undo(first)
        })
        .unwrap();
    assert_eq!(counted_categories(&setup), [(500, None)]);
    setup.apply(update(vec![sent("t-2")], vec![], &[], "c3"), 2);
    assert_eq!(counted_categories(&setup), [(500, Some(lunch))]);
}
