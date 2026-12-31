//! A purchase that only gets a new identifier: one update withdraws it and sends an equal one that the connection never sent before (ADR-0006 decision 6, issue #573). The purchases that a history names before `REMOVE`, such as `p` and `q`, are those of a removed connection, the others are those of the connection after it. Every purchase is one of 5.00 on one day unless a test says otherwise.
use super::*;
use crate::storage::testing::StoredTransaction;

/// The feed of the removed connection, and that of the connection after it.
const FEEDS: [&str; 2] = ["account-1-0", "account-2-0"];

/// Every way one update withdraws `a` and sends `b`: on one page, or on two in either order.
const RENAMES: [&str; 3] = ["x a, b", "x a & b", "b & x a"];

/// A sender that played `history`, with every feed journaled, so that a correction can move one.
fn played(history: &str) -> Sender {
    let mut sender = Sender::named();
    sender.play_named(history);
    sender
}

impl Sender {
    /// Applies one update of the live feed that also refuses the copies of `refused`.
    fn tell(&mut self, sent: Vec<Transaction>, withdrawn: &[&str], refused: &[&str]) {
        self.minute += 1;
        let cursor = format!("c{}", self.minute);
        let mut changes = update(sent, vec![], withdrawn, &cursor);
        let refused = refused.iter();
        changes.refused = refused
            .map(|id| Refusal {
                account_id: Some(self.account()),
                ..refusal(Some(id), Refused::MoreThanTwoDecimals)
            })
            .collect();
        let from = connection(&self.setup.path, self.setup.connection).cursor;
        let item = format!("item-{}", self.connection);
        self.setup
            .apply_as(&item, &from, changes, self.minute)
            .unwrap();
    }

    /// The transaction that a feed reports under `identifier`.
    fn reported(&self, identifier: &str) -> StoredTransaction {
        let links = self.setup.feed_links();
        let live = |(_, _, id, ended): &&(i64, String, String, bool)| id == identifier && !ended;
        let transaction = links.iter().find(live).unwrap().0;
        let mut stored = transactions(path(&self.setup)).into_iter();
        stored.find(|row| row.id.0 == transaction).unwrap()
    }

    /// The live feed sends the pending purchase `identifier`.
    fn wait_for(&mut self, identifier: &str) {
        let waiting = Transaction {
            pending: true,
            ..sent_by(&self.account(), identifier, 500)
        };
        self.tell(vec![waiting], &[], &[]);
    }

    /// The live feed sends `identifier`, which the bank names as the posted version of `pending`, and withdraws `withdrawn`.
    fn post(&mut self, identifier: &str, pending: &str, withdrawn: &[&str]) {
        let posted = Transaction {
            pending_transaction_id: Some(pending.to_owned()),
            ..sent_by(&self.account(), identifier, 500)
        };
        self.tell(vec![posted], withdrawn, &[]);
    }

    /// A new agent.
    fn agent(&self) -> Actor {
        let key = self.setup.owner(Operation::CreateKey, |journal| {
            journal.create_key("claude", KeyKind::Full, &[1; 32])
        });
        Actor::Agent(key.unwrap().1)
    }

    /// `agent` sorts the purchase reported under `identifier`.
    fn sort(&self, agent: Actor, identifier: &str, category: i64) -> BatchId {
        let purchase = self.reported(identifier).id;
        let sorted = self.setup.by(agent, Operation::Classify, move |journal| {
            journal.classify(purchase, CategoryId(category), None)
        });
        sorted.unwrap().0.unwrap()
    }

    /// Moves the feed of the removed connection, and then the live one, to a new account and back. While one is away, no purchase of the two is taken for the same, and after the way back `check` holds again.
    fn correct_and_back(&self, apart: usize, check: impl Fn(&Self)) {
        let (live, account) = (self.setup.connection, self.setup.account);
        for (connection, feed) in [ConnectionId(live.0 - 1), live].into_iter().zip(FEEDS) {
            let new = self.correct(connection, feed, account, None);
            assert_ne!(new, account, "{feed} moves");
            assert_eq!(self.amounts().len(), apart, "{feed} is away");
            let back = self.correct(connection, feed, new, Some(account));
            assert_eq!(back, account);
            check(self);
        }
    }
}

/// Before, the withdrawal of `a` took `p` along and `b` came to the transaction of `q`: one was counted, and none at the end.
#[test]
fn a_new_identifier_of_a_purchase_ends_no_purchase_of_a_removed_connection() {
    for renamed in RENAMES {
        let mut sender = assert_counted(&format!("p, q | REMOVE | a | {renamed}"), &[2, 2, 2]);
        let live = ["account-1-0 p", "account-1-0 q", "account-2-0 b"];
        assert_eq!(sender.live_reports(), live, "{renamed}");
        assert_eq!(sender.reported("b").id, sender.reported("p").id);
        assert_eq!(sender.play("x b"), [1], "{renamed}");
        assert_eq!(sender.live_reports(), ["account-1-0 q"]);
    }
}

/// The same with an earlier feed of the connection. The bank says the same when it cancels `a` and sends `q` as `b` for the first time, and then one of the two is too many (ADR-0006 decision 6).
#[test]
fn a_new_identifier_of_a_purchase_ends_no_purchase_of_an_earlier_feed() {
    for renamed in RENAMES {
        assert_counted(&format!("p, q | NEW | a | {renamed} | x b"), &[2, 2, 2, 1]);
    }
}

/// Plaid can name the earlier identifier on a posted purchase too.
#[test]
fn a_new_identifier_that_names_the_one_before_ends_no_purchase_of_a_removed_connection() {
    let mut sender = played("p, q | REMOVE | a");
    let renamed = Transaction {
        pending_transaction_id: Some("a".to_owned()),
        ..sent_by(FEEDS[1], "b", 500)
    };
    sender.tell(vec![renamed], &["a"], &[]);
    assert_eq!(sender.amounts(), [500, 500]);
    assert_eq!(sender.play("x b"), [1]);
}

#[test]
fn each_of_several_new_identifiers_in_one_update_takes_the_place_of_one_purchase() {
    for renamed in ["x a, x b, c, d", "x b, x a, d, c", "d, c & x b, x a"] {
        assert_counted(
            &format!("p, q | REMOVE | a, b | {renamed} | x c | x d"),
            &[2, 2, 2, 1, 0],
        );
        assert_counted(
            &format!("p, q, r | REMOVE | a, b | {renamed} | x c | x d"),
            &[3, 3, 3, 2, 1],
        );
    }
    // One of the two that left has no new identifier, so it is gone, and so is what it was taken for.
    assert_counted("p, q, r | REMOVE | a, b | x a, x b, c", &[3, 3, 2]);
    // One of the two new ones is a new purchase, which can be the one of the removed connection that is left.
    assert_counted("p, q | REMOVE | a | x a, b, c", &[2, 2, 2]);
}

/// A correction says the update again, so the count stays after it and after the way back, and so does what the next withdrawal ends.
#[test]
fn a_correction_repeats_that_a_purchase_only_got_a_new_identifier() {
    for renamed in RENAMES {
        let mut sender = played(&format!("p, q | REMOVE | a | {renamed}"));
        assert_eq!(sender.amounts(), [500, 500], "{renamed}");
        sender.correct_and_back(3, |sender| {
            assert_eq!(sender.amounts(), [500, 500], "{renamed}");
        });
        assert_eq!(sender.play("x b"), [1], "{renamed}");
        // `b` is withdrawn, so only `p` or `q` is left beside it, and both when their account is another one.
        sender.correct_and_back(2, |sender| {
            assert_eq!(sender.amounts(), [500], "{renamed}");
        });
    }
}

/// One call gives `a` and fifty other purchases another category, `a` gets the new identifier `b`, and the call is undone. A correction reads for each purchase which category that call had replaced, also for the one under the new identifier.
#[test]
fn a_correction_after_the_undo_of_a_large_batch_gives_a_renamed_purchase_its_category() {
    let mut sender = played("p, q | REMOVE | a");
    let [food, rent] =
        ["Food", "Rent"].map(|name| CategoryId(add_spending_category(path(&sender.setup), name)));
    let agent = sender.agent();
    let feed = sender.account();
    let others: Vec<_> = (1..=50)
        .map(|amount| sent_by(&feed, &format!("other-{amount}"), amount))
        .collect();
    let names: Vec<_> = others
        .iter()
        .map(|one| one.transaction_id.clone())
        .collect();
    sender.tell(others, &[], &[]);
    let all: Vec<_> = names
        .iter()
        .map(String::as_str)
        .chain(["a"])
        .map(|name| sender.reported(name).id)
        .collect();
    let sort = |old: Option<CategoryId>, new: CategoryId| {
        let all = all.clone();
        let operation = old.map_or(Operation::Classify, |_| Operation::Correct);
        let sorted = sender.setup.by(agent, operation, move |journal| {
            for transaction in all {
                if let Some(old) = old {
                    journal.correct_transaction(transaction, old, new)?;
                } else {
                    journal.classify(transaction, new, None)?;
                }
            }
            Ok(())
        });
        sorted.unwrap().0.unwrap()
    };
    sort(None, food);
    let second = sort(Some(food), rent);
    sender.play("x a, b");
    let check = |sender: &Sender, category: CategoryId| {
        for name in names.iter().map(String::as_str).chain(["b"]) {
            assert_eq!(sender.reported(name).category, Some(category.0), "{name}");
        }
        assert_eq!(sender.amounts().len(), 52);
    };
    check(&sender, rent);
    let undone = sender
        .setup
        .by(agent, Operation::Undo, move |journal| journal.undo(second));
    undone.unwrap();
    check(&sender, food);
    sender.correct_and_back(53, |sender| check(sender, food));
}

/// An undo of what sorted `a` finds the purchase under its new identifier.
#[test]
fn a_purchase_keeps_its_category_under_a_new_identifier_and_the_undo_of_it_finds_it() {
    for renamed in RENAMES {
        let mut sender = played("p, q | REMOVE | a");
        let food = add_spending_category(path(&sender.setup), "Food");
        let agent = sender.agent();
        let sorted = sender.sort(agent, "a", food);
        sender.play(renamed);
        let check = |sender: &Sender| {
            assert_eq!(sender.reported("b").category, Some(food), "{renamed}");
            assert_eq!(
                counted_categories(&sender.setup),
                [(500, None), (500, Some(food))]
            );
        };
        check(&sender);
        sender.correct_and_back(3, check);
        let undone = sender.setup.by(agent, Operation::Undo, move |journal| {
            journal.undo(sorted).map(|_| ())
        });
        undone.unwrap();
        assert_eq!(
            counted_categories(&sender.setup),
            [(500, None), (500, None)]
        );
    }
}

/// The purchase withdrawn that the connection sent first gets the first of the new identifiers by name. The order of the bank's lists decides nothing, so a correction, which does not know it, gives the same.
#[test]
fn the_order_of_the_bank_s_lists_does_not_decide_which_purchase_has_which_new_identifier() {
    for renamed in [
        "x a, x b, c, d",
        "x b, x a, c, d",
        "x a, x b, d, c",
        "x b, x a, d, c",
        "x a, d & x b, c",
    ] {
        let mut sender = played("p, q | REMOVE | b | a");
        let [food, rent] =
            ["Food", "Rent"].map(|name| add_spending_category(path(&sender.setup), name));
        let agent = sender.agent();
        sender.sort(agent, "b", food);
        sender.sort(agent, "a", rent);
        sender.play(renamed);
        let check = |sender: &Sender| {
            let sorted = ["c", "d"].map(|id| sender.reported(id).category);
            assert_eq!(sorted, [Some(food), Some(rent)], "{renamed}");
            assert_eq!(sender.amounts(), [500, 500], "{renamed}");
        };
        check(&sender);
        sender.correct_and_back(4, check);
    }
}

/// An older row that nothing reports is free and holds the category of a withdrawn purchase. The new identifier stays on the row of its own purchase, which nobody sorted, and the withdrawn one has its category when it comes back.
#[test]
fn a_new_identifier_keeps_the_row_of_its_purchase_beside_an_older_free_one() {
    let mut sender = played("a, b");
    let food = add_spending_category(path(&sender.setup), "Food");
    sender.sort(sender.agent(), "a", food);
    let row = sender.reported("b").id;
    assert_eq!(sender.play("x a | x b, c"), [1, 1]);
    assert_eq!(sender.reported("c").id, row);
    assert_eq!(sender.reported("c").category, None);
    assert_eq!(sender.play("a"), [2]);
    assert_eq!(sender.reported("a").category, Some(food));
}

/// The connection reported the purchase before the update, so no rule runs for it, as for any other purchase that it still reports.
#[test]
fn no_rule_runs_for_a_purchase_that_only_gets_a_new_identifier() {
    for removed in [false, true] {
        let mut sender = played(if removed { "p | REMOVE | a" } else { "a" });
        let books = add_spending_category(path(&sender.setup), "Test books");
        add_rule(path(&sender.setup), "shop", books);
        sender.play("x a, b");
        assert_eq!(counted_categories(&sender.setup), [(500, None)]);
        // A second purchase is new to the connection.
        sender.play("c");
        assert_eq!(
            counted_categories(&sender.setup),
            [(500, None), (500, Some(books))]
        );
    }
    // Also when a file reports the purchase too.
    let mut sender = played("FILE 1 | a");
    let books = add_spending_category(path(&sender.setup), "Test books");
    add_rule(path(&sender.setup), "shop", books);
    assert_eq!(sender.play("x a, b"), [1]);
    assert_eq!(counted_categories(&sender.setup), [(500, None)]);
}

/// The new identifier takes its place before a purchase that comes back in the same update can.
#[test]
fn a_purchase_that_comes_back_in_the_update_does_not_take_the_place_of_a_new_identifier() {
    let mut sender = assert_counted("p | REMOVE | a, r | x r | x a, b, r", &[1, 2, 1, 2]);
    assert_eq!(sender.reported("b").id, sender.reported("p").id);
    assert_ne!(sender.reported("b").id, sender.reported("r").id);
    assert_eq!(sender.play("x b | x r"), [1, 0]);
}

/// `a` lies on the transaction that `r` had before the bank withdrew it, and the owner sorted `a`. One update gives `a` a new identifier and sends `r` again, posted or pending, in either order of the list. The category stays with the renamed purchase, and `r`, which nobody sorted, has none.
#[test]
fn a_purchase_that_comes_back_leaves_the_category_to_a_new_identifier() {
    for (pending, first) in [(false, "b"), (false, "r"), (true, "b"), (true, "r")] {
        let mut sender = played("r | x r | a");
        let food = add_spending_category(path(&sender.setup), "Food");
        sender.sort(sender.agent(), "a", food);
        let row = sender.reported("a").id;
        let renamed = Transaction {
            pending_transaction_id: Some("a".to_owned()),
            ..sent_by(&sender.account(), "b", 500)
        };
        let back = Transaction {
            pending,
            ..sent_by(&sender.account(), "r", 500)
        };
        let mut sent = vec![renamed, back];
        if first == "r" {
            sent.reverse();
        }
        sender.tell(sent, &["a"], &[]);
        let case = format!("pending: {pending}, first: {first}");
        assert_eq!(sender.reported("b").id, row, "{case}");
        let sorted = ["b", "r"].map(|id| sender.reported(id).category);
        assert_eq!(sorted, [Some(food), None], "{case}");
        let counted = if pending { 1 } else { 2 };
        assert_eq!(sender.amounts().len(), counted, "{case}");
    }
}

/// The same when a correction says the update again.
#[test]
fn a_correction_leaves_the_category_to_a_new_identifier_beside_a_purchase_that_comes_back() {
    for renamed in ["x a, b, r", "x a, r, b"] {
        let mut sender = played("p | REMOVE | r | x r | a");
        let food = add_spending_category(path(&sender.setup), "Food");
        sender.sort(sender.agent(), "a", food);
        sender.play(renamed);
        let check = |sender: &Sender| {
            let sorted = ["b", "r"].map(|id| sender.reported(id).category);
            assert_eq!(sorted, [Some(food), None], "{renamed}");
            assert_eq!(sender.amounts(), [500, 500], "{renamed}");
        };
        check(&sender);
        sender.correct_and_back(3, check);
    }
}

/// One of two new identifiers takes the place of the withdrawn purchase, the first by name. The other one is a new purchase, so it comes after `r`, which has its transaction and its category again.
#[test]
fn a_second_new_identifier_does_not_take_the_place_of_a_purchase_that_comes_back() {
    for renamed in ["x a, b, c, r", "x a, r, c, b", "x a, c, r, b"] {
        let mut sender = played("r, a");
        let [food, rent] =
            ["Food", "Rent"].map(|name| add_spending_category(path(&sender.setup), name));
        let agent = sender.agent();
        sender.sort(agent, "a", food);
        sender.sort(agent, "r", rent);
        let rows = ["a", "r"].map(|id| sender.reported(id).id);
        assert_eq!(sender.play("x r"), [1]);
        assert_eq!(sender.play(renamed), [3], "{renamed}");
        assert_eq!(["b", "r"].map(|id| sender.reported(id).id), rows);
        let sorted = ["b", "r", "c"].map(|id| sender.reported(id).category);
        assert_eq!(sorted, [Some(food), Some(rent), None], "{renamed}");
    }
}

/// A refused copy stores no purchase, and a correction does not know of it, so its identifier counts as one never sent.
#[test]
fn an_identifier_that_was_only_refused_before_is_a_new_one() {
    let mut sender = played("p, q | REMOVE | a");
    sender.tell(vec![], &[], &["b"]);
    sender.play("x a, b");
    assert_eq!(sender.amounts(), [500, 500]);
    sender.correct_and_back(3, |sender| assert_eq!(sender.amounts(), [500, 500]));
}

/// The bank sends `a` again while it still reports `b`: they are two purchases, and `b` keeps the place.
#[test]
fn an_identifier_that_comes_back_beside_the_one_that_took_its_place_is_a_second_purchase() {
    for (before, counted) in [("p", [1, 1, 1, 2, 1, 0]), ("p, q", [2, 2, 2, 2, 1, 0])] {
        for last in ["x a | x b", "x b | x a"] {
            let sender = assert_counted(
                &format!("{before} | REMOVE | a | x a, b | a | {last}"),
                &counted,
            );
            assert!(sender.live_reports().is_empty());
        }
    }
}

/// One update withdraws two purchases and sends one new identifier. One of the two was cancelled, so it takes one of the removed connection along. When the one that was taken for the renamed one comes back, the bank can hold two or three: its messages do not say whether the other one was renamed. Two are counted until that one comes back too.
#[test]
fn one_of_two_withdrawn_purchases_comes_back_beside_the_new_identifier() {
    for (last, counted) in [("b | a", [3, 3, 2, 3, 3]), ("a | b", [3, 3, 2, 2, 3])] {
        assert_counted(
            &format!("p, q, r | REMOVE | a, b | x a, x b, c | {last}"),
            &counted,
        );
    }
}

/// The journal of a version from before the rule holds that `p` ended with `a`, and `b` on the transaction of `q`. A correction says the update again by the rule, so the purchase that was missing is counted again.
#[test]
fn a_correction_counts_a_purchase_again_that_an_earlier_version_ended_with_a_renamed_one() {
    let sender = played("p, q | REMOVE | a | x a | b");
    let raw = sender.setup.raw();
    raw.execute_batch(
        "DROP TRIGGER journal_entries_are_never_updated;
         UPDATE journal_entries SET batch_id = batch_id - 1 WHERE batch_id = (SELECT max(id) FROM batches);",
    )
    .unwrap();
    assert_eq!(sender.live_reports(), ["account-1-0 q", "account-2-0 b"]);
    assert_eq!(sender.amounts(), [500]);
    sender.correct_and_back(3, |sender| assert_eq!(sender.amounts(), [500, 500]));
}

// Guard tests: what the rule leaves as it was.

/// The purchase of the removed connection is the one that changes, so it does not stay at its old amount.
#[test]
fn a_purchase_that_changes_after_it_got_a_new_identifier_is_counted_at_its_new_amount_only() {
    let mut sender = assert_counted("p | REMOVE | a | x a, b | b@600", &[1, 1, 1, 1]);
    assert_eq!(sender.amounts(), [600]);
    assert_eq!(sender.play("x b"), [0]);
}

#[test]
fn a_purchase_withdrawn_without_a_new_identifier_takes_that_of_the_removed_connection_along() {
    let sender = assert_counted("p, q | REMOVE | a | x a | b", &[2, 2, 1, 1]);
    assert_eq!(sender.live_reports(), ["account-1-0 q", "account-2-0 b"]);
}

/// `b` differs from `a` in its amount, its day, its account or its state, or the connection sent it before, so `a` is gone and takes `p` along.
#[test]
fn an_unequal_or_known_purchase_is_no_new_identifier_of_a_withdrawn_one() {
    let other_day = Transaction {
        date: day("2026-12-02"),
        ..sent_by(FEEDS[1], "b", 500)
    };
    let waiting = Transaction {
        pending: true,
        ..sent_by(FEEDS[1], "b", 500)
    };
    let others = [
        ("p, q | REMOVE | a", sent_by(FEEDS[1], "b", 600)),
        ("p, q | REMOVE | a", other_day),
        ("p, q | REMOVE | a", sent_by(SAVINGS, "b", 500)),
        ("p, q | REMOVE | a", waiting),
        ("p, q | REMOVE | a | b | x b", sent_by(FEEDS[1], "b", 500)),
        ("p, q | REMOVE | a | b@600", sent_by(FEEDS[1], "b", 500)),
    ];
    for (history, other) in others {
        let mut sender = played(history);
        add_account(path(&sender.setup), sender.setup.connection, SAVINGS);
        let text = format!("{history} | x a, {other:?}");
        sender.tell(vec![other], &["a"], &[]);
        let live = sender.live_reports();
        assert!(!live.contains(&"account-1-0 p".to_owned()), "{text}");
        assert!(live.iter().any(|report| report.ends_with(" b")), "{text}");
    }
}

/// One update withdraws `a` and the pending `w` and sends `b`, which the bank names as the posted version of `w`. `b` takes the place of `a`, so no total loses a purchase, and shows the category of that transaction: the one of a pending purchase fills it only when it has none (ADR-0006 decision 10). A correction and its way back leave both as they were.
#[test]
fn a_posted_version_takes_the_place_of_a_withdrawn_purchase_too() {
    for (before, counted) in [
        ("a", 1),
        ("p | REMOVE | a", 1),
        ("p, q | REMOVE | a", 2),
        ("p, q | REMOVE | a, d", 2),
    ] {
        for sorted in [false, true] {
            let mut sender = played(before);
            let [food, fun] =
                ["Food", "Fun"].map(|name| add_spending_category(path(&sender.setup), name));
            let agent = sender.agent();
            sender.wait_for("w");
            sender.sort(agent, "w", fun);
            if sorted {
                sender.sort(agent, "a", food);
            }
            sender.post("b", "w", &["a", "w"]);
            let expected = Some(if sorted { food } else { fun });
            let check = |sender: &Sender| {
                assert_eq!(sender.amounts(), vec![500; counted], "{before}");
                assert_eq!(sender.reported("b").category, expected, "{before}");
            };
            check(&sender);

            let (live, feed, account) = (
                sender.setup.connection,
                sender.account(),
                sender.setup.account,
            );
            let new = sender.correct(live, &feed, account, None);
            sender.correct(live, &feed, new, Some(account));
            check(&sender);
        }
    }
}

/// A pending purchase that posts carries its category over by the identifier the bank names (ADR-0023 decision 28), also beside a purchase that comes back.
#[test]
fn a_purchase_that_posts_beside_one_that_comes_back_keeps_its_category() {
    for first in ["b", "r"] {
        let mut sender = played("r | x r");
        let food = add_spending_category(path(&sender.setup), "Food");
        let feed = sender.account();
        let waiting = Transaction {
            pending: true,
            ..sent_by(&feed, "a", 500)
        };
        sender.tell(vec![waiting], &[], &[]);
        sender.sort(sender.agent(), "a", food);
        let posted = Transaction {
            pending_transaction_id: Some("a".to_owned()),
            ..sent_by(&feed, "b", 500)
        };
        let mut sent = vec![posted, sent_by(&feed, "r", 500)];
        if first == "r" {
            sent.reverse();
        }
        sender.tell(sent, &["a"], &[]);
        let sorted = ["b", "r"].map(|id| sender.reported(id).category);
        assert_eq!(sorted, [Some(food), None], "first: {first}");
        assert_eq!(sender.amounts(), [500, 500]);
    }
}

/// A pending purchase never held the place of a posted one, so the posted purchase is matched as before.
#[test]
fn a_pending_purchase_that_is_withdrawn_leaves_no_place_to_a_new_identifier() {
    let mut sender = played("p, q | REMOVE");
    let waiting = Transaction {
        pending: true,
        ..sent_by(FEEDS[1], "a", 500)
    };
    sender.tell(vec![waiting], &[], &[]);
    assert_eq!(sender.play("x a, b"), [2]);
    assert_eq!(sender.reported("b").id, sender.reported("p").id);
    assert_eq!(sender.play("x b"), [1]);
}
