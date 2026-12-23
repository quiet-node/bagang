//! The owner's correction of the stored account that a bank's account belongs to (issue #329).

use super::*;
use crate::storage::rules::Setter;
use crate::storage::sync::correct::{BankAccount, Corrected};
use crate::storage::testing::{account_rows, add_closed_account};
use crate::storage::{CategoryId, NewAccount};
use std::collections::BTreeSet;

/// The provider's identifier for the same account on the bank's second connection.
const AGAIN: &str = "account-checking-again";
/// The provider's identifier for the same account on the bank's third connection.
const THIRD: &str = "account-checking-third";

/// A live link: its transaction's account, amount, posted date and category, and its connection, provider account and identifier.
type Holding = (i64, i64, String, Option<i64>, i64, String, String);

/// Journals that `account` names the provider's `provider_account` of `connection` as its feed, as a sign-in does.
fn journal_feed(path: &Path, account: AccountId, connection: ConnectionId, provider_account: &str) {
    let conn = Connection::open(path).unwrap();
    conn.execute(
        "INSERT INTO batches (created_at, actor, operation) VALUES (0, 'owner', 'connect_bank')",
        [],
    )
    .unwrap();
    let batch = conn.last_insert_rowid();
    for (field, value) in [
        ("provider_connection", serde_json::json!(connection.0)),
        ("provider_account", serde_json::json!(provider_account)),
    ] {
        conn.execute(
            "INSERT INTO journal_entries (batch_id, account_id, field, new_value) VALUES (?1, ?2, ?3, ?4)",
            rusqlite::params![batch, account.0, field, value.to_string()],
        )
        .unwrap();
    }
}

/// A new database with one connection, whose feed is journaled.
fn setup() -> Setup {
    let setup = super::setup();
    journal_feed(&setup.path, setup.account, setup.connection, FIRST_FEED);
    setup
}

/// Adds an open account of First Bank that the provider's `provider_account` of `connection` feeds.
fn add_account(path: &Path, connection: ConnectionId, provider_account: &str) -> AccountId {
    let account = super::add_account(path, connection, provider_account);
    journal_feed(path, account, connection, provider_account);
    Connection::open(path)
        .unwrap()
        .execute(
            "UPDATE accounts SET institution = 'First Bank' WHERE id = ?1",
            [account.0],
        )
        .unwrap();
    account
}

/// Purchases of `amounts` on 2026-12-01 from the provider's `account`, identified by `prefix` and their place.
fn bought(account: &str, prefix: &str, amounts: &[i64]) -> Vec<Transaction> {
    amounts
        .iter()
        .enumerate()
        .map(|(place, amount)| sent_by(account, &format!("{prefix}-{place}"), *amount))
        .collect()
}

/// A bank whose first connection reported `amounts` for the account and was removed, and its second connection, for which nobody answered yet.
fn connected_again(amounts: &[i64]) -> (Setup, ConnectionId) {
    let setup = setup();
    setup.describe(setup.account, "First Bank", "1111");
    setup.apply(
        update(bought(FIRST_FEED, "old", amounts), vec![], &[], "c1"),
        0,
    );
    setup.remove(setup.connection, 1);
    let second = add_connection(&setup.path, "item-2", "sentinel-access-token-2");
    (setup, second)
}

/// The bank connected again with its account wrongly answered as a new one, which reports the `amounts` the old account holds.
fn posted_again(amounts: &[i64]) -> (Setup, ConnectionId, AccountId) {
    let (setup, second) = connected_again(amounts);
    let wrong = add_account(&setup.path, second, AGAIN);
    let sent = bought(AGAIN, "again", amounts);
    setup.send(second, "item-2", update(sent, vec![], &[], "d1"), 2);
    (setup, second, wrong)
}

/// The bank connected again with its account of 20,000.00 wrongly answered as a new one.
fn wrong_new() -> (Setup, ConnectionId, AccountId) {
    posted_again(&[1_500_000, 500_000])
}

/// The bank connected again with a new card wrongly answered as the old account of 20,000.00. The card reports 5,000.00, and both have a purchase of 4.50 on one day.
fn wrong_continued() -> (Setup, ConnectionId) {
    let (setup, second) = connected_again(&[1_999_550, 450]);
    setup.continue_account(setup.account, second, AGAIN);
    let sent = bought(AGAIN, "again", &[499_550, 450]);
    setup.send(second, "item-2", update(sent, vec![], &[], "d1"), 2);
    (setup, second)
}

impl Setup {
    /// Removes `connection` as the owner does.
    fn remove(&self, connection: ConnectionId, minute: i64) {
        self.database
            .remove_connection(connection, now(minute))
            .blocking_recv()
            .unwrap()
            .unwrap();
    }

    /// Opens `account` with the provider's `provider_account` of `connection` as its feed, as the answer "continues this account" does.
    fn continue_account(
        &self,
        account: AccountId,
        connection: ConnectionId,
        provider_account: &str,
    ) {
        self.raw()
            .execute(
                "UPDATE accounts SET closed = 0, provider_connection_id = ?1, provider_account = ?2 WHERE id = ?3",
                rusqlite::params![connection.0, provider_account, account.0],
            )
            .unwrap();
        journal_feed(&self.path, account, connection, provider_account);
    }

    /// Gives `account` the bank `institution` and the last digits `last_four`.
    fn describe(&self, account: AccountId, institution: &str, last_four: &str) {
        self.raw()
            .execute(
                "UPDATE accounts SET institution = ?1, last_four = ?2 WHERE id = ?3",
                rusqlite::params![institution, last_four, account.0],
            )
            .unwrap();
    }

    /// Applies `changes` of the provider's connection `item`, fetched from its bookmark.
    fn send(&self, connection: ConnectionId, item: &str, changes: Changes, minute: i64) {
        let from = super::connection(&self.path, connection).cursor;
        self.database
            .apply_changes(connection, item.to_owned(), from, changes, now(minute))
            .blocking_recv()
            .unwrap()
            .unwrap();
    }

    /// Says that the provider's `provider_account` of `connection`, listed with the account `from`, belongs to `to`, or to a new account.
    fn correct(
        &self,
        connection: ConnectionId,
        provider_account: &str,
        from: AccountId,
        to: Option<AccountId>,
    ) -> Result<(Option<BatchId>, AccountId), StorageError> {
        let (batch, corrected) = self.corrected(connection, provider_account, from, to)?;
        Ok((batch, corrected.account))
    }

    /// As [`Self::correct`], with the whole answer. It checks that no purchase a file or a second connection ever linked is rewritten (ADR-0006 decision 14).
    fn corrected(
        &self,
        connection: ConnectionId,
        provider_account: &str,
        from: AccountId,
        to: Option<AccountId>,
    ) -> Result<(Option<BatchId>, Corrected), StorageError> {
        let provider_account = provider_account.to_owned();
        let shared = self.shared();
        let corrected = self.owner(Operation::CorrectAccount, move |journal| {
            journal.correct_account(connection, &provider_account, from, to)
        });
        let after = self.shared();
        assert!(shared.iter().all(|purchase| after.contains(purchase)));
        corrected
    }

    /// Each transaction that a file or more than one connection ever linked, with its account, amount and posted date.
    fn shared(&self) -> Vec<(i64, i64, i64, String)> {
        let conn = self.raw();
        let mut statement = conn
            .prepare(
                "SELECT transactions.id, account_id, amount, posted_date
                 FROM transactions JOIN transaction_links ON transactions.id = transaction_links.transaction_id
                 WHERE posted_date IS NOT NULL
                 GROUP BY transactions.id
                 HAVING count(file_import_id) > 0 OR count(DISTINCT provider_connection_id) > 1",
            )
            .unwrap();
        statement
            .query_map([], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
            })
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    /// Imports a file into `account` also when it is closed, as if the file had come while it was open.
    fn import_into_any(&self, account: AccountId, amounts: &[i64]) {
        let closed = |closed: bool| {
            self.raw()
                .execute(
                    "UPDATE accounts SET closed = ?1 WHERE id = ?2",
                    rusqlite::params![closed, account.0],
                )
                .unwrap();
        };
        let was_closed = self
            .raw()
            .query_row(
                "SELECT closed FROM accounts WHERE id = ?1",
                [account.0],
                |row| row.get(0),
            )
            .unwrap();
        closed(false);
        self.import_into(account, amounts);
        closed(was_closed);
    }

    /// Gives `transaction` the category `category`, with its journal entry, as an agent's classification does.
    fn categorize(&self, transaction: TransactionId, category: i64) {
        self.owner(Operation::Classify, move |journal| {
            let setter = Setter::Batch(journal.batch);
            journal.set_category(transaction, CategoryId(category), setter, None)
        })
        .unwrap();
    }

    /// The counted transactions of `account` with `amount`.
    fn counted(&self, account: AccountId, amount: i64) -> Vec<TransactionId> {
        transactions(&self.path)
            .into_iter()
            .filter(|row| row.counted && row.account == account && row.amount == amount)
            .map(|row| row.id)
            .collect()
    }

    /// The category of the one counted transaction of `account` with `amount`.
    fn category(&self, account: AccountId, amount: i64) -> Option<i64> {
        let counted = self.counted(account, amount);
        assert_eq!(counted.len(), 1);
        let rows = transactions(&self.path);
        rows.into_iter()
            .find(|row| row.id == counted[0])
            .unwrap()
            .category
    }

    fn total(&self) -> i64 {
        self.counted_amounts().iter().sum()
    }

    fn total_of(&self, account: AccountId) -> i64 {
        transactions(&self.path)
            .iter()
            .filter(|row| row.counted && row.account == account)
            .map(|row| row.amount)
            .sum()
    }

    /// Every live provider link, sorted.
    fn holdings(&self) -> Vec<Holding> {
        let conn = self.raw();
        let mut statement = conn
            .prepare(
                "SELECT account_id, amount, posted_date, category_id, provider_connection_id, provider_account, source_identifier
                 FROM transaction_links JOIN transactions ON transactions.id = transaction_links.transaction_id
                 WHERE provider_connection_id IS NOT NULL AND removed_at IS NULL
                 ORDER BY 5, 6, 7",
            )
            .unwrap();
        statement
            .query_map([], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                ))
            })
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    /// Each account's identifier, whether it is closed, and its feed.
    fn feeds(&self) -> Vec<(bool, Option<i64>, Option<String>)> {
        account_rows(&self.path)
            .into_iter()
            .map(|row| (row.3, row.4, row.5))
            .collect()
    }

    fn listed(&self, connection: ConnectionId) -> Result<Vec<BankAccount>, StorageError> {
        self.database
            .read(move |reader| reader.bank_accounts(connection))
            .blocking_recv()
            .unwrap()
    }
}

#[test]
fn a_wrong_new_account_joins_the_old_one_and_the_total_is_right() {
    let (setup, second, wrong) = wrong_new();
    let category = add_spending_category(&setup.path, "Rent");
    setup.categorize(setup.counted(setup.account, 1_500_000)[0], category);
    assert_eq!(setup.total(), 4_000_000);

    let (batch, joined) = setup
        .correct(second, AGAIN, wrong, Some(setup.account))
        .unwrap();

    assert_eq!(joined, setup.account);
    assert_eq!(setup.total(), 2_000_000);
    assert_eq!(setup.total_of(setup.account), 2_000_000);
    assert_eq!(setup.category(setup.account, 1_500_000), Some(category));
    assert_eq!(
        setup.feeds(),
        [
            (false, Some(second.0), Some(AGAIN.to_owned())),
            (true, None, None),
        ]
    );
    assert!(batch.is_some());
    let made = batches(&setup.path).pop().unwrap();
    assert_eq!(
        (made.actor.as_str(), made.operation.as_str()),
        ("owner", "correct_account")
    );
}

#[test]
fn the_feed_of_a_wrong_new_account_whose_connection_was_removed_joins_the_old_one() {
    let (setup, second, wrong) = wrong_new();
    setup.remove(second, 3);
    let third = add_connection(&setup.path, "item-3", "sentinel-access-token-3");
    setup.continue_account(setup.account, third, THIRD);
    let sent = bought(THIRD, "third", &[1_500_000, 500_000]);
    setup.send(third, "item-3", update(sent, vec![], &[], "e1"), 4);
    assert_eq!(setup.total(), 4_000_000);
    let before = setup.holdings();
    let live = (false, Some(third.0), Some(THIRD.to_owned()));

    setup
        .correct(second, AGAIN, wrong, Some(setup.account))
        .unwrap();
    assert_eq!(setup.total(), 2_000_000);
    assert_eq!(setup.feeds(), [live.clone(), (true, None, None)]);

    setup
        .correct(second, AGAIN, setup.account, Some(wrong))
        .unwrap();
    assert_eq!(setup.total(), 4_000_000);
    assert_eq!(setup.holdings(), before);
    assert_eq!(setup.feeds(), [live, (true, None, None)]);
}

#[test]
fn a_wrong_continued_account_becomes_a_new_one_and_both_purchases_of_one_day_count() {
    let (setup, second) = wrong_continued();
    assert_eq!(setup.total(), 2_499_550);

    let (_, new) = setup.correct(second, AGAIN, setup.account, None).unwrap();

    assert_eq!(setup.total(), 2_500_000);
    assert_eq!(setup.total_of(setup.account), 2_000_000);
    assert_eq!(setup.total_of(new), 500_000);
    assert_eq!(
        setup.feeds(),
        [
            (true, None, None),
            (false, Some(second.0), Some(AGAIN.to_owned())),
        ]
    );
}

#[test]
fn a_change_and_the_change_back_restore_the_totals_links_and_categories() {
    let (setup, second, wrong) = wrong_new();
    let (old, meanwhile) = (
        add_spending_category(&setup.path, "Rent"),
        add_spending_category(&setup.path, "Hobbies"),
    );
    setup.categorize(setup.counted(setup.account, 1_500_000)[0], old);
    setup.categorize(setup.counted(wrong, 500_000)[0], meanwhile);
    let before = setup.holdings();
    for _ in 0..2 {
        setup
            .correct(second, AGAIN, wrong, Some(setup.account))
            .unwrap();
        assert_eq!(setup.total(), 2_000_000);
        assert_eq!(setup.category(setup.account, 1_500_000), Some(old));
        assert_eq!(setup.category(setup.account, 500_000), Some(meanwhile));
        setup
            .correct(second, AGAIN, setup.account, Some(wrong))
            .unwrap();
        assert_eq!(setup.total(), 4_000_000);
        assert_eq!(setup.holdings(), before);
    }

    let (setup, second) = wrong_continued();
    let category = add_spending_category(&setup.path, "Coffee");
    setup.categorize(setup.counted(setup.account, 450)[0], category);
    let before = setup.holdings();
    let mut to = None;
    for _ in 0..2 {
        let (_, new) = setup.correct(second, AGAIN, setup.account, to).unwrap();
        assert_eq!(setup.total(), 2_500_000);
        assert_eq!(setup.category(new, 450), Some(category));
        setup
            .correct(second, AGAIN, new, Some(setup.account))
            .unwrap();
        assert_eq!(setup.total(), 2_499_550);
        assert_eq!(setup.holdings(), before);
        to = Some(new);
    }
}

#[test]
fn a_purchase_two_connections_reported_keeps_its_facts_when_one_of_them_leaves_the_account() {
    let (setup, second) = connected_again(&[600]);
    let first = setup.connection;
    setup.continue_account(setup.account, second, AGAIN);
    let sent = bought(AGAIN, "again", &[600]);
    setup.send(second, "item-2", update(sent, vec![], &[], "d1"), 2);
    assert_eq!(setup.total(), 600);
    let (_, wrong) = setup
        .correct(first, FIRST_FEED, setup.account, None)
        .unwrap();
    assert_eq!(setup.total(), 1_200);

    for _ in 0..3 {
        setup
            .correct(first, FIRST_FEED, wrong, Some(setup.account))
            .unwrap();
        assert_eq!(setup.total(), 600);
        setup
            .correct(first, FIRST_FEED, setup.account, Some(wrong))
            .unwrap();
        assert_eq!(setup.total_of(setup.account), 600);
        assert_eq!(setup.total_of(wrong), 600);
    }
}

#[test]
fn a_category_set_meanwhile_stays_with_its_purchase_unless_the_older_one_has_its_own() {
    let (setup, second, wrong) = wrong_new();
    let (older, meanwhile) = (
        add_spending_category(&setup.path, "Rent"),
        add_spending_category(&setup.path, "Hobbies"),
    );
    setup.categorize(setup.counted(setup.account, 1_500_000)[0], older);
    for amount in [1_500_000, 500_000] {
        setup.categorize(setup.counted(wrong, amount)[0], meanwhile);
    }

    setup
        .correct(second, AGAIN, wrong, Some(setup.account))
        .unwrap();

    assert_eq!(setup.category(setup.account, 1_500_000), Some(older));
    assert_eq!(setup.category(setup.account, 500_000), Some(meanwhile));
}

#[test]
fn a_category_the_account_had_before_the_feed_joined_stays_in_the_account() {
    let (setup, second) = connected_again(&[1_999_550, 450]);
    let category = add_spending_category(&setup.path, "Coffee");
    setup.categorize(setup.counted(setup.account, 450)[0], category);
    setup.continue_account(setup.account, second, AGAIN);
    let sent = bought(AGAIN, "again", &[499_550, 450]);
    setup.send(second, "item-2", update(sent, vec![], &[], "d1"), 2);

    let (_, new) = setup.correct(second, AGAIN, setup.account, None).unwrap();

    assert_eq!(setup.category(setup.account, 450), Some(category));
    assert_eq!(setup.category(new, 450), None);
}

#[test]
fn what_the_bank_withdrew_or_changed_under_the_wrong_answer_comes_back_to_the_account() {
    let changed = |amount, date: &str| Transaction {
        account_id: AGAIN.to_owned(),
        ..posted("again-1", amount, date, "SHOP")
    };
    let cases = [
        (update(vec![], vec![], &["again-1"], "d2"), 499_550),
        (
            update(vec![], vec![changed(475, "2026-12-01")], &[], "d2"),
            500_025,
        ),
        (
            update(vec![], vec![changed(450, "2026-12-02")], &[], "d2"),
            500_000,
        ),
    ];
    for (changes, card) in cases {
        let (setup, second) = wrong_continued();
        setup.send(second, "item-2", changes, 3);
        let (before, total) = (setup.holdings(), setup.total());
        assert_eq!(
            total,
            1_999_550 + card,
            "the account's own 4.50 is not counted"
        );

        let (_, new) = setup.correct(second, AGAIN, setup.account, None).unwrap();
        assert_eq!(setup.total_of(setup.account), 2_000_000);
        assert_eq!(setup.total_of(new), card);

        setup
            .correct(second, AGAIN, new, Some(setup.account))
            .unwrap();
        assert_eq!(setup.total(), total);
        assert_eq!(setup.holdings(), before);

        setup
            .correct(second, AGAIN, setup.account, Some(new))
            .unwrap();
        assert_eq!(setup.total_of(setup.account), 2_000_000);
        assert_eq!(setup.total_of(new), card);
    }
}

#[test]
fn a_category_set_under_the_wrong_answer_stays_through_a_change_back_and_a_change() {
    let (setup, second) = wrong_continued();
    let category = add_spending_category(&setup.path, "Coffee");
    setup.categorize(setup.counted(setup.account, 450)[0], category);

    let (_, new) = setup.correct(second, AGAIN, setup.account, None).unwrap();
    for _ in 0..2 {
        assert_eq!(setup.category(new, 450), Some(category));
        setup
            .correct(second, AGAIN, new, Some(setup.account))
            .unwrap();
        assert_eq!(setup.category(setup.account, 450), Some(category));
        setup
            .correct(second, AGAIN, setup.account, Some(new))
            .unwrap();
    }
    assert_eq!(setup.category(new, 450), Some(category));
    assert_eq!(setup.total(), 2_500_000);
}

#[test]
fn an_older_feed_that_moves_takes_the_purchase_the_newer_one_withdrew_with_it() {
    let (setup, second) = wrong_continued();
    setup.send(
        second,
        "item-2",
        update(vec![], vec![], &["again-1"], "d2"),
        3,
    );
    let before = setup.holdings();
    assert_eq!(setup.total(), 2_499_100);

    let (_, new) = setup
        .correct(setup.connection, FIRST_FEED, setup.account, None)
        .unwrap();
    assert_eq!(setup.total_of(new), 2_000_000);
    assert_eq!(setup.total_of(setup.account), 499_550);

    setup
        .correct(setup.connection, FIRST_FEED, new, Some(setup.account))
        .unwrap();
    assert_eq!(setup.total(), 2_499_100);
    assert_eq!(setup.holdings(), before);
}

#[test]
fn a_purchase_two_connections_withdrew_comes_back_when_the_second_one_moves_too() {
    let (setup, second) = wrong_continued();
    setup.send(
        second,
        "item-2",
        update(vec![], vec![], &["again-1"], "d2"),
        3,
    );
    setup.remove(second, 4);
    let third = add_connection(&setup.path, "item-3", "sentinel-access-token-3");
    setup.continue_account(setup.account, third, THIRD);
    let sent = bought(THIRD, "third", &[1_999_550, 450]);
    setup.send(third, "item-3", update(sent, vec![], &[], "e1"), 5);
    setup.send(
        third,
        "item-3",
        update(vec![], vec![], &["third-1"], "e2"),
        6,
    );

    let (_, card) = setup.correct(second, AGAIN, setup.account, None).unwrap();
    assert_eq!(
        setup.total_of(setup.account),
        1_999_550,
        "the third connection withdrew the 4.50 too"
    );
    assert_eq!(setup.total_of(card), 499_550);

    let (_, other) = setup.correct(third, THIRD, setup.account, None).unwrap();
    assert_eq!(setup.total_of(setup.account), 2_000_000);
    assert_eq!(setup.total_of(card), 499_550);
    assert_eq!(setup.total_of(other), 1_999_550);
}

#[test]
fn what_a_connection_withdrew_before_the_next_one_replaced_it_stays_withdrawn_on_the_way_back() {
    let (setup, second) = connected_again(&[500]);
    setup.continue_account(setup.account, second, AGAIN);
    let sent = bought(AGAIN, "again", &[500]);
    setup.send(second, "item-2", update(sent, vec![], &[], "d1"), 2);
    setup.send(
        second,
        "item-2",
        update(vec![], vec![], &["again-0"], "d2"),
        3,
    );
    setup.remove(second, 4);
    let third = add_connection(&setup.path, "item-3", "sentinel-access-token-3");
    setup.continue_account(setup.account, third, THIRD);
    assert_eq!(setup.total(), 0);

    let (_, new) = setup.correct(second, AGAIN, setup.account, None).unwrap();
    assert_eq!(
        (setup.total_of(setup.account), setup.total_of(new)),
        (500, 0),
        "only the second connection withdrew the 5.00"
    );
    setup
        .correct(second, AGAIN, new, Some(setup.account))
        .unwrap();
    assert_eq!(setup.total(), 0);
}

#[test]
fn a_withdrawal_that_came_after_a_repair_ends_only_the_replaced_feeds_report_on_the_way_back() {
    let (setup, second) = connected_again(&[500]);
    setup.continue_account(setup.account, second, AGAIN);
    let sent = bought(AGAIN, "again", &[500]);
    setup.send(second, "item-2", update(sent, vec![], &[], "d1"), 2);
    setup.continue_account(setup.account, second, THIRD);
    setup.send(
        second,
        "item-2",
        update(vec![], vec![], &["again-0"], "d2"),
        3,
    );
    assert_eq!(setup.total(), 500);

    let (_, new) = setup.correct(second, AGAIN, setup.account, None).unwrap();
    assert_eq!(
        (setup.total_of(setup.account), setup.total_of(new)),
        (500, 0)
    );
    setup
        .correct(second, AGAIN, new, Some(setup.account))
        .unwrap();
    assert_eq!(setup.total(), 500);
}

#[test]
fn a_purchase_withdrawn_by_the_connection_that_stays_does_not_come_back() {
    let (setup, second) = wrong_continued();
    setup.remove(second, 3);
    let third = add_connection(&setup.path, "item-3", "sentinel-access-token-3");
    setup.continue_account(setup.account, third, THIRD);
    let sent = bought(THIRD, "third", &[1_999_550, 450]);
    setup.send(third, "item-3", update(sent, vec![], &[], "e1"), 4);
    setup.send(
        third,
        "item-3",
        update(vec![], vec![], &["third-1"], "e2"),
        5,
    );

    let (_, card) = setup.correct(second, AGAIN, setup.account, None).unwrap();

    assert_eq!(setup.total_of(setup.account), 1_999_550);
    assert_eq!(setup.total_of(card), 500_000);
}

#[test]
fn a_purchase_stays_withdrawn_when_both_feeds_move_to_a_third_account() {
    let (setup, second) = wrong_continued();
    setup.send(
        second,
        "item-2",
        update(vec![], vec![], &["again-1"], "d2"),
        3,
    );

    let (_, right) = setup.correct(second, AGAIN, setup.account, None).unwrap();
    assert_eq!(setup.total(), 2_499_550);
    setup
        .correct(setup.connection, FIRST_FEED, setup.account, Some(right))
        .unwrap();

    assert_eq!(setup.total_of(setup.account), 0);
    assert_eq!(setup.total_of(right), 2_499_100);
}

#[test]
fn a_link_that_only_moved_to_another_copy_is_not_taken_for_a_withdrawn_one() {
    let (setup, second) = connected_again(&[450, 450]);
    setup.continue_account(setup.account, second, AGAIN);
    let sent = bought(AGAIN, "again", &[450, 450]);
    setup.send(second, "item-2", update(sent, vec![], &[], "d1"), 2);
    setup.import(&[450]);
    setup.send(
        second,
        "item-2",
        update(vec![], vec![], &["again-0"], "d2"),
        3,
    );
    let before = setup.holdings();
    assert_eq!(setup.total(), 450);

    let (_, new) = setup.correct(second, AGAIN, setup.account, None).unwrap();
    assert_eq!(setup.total_of(setup.account), 900);
    assert_eq!(setup.total_of(new), 450);

    setup
        .correct(second, AGAIN, new, Some(setup.account))
        .unwrap();
    assert_eq!(setup.total(), 450);
    assert_eq!(setup.holdings(), before);
}

#[test]
fn a_purchase_the_bank_withdrew_under_a_wrong_new_no_longer_counts() {
    let (setup, second, wrong) = posted_again(&[2_000]);
    setup.send(
        second,
        "item-2",
        update(vec![], vec![], &["again-0"], "d2"),
        3,
    );
    let before = setup.holdings();
    assert_eq!(setup.total(), 2_000);

    setup
        .correct(second, AGAIN, wrong, Some(setup.account))
        .unwrap();
    assert_eq!(setup.total(), 0);

    setup
        .correct(second, AGAIN, setup.account, Some(wrong))
        .unwrap();
    assert_eq!(setup.total_of(setup.account), 2_000);
    assert_eq!(setup.holdings(), before);
}

#[test]
fn a_purchase_withdrawn_and_sent_again_under_a_wrong_new_counts_as_the_bank_last_said() {
    for amount in [2_000, 2_300] {
        let (setup, second, wrong) = posted_again(&[2_000]);
        let sent = vec![sent_by(AGAIN, "again-new", amount)];
        setup.send(
            second,
            "item-2",
            update(sent, vec![], &["again-0"], "d2"),
            3,
        );
        let before = setup.holdings();

        setup
            .correct(second, AGAIN, wrong, Some(setup.account))
            .unwrap();
        assert_eq!(setup.total(), amount);

        setup
            .correct(second, AGAIN, setup.account, Some(wrong))
            .unwrap();
        assert_eq!(setup.total_of(setup.account), 2_000);
        assert_eq!(setup.total_of(wrong), amount);
        assert_eq!(setup.holdings(), before);
    }
}

#[test]
fn a_withdrawal_under_a_wrong_new_ends_one_of_two_equal_purchases() {
    let (setup, second, wrong) = posted_again(&[450, 450]);
    setup.send(
        second,
        "item-2",
        update(vec![], vec![], &["again-0"], "d2"),
        3,
    );

    setup
        .correct(second, AGAIN, wrong, Some(setup.account))
        .unwrap();

    assert_eq!(setup.total(), 450);
}

#[test]
fn a_pending_purchase_that_posts_with_a_tip_under_a_wrong_new_counts_once() {
    let waiting = |feed: &str, id: &str| Transaction {
        account_id: feed.to_owned(),
        ..pending(id, 2_000, "2026-12-02", "SHOP")
    };
    let setup = setup();
    setup.describe(setup.account, "First Bank", "1111");
    let first = update(vec![waiting(FIRST_FEED, "old-0")], vec![], &[], "c1");
    setup.send(setup.connection, "item-1", first, 0);
    setup.remove(setup.connection, 1);
    let second = add_connection(&setup.path, "item-2", "sentinel-access-token-2");
    let wrong = add_account(&setup.path, second, AGAIN);
    let again = update(vec![waiting(AGAIN, "again-0")], vec![], &[], "d1");
    setup.send(second, "item-2", again, 2);
    let posting = Transaction {
        pending_transaction_id: Some("again-0".to_owned()),
        ..sent_by(AGAIN, "again-1", 2_300)
    };
    setup.send(
        second,
        "item-2",
        update(vec![posting], vec![], &["again-0"], "d2"),
        3,
    );

    setup
        .correct(second, AGAIN, wrong, Some(setup.account))
        .unwrap();

    assert_eq!(setup.total(), 2_300);
    assert_eq!(setup.total_of(setup.account), 2_300);
}

#[test]
fn a_purchase_the_bank_changed_under_a_wrong_new_counts_once_as_changed() {
    for (amount, date) in [
        (2_300, "2026-12-01"),
        (2_000, "2026-12-02"),
        (2_300, "2026-12-02"),
    ] {
        let (setup, second, wrong) = posted_again(&[2_000]);
        let changed = Transaction {
            account_id: AGAIN.to_owned(),
            ..posted("again-0", amount, date, "SHOP")
        };
        setup.send(
            second,
            "item-2",
            update(vec![], vec![changed], &[], "d2"),
            3,
        );
        let before = setup.holdings();
        assert_eq!(setup.total(), 2_000 + amount);

        setup
            .correct(second, AGAIN, wrong, Some(setup.account))
            .unwrap();
        assert_eq!(setup.total(), amount);

        setup
            .correct(second, AGAIN, setup.account, Some(wrong))
            .unwrap();
        assert_eq!(setup.total_of(setup.account), 2_000);
        assert_eq!(setup.total_of(wrong), amount);
        assert_eq!(setup.holdings(), before);
    }
}

#[test]
fn a_purchase_withdrawn_and_reported_again_under_its_identifier_was_not_withdrawn() {
    let (setup, second, wrong) = posted_again(&[450, 450]);
    setup.send(
        second,
        "item-2",
        update(vec![], vec![], &["again-0"], "d2"),
        3,
    );
    let sent = vec![sent_by(AGAIN, "again-0", 450)];
    setup.send(second, "item-2", update(sent, vec![], &[], "d3"), 4);

    setup
        .correct(second, AGAIN, wrong, Some(setup.account))
        .unwrap();

    assert_eq!(setup.total(), 900);
}

#[test]
fn an_older_feed_that_joins_later_does_not_bring_back_what_the_newer_one_withdrew() {
    let (setup, second, right) = posted_again(&[2_000]);
    setup.send(
        second,
        "item-2",
        update(vec![], vec![], &["again-0"], "d2"),
        3,
    );
    assert_eq!(setup.total(), 2_000);

    setup
        .correct(setup.connection, FIRST_FEED, setup.account, Some(right))
        .unwrap();

    assert_eq!(setup.total(), 0);
}

#[test]
fn a_removed_feed_with_only_a_withdrawn_purchase_moves_and_moves_back() {
    let (setup, second) = connected_again(&[450]);
    setup.continue_account(setup.account, second, AGAIN);
    let sent = bought(AGAIN, "again", &[450]);
    setup.send(second, "item-2", update(sent, vec![], &[], "d1"), 2);
    setup.send(
        second,
        "item-2",
        update(vec![], vec![], &["again-0"], "d2"),
        3,
    );
    setup.remove(second, 4);
    let third = add_connection(&setup.path, "item-3", "sentinel-access-token-3");
    let live = add_account(&setup.path, third, THIRD);
    assert_eq!(setup.total(), 0);

    setup
        .correct(second, AGAIN, setup.account, Some(live))
        .unwrap();
    assert_eq!(setup.total_of(setup.account), 450);
    let (_, other) = setup
        .correct(setup.connection, FIRST_FEED, setup.account, None)
        .unwrap();
    setup
        .correct(setup.connection, FIRST_FEED, other, Some(setup.account))
        .unwrap();
    assert_eq!(setup.total_of(setup.account), 450);

    setup
        .correct(second, AGAIN, live, Some(setup.account))
        .unwrap();
    assert_eq!(setup.total(), 0);
}

#[test]
fn a_pending_purchase_follows_the_feed() {
    let (setup, second, wrong) = wrong_new();
    let waiting = Transaction {
        account_id: AGAIN.to_owned(),
        ..pending("waiting", 700, "2026-12-02", "SHOP")
    };
    let posting = Transaction {
        pending_transaction_id: Some("waiting".to_owned()),
        ..sent_by(AGAIN, "posting", 700)
    };
    setup.send(
        second,
        "item-2",
        update(vec![waiting], vec![], &[], "d2"),
        3,
    );

    setup
        .correct(second, AGAIN, wrong, Some(setup.account))
        .unwrap();
    let row = transactions(&setup.path).pop().unwrap();
    assert_eq!(
        (row.account, row.amount, row.state.as_str()),
        (setup.account, 700, "pending")
    );
    assert_eq!(setup.total(), 2_000_000);

    setup.send(
        second,
        "item-2",
        update(vec![posting], vec![], &["waiting"], "d3"),
        4,
    );
    assert_eq!(setup.total(), 2_000_700);
}

#[test]
fn a_sync_at_the_same_time_gives_the_same_totals_in_either_order() {
    for sync_first in [true, false] {
        let (setup, second, wrong) = wrong_new();
        let (account, from) = (
            setup.account,
            connection(&setup.path, second).cursor.clone(),
        );
        let sync = || {
            let more = update(bought(AGAIN, "more", &[700]), vec![], &[], "d2");
            setup
                .database
                .apply_changes(second, "item-2".to_owned(), from.clone(), more, now(3))
        };
        let correct = || {
            let batch = NewBatch {
                actor: Actor::Owner,
                operation: Operation::CorrectAccount,
                now: now(3),
            };
            setup.database.write(batch, Mode::Save, move |journal| {
                journal.correct_account(second, AGAIN, wrong, Some(account))
            })
        };
        let (synced, corrected) = if sync_first {
            let synced = sync();
            (synced, correct())
        } else {
            let corrected = correct();
            (sync(), corrected)
        };
        synced.blocking_recv().unwrap().unwrap();
        corrected.blocking_recv().unwrap().unwrap();
        assert_eq!(setup.total(), 2_000_700, "sync first: {sync_first}");
        assert_eq!(setup.total_of(account), 2_000_700);
    }
}

#[test]
fn a_withdrawal_at_the_same_time_leaves_the_account_whole_in_either_order() {
    for sync_first in [true, false] {
        let (setup, second) = wrong_continued();
        let withdraw = || update(vec![], vec![], &["again-1"], "d2");
        if sync_first {
            setup.send(second, "item-2", withdraw(), 3);
        }
        let (_, new) = setup.correct(second, AGAIN, setup.account, None).unwrap();
        if !sync_first {
            setup.send(second, "item-2", withdraw(), 3);
        }
        assert_eq!(setup.total_of(setup.account), 2_000_000);
        assert_eq!(setup.total_of(new), 499_550);
    }
}

#[test]
fn a_refused_bank_transaction_stays_open_with_its_reason() {
    let (setup, second, wrong) = wrong_new();
    let unknown = sent_by("account-unknown", "unknown-1", 100);
    setup.send(
        second,
        "item-2",
        update(vec![unknown], vec![], &[], "d2"),
        3,
    );
    let before = refusals(&setup.path);
    assert_eq!(before.len(), 1);
    assert_eq!(before[0].resolution, None);

    setup
        .correct(second, AGAIN, wrong, Some(setup.account))
        .unwrap();

    assert_eq!(refusals(&setup.path), before);
}

#[test]
fn the_same_answer_again_writes_no_batch() {
    let (setup, second, wrong) = wrong_new();
    setup
        .correct(second, AGAIN, wrong, Some(setup.account))
        .unwrap();
    let written = batches(&setup.path).len();
    let again = setup
        .correct(second, AGAIN, wrong, Some(setup.account))
        .unwrap();
    assert_eq!(again, (None, setup.account));
    let again = setup
        .correct(second, AGAIN, setup.account, Some(setup.account))
        .unwrap();
    assert_eq!(again, (None, setup.account));
    assert_eq!(batches(&setup.path).len(), written);
}

#[test]
fn an_account_only_this_feed_ever_reported_is_already_the_new_one() {
    let (setup, second, wrong) = wrong_new();
    let written = batches(&setup.path).len();
    assert_eq!(
        setup.correct(second, AGAIN, wrong, None).unwrap(),
        (None, wrong)
    );
    assert_eq!(batches(&setup.path).len(), written);
}

#[test]
fn a_choice_that_cannot_stand_is_refused_and_changes_nothing() {
    let (setup, second, wrong) = wrong_new();
    setup.describe(wrong, "First Bank", "2222");
    let live = add_account(&setup.path, second, SAVINGS);
    setup.describe(live, "First Bank", "3333");
    let elsewhere = add_account(&setup.path, setup.connection, "account-elsewhere");
    setup.describe(elsewhere, "Second Bank", "1111");
    let (before, accounts) = (setup.holdings(), account_rows(&setup.path));
    let written = batches(&setup.path).len();

    let refused = |connection, account, from, to| {
        let error = setup.correct(connection, account, from, to).unwrap_err();
        assert_eq!(setup.holdings(), before);
        assert_eq!(account_rows(&setup.path), accounts);
        assert_eq!(batches(&setup.path).len(), written);
        error
    };
    let old = Some(setup.account);
    assert!(matches!(
        refused(second, AGAIN, wrong, Some(elsewhere)),
        StorageError::AccountOfAnotherBank
    ));
    assert!(matches!(
        refused(second, AGAIN, wrong, Some(live)),
        StorageError::AccountReportedAlready
    ));
    assert!(matches!(
        refused(second, AGAIN, live, old),
        StorageError::BankAccountChanged
    ));
    assert!(matches!(
        refused(second, "account-unknown", wrong, old),
        StorageError::BankAccountChanged
    ));
    assert!(matches!(
        refused(second, AGAIN, wrong, Some(AccountId(999))),
        StorageError::AccountNotFound
    ));
    assert!(matches!(
        refused(ConnectionId(999), AGAIN, wrong, old),
        StorageError::ConnectionNotFound
    ));
}

#[test]
fn a_repeated_new_answer_makes_no_second_account() {
    let (setup, second) = wrong_continued();
    setup.correct(second, AGAIN, setup.account, None).unwrap();
    let error = setup
        .correct(second, AGAIN, setup.account, None)
        .unwrap_err();
    assert!(matches!(error, StorageError::BankAccountChanged));
    assert_eq!(account_rows(&setup.path).len(), 2);
}

#[test]
fn a_repeated_new_answer_for_a_removed_connection_makes_no_second_account() {
    let (setup, _) = wrong_continued();
    let (_, new) = setup
        .correct(setup.connection, FIRST_FEED, setup.account, None)
        .unwrap();
    let accounts = account_rows(&setup.path);

    let (batch, again) = setup
        .correct(setup.connection, FIRST_FEED, new, None)
        .unwrap();

    assert_eq!((batch, again), (None, new));
    assert_eq!(account_rows(&setup.path), accounts);
}

#[test]
fn the_owners_undo_refuses_a_correction_and_names_the_command() {
    let (setup, second, wrong) = wrong_new();
    let (batch, _) = setup
        .correct(second, AGAIN, wrong, Some(setup.account))
        .unwrap();
    let batch = batch.unwrap();
    let error = setup
        .owner(Operation::Undo, move |journal| journal.owner_undo(batch))
        .unwrap_err();
    let StorageError::BatchNotUndoable { reason, .. } = error else {
        panic!("a correction is not undoable: {error:?}");
    };
    assert!(reason.contains("bagang bank accounts"));
    assert_eq!(setup.total(), 2_000_000);
}

#[test]
fn the_list_names_each_account_of_the_bank_and_what_it_may_belong_to() {
    let (setup, second) = connected_again(&[1_000]);
    let elsewhere = add_account(&setup.path, setup.connection, "account-elsewhere");
    setup.describe(elsewhere, "Second Bank", "1111");
    let answered = NewAccount {
        provider_account: AGAIN.to_owned(),
        name: "Card".to_owned(),
        institution: Some("First Bank".to_owned()),
        last_four: Some("2222".to_owned()),
        reopen: None,
    };
    let (_, card) = setup
        .owner(Operation::ConnectBank, move |journal| {
            journal.connected_account(second, &answered)
        })
        .unwrap();
    setup
        .raw()
        .execute(
            "INSERT INTO journal_entries (batch_id, account_id, field, new_value)
             SELECT created_batch_id, ?1, 'provider_account', ?2 FROM provider_connections WHERE id = ?3",
            rusqlite::params![card.0, serde_json::json!(AGAIN).to_string(), second.0],
        )
        .unwrap();
    let sent = bought(AGAIN, "again", &[1_000]);
    setup.send(second, "item-2", update(sent, vec![], &[], "d1"), 2);

    let listed = setup.listed(second).unwrap();
    let seen = |listed: &[BankAccount]| -> Vec<_> {
        listed
            .iter()
            .map(|row| {
                (
                    row.connection,
                    row.provider_account.clone(),
                    row.ended,
                    row.last_four.clone(),
                    row.account.id,
                    row.choices
                        .iter()
                        .map(|choice| choice.id)
                        .collect::<Vec<_>>(),
                )
            })
            .collect()
    };
    let last = |digits: &str| Some(digits.to_owned());
    assert_eq!(
        seen(&listed),
        [
            (
                second,
                AGAIN.to_owned(),
                false,
                last("2222"),
                card,
                vec![setup.account]
            ),
            (
                setup.connection,
                FIRST_FEED.to_owned(),
                true,
                last("1111"),
                setup.account,
                vec![card]
            ),
        ]
    );

    assert_eq!(listed[0].name, "Card");

    setup
        .correct(second, AGAIN, card, Some(setup.account))
        .unwrap();
    let listed = setup.listed(second).unwrap();
    assert_eq!(
        (listed[0].name.as_str(), listed[0].last_four.as_deref()),
        ("Card", Some("2222")),
        "the bank's own name stays when the account behind it changes"
    );
    assert_eq!(listed[0].account.id, setup.account);
    assert!(matches!(
        setup.listed(ConnectionId(999)),
        Err(StorageError::ConnectionNotFound)
    ));
}

#[test]
fn a_change_of_an_identifier_and_back_leaves_only_the_last_purchase() {
    let setup = setup();
    setup.describe(setup.account, "First Bank", "1111");
    let send = |identifier: &str, amount, withdrawn: &[&str], cursor: &str, minute| {
        let sent = vec![sent_by(FIRST_FEED, identifier, amount)];
        setup.send(
            setup.connection,
            "item-1",
            update(sent, vec![], withdrawn, cursor),
            minute,
        );
    };
    send("a", 2_300, &[], "c1", 0);
    send("b", 2_300, &["a"], "c2", 1);
    send("a", 2_000, &["b"], "c3", 2);
    let other = add_closed_account(&setup.path, "Card", "First Bank", "2222");
    assert_eq!(setup.total(), 2_000);

    setup
        .correct(setup.connection, FIRST_FEED, setup.account, Some(other))
        .unwrap();
    assert_eq!(setup.total_of(other), 2_000);

    setup
        .correct(setup.connection, FIRST_FEED, other, Some(setup.account))
        .unwrap();
    assert_eq!(setup.total(), 2_000);
}

/// The bank withdrew a purchase that the removed connection reported too, and reported it again. A correction and the correction back then make the removed connection's link live again as well: whatever ends the purchase afterwards must end that link with it.
#[test]
fn what_the_bank_says_after_a_correction_and_back_still_decides() {
    let corrected_and_back = || {
        let (setup, second) = connected_again(&[2_000]);
        setup.continue_account(setup.account, second, AGAIN);
        let send = |sent, withdrawn: &[&str], cursor: &str, minute| {
            let sent = update(sent, vec![], withdrawn, cursor);
            setup.send(second, "item-2", sent, minute);
        };
        send(bought(AGAIN, "again", &[2_000]), &[], "d1", 2);
        send(vec![], &["again-0"], "d2", 3);
        send(bought(AGAIN, "again", &[2_000]), &[], "d3", 4);
        let other = add_closed_account(&setup.path, "Card", "First Bank", "2222");
        setup
            .correct(second, AGAIN, setup.account, Some(other))
            .unwrap();
        setup
            .correct(second, AGAIN, other, Some(setup.account))
            .unwrap();
        assert_eq!(setup.holdings().len(), 2);
        assert_eq!(setup.total(), 2_000);
        (setup, second)
    };

    let (setup, second) = corrected_and_back();
    let withdrawn = update(vec![], vec![], &["again-0"], "d4");
    setup.send(second, "item-2", withdrawn, 5);
    assert_eq!(setup.total(), 0);
    setup.remove(second, 6);
    assert_eq!(setup.total(), 0);

    let (setup, second) = corrected_and_back();
    let changed = update(bought(AGAIN, "again", &[2_300]), vec![], &[], "d4");
    setup.send(second, "item-2", changed, 5);
    assert_eq!(setup.total(), 2_300);
    setup.remove(second, 6);
    assert_eq!(setup.total(), 2_300);
}

#[test]
fn a_purchase_that_comes_back_joins_the_copy_a_file_holds() {
    let setup = setup();
    setup.describe(setup.account, "First Bank", "1111");
    let sent = bought(FIRST_FEED, "old", &[2_300, 2_300]);
    setup.apply(update(sent, vec![], &[], "c1"), 0);
    let other = add_closed_account(&setup.path, "Card", "First Bank", "2222");
    let third = add_closed_account(&setup.path, "Third", "First Bank", "3333");
    setup
        .correct(setup.connection, FIRST_FEED, setup.account, Some(other))
        .unwrap();
    setup.apply(update(vec![], vec![], &["old-0"], "c2"), 1);
    setup.remove(setup.connection, 2);
    let second = add_connection(&setup.path, "item-2", "sentinel-access-token-2");
    setup.continue_account(setup.account, second, AGAIN);
    let sent = bought(AGAIN, "again", &[2_300]);
    setup.send(second, "item-2", update(sent, vec![], &[], "d1"), 3);
    let withdrawn = update(vec![], vec![], &["again-0"], "d2");
    setup.send(second, "item-2", withdrawn, 4);
    setup
        .correct(second, AGAIN, setup.account, Some(other))
        .unwrap();
    assert_eq!(setup.total_of(other), 0);
    setup.import_into_any(other, &[2_300]);

    setup.correct(second, AGAIN, other, Some(third)).unwrap();

    assert_eq!(setup.total_of(other), 2_300);
}

#[test]
fn the_category_of_an_earlier_feed_stays_when_a_later_feed_comes_and_goes() {
    let (setup, second) = connected_again(&[2_000]);
    let other = add_closed_account(&setup.path, "Card", "First Bank", "2222");
    let category = add_spending_category(&setup.path, "Food");
    setup.continue_account(setup.account, second, AGAIN);
    let sent = bought(AGAIN, "again", &[2_000]);
    setup.send(second, "item-2", update(sent, vec![], &[], "d1"), 2);
    setup.categorize(setup.counted(setup.account, 2_000)[0], category);
    setup
        .correct(setup.connection, FIRST_FEED, setup.account, Some(other))
        .unwrap();
    assert_eq!(setup.category(other, 2_000), Some(category));

    setup
        .correct(second, AGAIN, setup.account, Some(other))
        .unwrap();
    setup
        .correct(second, AGAIN, other, Some(setup.account))
        .unwrap();

    assert_eq!(setup.category(other, 2_000), Some(category));
    assert_eq!(setup.category(setup.account, 2_000), Some(category));
}

#[test]
fn a_category_set_after_a_feed_left_does_not_follow_that_feed() {
    let (setup, second) = connected_again(&[1_110]);
    let other = add_closed_account(&setup.path, "Card", "First Bank", "2222");
    let category = add_spending_category(&setup.path, "Food");
    setup.continue_account(setup.account, second, AGAIN);
    let sent = bought(AGAIN, "again", &[1_110]);
    setup.send(second, "item-2", update(sent, vec![], &[], "d1"), 2);
    setup
        .correct(setup.connection, FIRST_FEED, setup.account, Some(other))
        .unwrap();
    setup.categorize(setup.counted(setup.account, 1_110)[0], category);

    setup
        .correct(setup.connection, FIRST_FEED, other, Some(setup.account))
        .unwrap();
    setup
        .correct(setup.connection, FIRST_FEED, setup.account, Some(other))
        .unwrap();

    assert_eq!(setup.category(other, 1_110), None);
    assert_eq!(setup.category(setup.account, 1_110), Some(category));
}

#[test]
fn one_category_on_two_equal_purchases_stays_on_one_of_them() {
    let (setup, second) = connected_again(&[2_300]);
    let other = add_closed_account(&setup.path, "Card", "First Bank", "2222");
    let category = add_spending_category(&setup.path, "Food");
    setup.continue_account(setup.account, second, AGAIN);
    let sent = vec![sent_by(AGAIN, "n-1", 2_300)];
    setup.send(second, "item-2", update(sent, vec![], &[], "d1"), 2);
    setup.categorize(setup.counted(setup.account, 2_300)[0], category);
    let sent = vec![sent_by(AGAIN, "n-0", 2_300)];
    setup.send(second, "item-2", update(sent, vec![], &[], "d2"), 3);

    setup
        .correct(second, AGAIN, setup.account, Some(other))
        .unwrap();
    setup
        .correct(second, AGAIN, other, Some(setup.account))
        .unwrap();

    let counted = setup.counted(setup.account, 2_300);
    let mut categories: Vec<_> = transactions(&setup.path)
        .into_iter()
        .filter(|row| counted.contains(&row.id))
        .map(|row| row.category)
        .collect();
    categories.sort_unstable();
    assert_eq!(categories, [None, Some(category)]);
}

#[test]
fn an_account_without_a_bank_name_can_only_become_a_new_account() {
    let (setup, second, wrong) = posted_again(&[1_000]);
    setup
        .raw()
        .execute("UPDATE accounts SET institution = NULL", [])
        .unwrap();

    let listed = setup.listed(second).unwrap();
    assert!(listed.iter().all(|row| row.choices.is_empty()));
    assert!(matches!(
        setup.correct(second, AGAIN, wrong, Some(setup.account)),
        Err(StorageError::AccountOfAnotherBank)
    ));
    assert_eq!(setup.total(), 2_000);

    let (_, new) = setup.correct(second, AGAIN, wrong, None).unwrap();
    assert_eq!(setup.total_of(new), 1_000);
}

/// The account with the `amounts` of its first feed, which a repair then replaced by [`NEW_FEED`], and a closed account of the same bank.
fn repaired(amounts: &[i64]) -> (Setup, AccountId) {
    let setup = setup();
    setup.describe(setup.account, "First Bank", "1111");
    let other = add_closed_account(&setup.path, "Card", "First Bank", "2222");
    let sent = bought(FIRST_FEED, "one", amounts);
    setup.apply(update(sent, vec![], &[], "c1"), 0);
    setup.continue_account(setup.account, setup.connection, NEW_FEED);
    (setup, other)
}

#[test]
fn a_feed_that_a_repair_replaced_moves_its_purchases_and_moves_back() {
    let (setup, other) = repaired(&[1_500_000, 500_000]);
    let sent = bought(NEW_FEED, "two", &[500_000]);
    setup.apply(update(sent, vec![], &[], "c2"), 1);
    assert_eq!(setup.total(), 2_000_000);
    let (feeds, links) = (setup.feeds(), setup.holdings());

    setup
        .correct(setup.connection, FIRST_FEED, setup.account, Some(other))
        .unwrap();
    assert_eq!(setup.total_of(setup.account), 500_000);
    assert_eq!(setup.total_of(other), 2_000_000);
    assert_eq!(setup.feeds(), feeds);

    setup
        .correct(setup.connection, FIRST_FEED, other, Some(setup.account))
        .unwrap();
    assert_eq!(setup.total(), 2_000_000);
    assert_eq!(setup.holdings(), links);
}

#[test]
fn a_feed_that_a_repair_replaced_can_become_a_new_account_which_is_closed() {
    let (setup, _) = repaired(&[1_500_000, 500_000]);
    let sent = bought(NEW_FEED, "two", &[500_000]);
    setup.apply(update(sent, vec![], &[], "c2"), 1);
    let mut feeds = setup.feeds();

    let (_, new) = setup
        .correct(setup.connection, FIRST_FEED, setup.account, None)
        .unwrap();

    assert_eq!(setup.total_of(setup.account), 500_000);
    assert_eq!(setup.total_of(new), 2_000_000);
    feeds.push((true, None, None));
    assert_eq!(setup.feeds(), feeds);
}

#[test]
fn a_replaced_feed_stays_where_the_owner_put_it_when_a_newer_feed_takes_its_purchase() {
    let (setup, other) = repaired(&[610]);
    let changed = bought(NEW_FEED, "one", &[600]);
    setup.apply(update(changed, vec![], &[], "c2"), 1);
    let bank = setup.connection;

    setup
        .correct(bank, NEW_FEED, setup.account, Some(other))
        .unwrap();
    assert_eq!((setup.total(), setup.total_of(other)), (600, 600));
    let listed = setup.listed(bank).unwrap();
    let of = |feed: &str| {
        let row = listed.iter().find(|row| row.provider_account == feed);
        row.map(|row| row.account.id)
    };
    assert_eq!(of(FIRST_FEED), Some(setup.account));
    assert_eq!(of(NEW_FEED), Some(other));

    setup
        .correct(bank, FIRST_FEED, setup.account, Some(other))
        .unwrap();
    setup
        .correct(bank, NEW_FEED, other, Some(setup.account))
        .unwrap();
    assert_eq!((setup.total(), setup.total_of(other)), (600, 0));
    setup
        .correct(bank, FIRST_FEED, other, Some(setup.account))
        .unwrap();
    assert_eq!((setup.total(), setup.total_of(other)), (600, 0));
}

#[test]
fn a_replaced_feed_with_only_a_pending_purchase_is_listed_with_its_corrected_account() {
    let setup = setup();
    setup.describe(setup.account, "First Bank", "1111");
    let other = add_closed_account(&setup.path, "Card", "First Bank", "2222");
    let waiting = Transaction {
        account_id: FIRST_FEED.to_owned(),
        ..pending("waiting", 700, "2026-12-02", "SHOP")
    };
    setup.apply(update(vec![waiting], vec![], &[], "c1"), 0);
    setup.continue_account(setup.account, setup.connection, NEW_FEED);

    setup
        .correct(setup.connection, FIRST_FEED, setup.account, Some(other))
        .unwrap();

    let row = transactions(&setup.path).pop().unwrap();
    assert_eq!((row.account, row.state.as_str()), (other, "pending"));
    let listed = setup.listed(setup.connection).unwrap();
    let row = listed.iter().find(|row| row.provider_account == FIRST_FEED);
    assert_eq!(row.map(|row| row.account.id), Some(other));
}

#[test]
fn a_purchase_withdrawn_after_two_repairs_does_not_come_back() {
    let (setup, other) = repaired(&[500]);
    let again = bought(NEW_FEED, "one", &[500]);
    setup.apply(update(again, vec![], &[], "c2"), 1);
    setup.continue_account(setup.account, setup.connection, AGAIN);
    setup.apply(update(vec![], vec![], &["one-0"], "c3"), 2);
    assert_eq!(setup.total(), 0);

    setup
        .correct(setup.connection, FIRST_FEED, setup.account, Some(other))
        .unwrap();
    assert_eq!(setup.total(), 0);
    setup
        .correct(setup.connection, FIRST_FEED, other, Some(setup.account))
        .unwrap();
    assert_eq!(setup.total(), 0);
}

#[test]
fn the_answer_names_another_account_that_reported_the_same_purchase() {
    let (setup, other) = repaired(&[500]);
    let third = add_closed_account(&setup.path, "Third", "First Bank", "3333");
    let again = bought(NEW_FEED, "one", &[500]);
    setup.apply(update(again, vec![], &[], "c2"), 1);
    let bank = setup.connection;

    let (_, corrected) = setup
        .corrected(bank, NEW_FEED, setup.account, Some(other))
        .unwrap();
    assert_eq!((corrected.account, corrected.unsure), (other, vec![]));

    let (_, corrected) = setup.corrected(bank, NEW_FEED, other, Some(third)).unwrap();
    let unsure: Vec<AccountId> = corrected.unsure.iter().map(|account| account.id).collect();
    assert_eq!((corrected.account, unsure), (third, vec![setup.account]));
    assert_eq!((setup.total(), setup.total_of(third)), (500, 500));
}

#[test]
fn a_correction_leaves_an_account_that_another_live_connection_reports() {
    let setup = setup();
    setup.describe(setup.account, "First Bank", "1111");
    let sent = bought(FIRST_FEED, "one", &[1_000, 500]);
    setup.apply(update(sent, vec![], &[], "c1"), 0);
    let second = add_connection(&setup.path, "item-2", "sentinel-access-token-2");
    let wrong = add_account(&setup.path, second, AGAIN);
    let other = add_closed_account(&setup.path, "Card", "First Bank", "2222");
    let sent = bought(AGAIN, "again", &[500, 700]);
    setup.send(second, "item-2", update(sent, vec![], &[], "d1"), 1);

    setup.correct(second, AGAIN, wrong, Some(other)).unwrap();

    assert_eq!(setup.total_of(setup.account), 1_500);
    assert_eq!(setup.total_of(other), 1_200);
    assert_eq!(setup.total(), 2_700);
    let live = (false, Some(setup.connection.0), Some(FIRST_FEED.to_owned()));
    assert_eq!(setup.feeds()[0], live);
}

#[test]
fn a_category_does_not_end_on_a_second_purchase_after_the_way_back() {
    let setup = setup();
    setup.describe(setup.account, "First Bank", "1111");
    let other = add_closed_account(&setup.path, "Card", "First Bank", "2222");
    let category = add_spending_category(&setup.path, "Food");
    for (minute, amount, cursor) in [(0, 600, "c1"), (1, 610, "c2")] {
        let sent = bought(FIRST_FEED, "one", &[amount]);
        setup.apply(update(sent, vec![], &[], cursor), minute);
    }
    setup.remove(setup.connection, 2);
    let second = add_connection(&setup.path, "item-2", "sentinel-access-token-2");
    setup.continue_account(setup.account, second, AGAIN);
    let sent = bought(AGAIN, "again", &[600]);
    setup.send(second, "item-2", update(sent, vec![], &[], "d1"), 3);
    setup.categorize(setup.counted(setup.account, 600)[0], category);

    for (connection, feed) in [(second, AGAIN), (setup.connection, FIRST_FEED)] {
        setup
            .correct(connection, feed, setup.account, Some(other))
            .unwrap();
        setup
            .correct(connection, feed, other, Some(setup.account))
            .unwrap();
        assert_eq!(setup.category(setup.account, 600), Some(category));
        assert_eq!(setup.category(setup.account, 610), None);
    }
}

/// One step of the property of corrections.
#[derive(Clone, Debug)]
enum Step {
    Report(&'static str, i64),
    Withdraw(&'static str),
    Import(Vec<i64>),
    Correct,
}

fn step() -> impl Strategy<Value = Step> {
    let amount = || prop_oneof![3 => Just(500_i64), 1 => Just(600)];
    let identifier = || prop::sample::select(vec!["n-0", "n-1", "n-2"]);
    prop_oneof![
        4 => (identifier(), amount()).prop_map(|(id, amount)| Step::Report(id, amount)),
        2 => identifier().prop_map(Step::Withdraw),
        1 => prop::collection::vec(amount(), 1..3).prop_map(Step::Import),
        3 => Just(Step::Correct),
    ]
}

proptest! {
    #![proptest_config(crate::proptest_cases::config(48))]

    /// Whatever the live feed, files and the owner's corrections do in any order, the feed's purchases are counted in the account it belongs to, and the old account without the feed counts what its other sources report. A correction and the correction back give the same total, or a higher one when the feed took back a withdrawal or a change: then an equal purchase of an older feed that a sync had ended counts again. The journal replays to what is stored.
    #[test]
    fn no_order_of_corrections_syncs_and_imports_loses_a_purchase(first in 0_usize..4, steps in prop::collection::vec(step(), 1..12)) {
        let count = |amounts: &[i64], amount: i64| amounts.iter().filter(|one| **one == amount).count();
        let old = vec![500_i64; first];
        let (setup, second) = connected_again(&old);
        setup.continue_account(setup.account, second, AGAIN);
        let (mut holder, mut new) = (setup.account, None);
        let mut reported = BTreeMap::new();
        let mut others = vec![old];
        let (mut left, mut taken_back) = (Vec::new(), false);
        for (minute, step) in (2_i64..).zip(steps) {
            let cursor = format!("d{minute}");
            match step {
                Step::Report(id, amount) => {
                    if let Some(earlier) = reported.insert(id, amount).filter(|earlier| *earlier != amount) {
                        left.push((id, earlier));
                    }
                    taken_back |= left.contains(&(id, amount));
                    setup.send(second, "item-2", update(vec![sent_by(AGAIN, id, amount)], vec![], &[], &cursor), minute);
                }
                Step::Withdraw(id) => {
                    left.extend(reported.remove(id).map(|amount| (id, amount)));
                    setup.send(second, "item-2", update(vec![], vec![], &[id], &cursor), minute);
                }
                Step::Import(amounts) => {
                    setup.import_into_any(setup.account, &amounts);
                    others.push(amounts);
                }
                Step::Correct => {
                    let total = setup.total();
                    let from = holder;
                    let to = if from == setup.account { new } else { Some(setup.account) };
                    holder = setup.correct(second, AGAIN, from, to).unwrap().1;
                    if holder != from {
                        if holder != setup.account {
                            new = Some(holder);
                        }
                        setup.correct(second, AGAIN, holder, Some(from)).unwrap();
                        prop_assert!(setup.total() == total || taken_back && setup.total() > total);
                        setup.correct(second, AGAIN, from, Some(holder)).unwrap();
                    }
                }
            }
            let live: Vec<i64> = setup.holdings().into_iter().filter(|link| link.5 == AGAIN).map(|link| link.0).collect();
            prop_assert_eq!(live, vec![holder.0; reported.len()]);
            let sent: Vec<i64> = reported.values().copied().collect();
            for amount in [500, 600] {
                prop_assert!(setup.counted(holder, amount).len() >= count(&sent, amount));
                if holder != setup.account {
                    let most = others.iter().map(|source| count(source, amount)).max();
                    prop_assert_eq!(Some(setup.counted(setup.account, amount).len()), most);
                }
            }
            if others.len() == 1 {
                prop_assert_eq!(replay(path(&setup)), stored(path(&setup)));
            }
        }
    }
}

/// The identifiers under which a connection reports its purchases. Each has amounts of its own, so an amount names one purchase.
const PURCHASES: [(&str, [i64; 2]); 2] = [("n-0", [500, 510]), ("n-1", [600, 610])];

/// One step of the property of three connections.
#[derive(Clone, Debug)]
enum Statement {
    /// The live connection reports a purchase with one of its amounts, for the first time, again, or changed.
    Report(usize, usize),
    Withdraw(usize),
    /// A repair of the live connection gives its account a new identifier.
    Repair,
    /// The owner removes the live connection and connects the bank again.
    Reconnect,
    /// The owner says that a feed's account belongs to the other stored account, and then either leaves it there or takes the answer back.
    Correct(usize, bool),
    /// The owner imports a file with one purchase into one of the two accounts.
    Import(usize, i64),
}

fn statements() -> impl Strategy<Value = Vec<Statement>> {
    let step = prop_oneof![
        5 => (0..2_usize, 0..2_usize).prop_map(|(purchase, amount)| Statement::Report(purchase, amount)),
        3 => (0..2_usize).prop_map(Statement::Withdraw),
        2 => Just(Statement::Repair),
        2 => Just(Statement::Reconnect),
        6 => (0..5_usize, any::<bool>()).prop_map(|(which, stays)| Statement::Correct(which, stays)),
        1 => (0..2_usize, prop::sample::select(vec![500_i64, 510, 600, 610]))
            .prop_map(|(account, amount)| Statement::Import(account, amount)),
    ];
    prop::collection::vec(step, 4..24)
}

/// One of the bank's identifiers for the account: the place of its connection, the identifier, and the stored account the owner's answers give it.
type Answered = (usize, String, AccountId);

/// Everything each connection said of each purchase, in order: the feed that spoke and the amount, or that the purchase is gone.
type Said = BTreeMap<(usize, usize), Vec<(usize, Option<i64>)>>;

/// An account and the amount of a purchase in it.
type Counted = (i64, i64);

/// The accounts and amounts that count, with today's answers: what a file reported, and what each connection said last of a purchase, unless a later connection said the same and then something else. A withdrawal by another feed than the one that reported the purchase last ends only that connection's report: an earlier connection that said the same keeps the purchase as it was changed last (ADR-0006 decision 11). It knows nothing of links or transactions.
fn expected(feeds: &[Answered], said: &Said, imports: &[(AccountId, i64)]) -> BTreeSet<Counted> {
    let mut told: BTreeMap<(usize, usize), Vec<Option<Counted>>> = BTreeMap::new();
    for (&(connection, purchase), words) in said {
        let mut own: Vec<Option<Counted>> = Vec::new();
        let mut speaker = None;
        for &(feed, amount) in words {
            let last = own.last().copied().flatten();
            if amount.is_none() && last.is_some() && speaker != Some(feed) {
                for ((_, other), earlier) in &mut told {
                    let same = earlier
                        .last()
                        .is_some_and(|one| one.is_some() && own.contains(one));
                    if *other == purchase && same {
                        earlier.push(last);
                    }
                }
                own.clear();
            }
            own.push(amount.map(|amount| (feeds[feed].2.0, amount)));
            speaker = Some(feed);
        }
        told.insert((connection, purchase), own);
    }
    let mut counted: BTreeSet<_> = imports
        .iter()
        .map(|(account, amount)| (account.0, *amount))
        .collect();
    for ((connection, purchase), words) in &told {
        let last = words.last().copied().flatten();
        let ended = told.iter().any(|((later, other), words)| {
            later > connection
                && other == purchase
                && words.last().copied().flatten() != last
                && words.contains(&last)
        });
        if !ended {
            counted.extend(last);
        }
    }
    counted
}

/// The account and amount of each counted transaction, sorted.
fn counted_rows(setup: &Setup) -> Vec<(i64, i64)> {
    let mut counted: Vec<_> = transactions(&setup.path)
        .into_iter()
        .filter(|row| row.counted)
        .map(|row| (row.account.0, row.amount))
        .collect();
    counted.sort_unstable();
    counted
}

/// Every live provider link without the category of its transaction.
fn reports(setup: &Setup) -> Vec<Holding> {
    let mut links = setup.holdings();
    for link in &mut links {
        link.3 = None;
    }
    links
}

proptest! {
    #![proptest_config(crate::proptest_cases::config(48))]

    /// Three connections of one bank, connected one after the other and each repaired now and then, and two stored accounts. Whatever the connections report, change and withdraw, whatever files the owner imports, and however often the owner corrects the account of any feed, each account counts exactly what a simple model of those statements says. A correction and the correction back give the same totals, and every live link is there again. The bank's other account, which every sync reports too, is never touched.
    #[test]
    fn corrections_of_three_connections_count_what_each_account_was_told(steps in statements()) {
        let setup = setup();
        setup.describe(setup.account, "First Bank", "1111");
        let other = add_closed_account(&setup.path, "Card", "First Bank", "2222");
        let savings = add_closed_account(&setup.path, "Savings", "First Bank", "3333");
        setup.continue_account(savings, setup.connection, SAVINGS);
        let accounts = [setup.account, other];
        let mut connections = vec![(setup.connection, "item-1", 0)];
        let mut feeds: Vec<Answered> = vec![(0, FIRST_FEED.to_owned(), setup.account)];
        let mut said = Said::new();
        let mut imports = Vec::new();
        for (step, taken) in steps.into_iter().enumerate() {
            let minute = i64::try_from(step).unwrap();
            let last = connections.len() - 1;
            let live = feeds.len() - 1;
            let mut sent = vec![sent_by(SAVINGS, &format!("s-{step}"), 500)];
            let mut withdrawn = Vec::new();
            match taken {
                Statement::Report(purchase, amount) => {
                    let (id, amounts) = PURCHASES[purchase];
                    said.entry((last, purchase)).or_default().push((live, Some(amounts[amount])));
                    sent.push(sent_by(&feeds[live].1, id, amounts[amount]));
                }
                Statement::Withdraw(purchase) => {
                    said.entry((last, purchase)).or_default().push((live, None));
                    withdrawn.push(PURCHASES[purchase].0);
                }
                Statement::Repair => {
                    if feeds.len() < 5 {
                        let (_, _, account) = feeds[live];
                        let feed = format!("account-repaired-{live}");
                        setup.continue_account(account, connections[last].0, &feed);
                        feeds.push((last, feed, account));
                    }
                }
                Statement::Reconnect => {
                    if let Some(&item) = ["item-2", "item-3"].get(last) {
                        setup.remove(connections[last].0, minute);
                        let connection = add_connection(&setup.path, item, item);
                        let feed = format!("account-of-{item}");
                        setup.continue_account(setup.account, connection, &feed);
                        setup.continue_account(savings, connection, SAVINGS);
                        connections.push((connection, item, 0));
                        feeds.push((last + 1, feed, setup.account));
                    }
                }
                Statement::Correct(which, stays) => {
                    let which = which.min(live);
                    if said.values().flatten().any(|(feed, amount)| *feed == which && amount.is_some()) {
                        let (place, feed, from) = feeds[which].clone();
                        let connection = connections[place].0;
                        let to = if from == setup.account { other } else { setup.account };
                        let (before, links) = (counted_rows(&setup), reports(&setup));
                        setup.correct(connection, &feed, from, Some(to)).unwrap();
                        let after = counted_rows(&setup);
                        setup.correct(connection, &feed, to, Some(from)).unwrap();
                        prop_assert_eq!(counted_rows(&setup), before);
                        let again = reports(&setup);
                        prop_assert!(links.iter().all(|link| again.contains(link)));
                        if stays {
                            setup.correct(connection, &feed, from, Some(to)).unwrap();
                            prop_assert_eq!(counted_rows(&setup), after);
                            feeds[which].2 = to;
                        }
                    }
                }
                Statement::Import(account, amount) => {
                    setup.import_into_any(accounts[account], &[amount]);
                    imports.push((accounts[account], amount));
                }
            }
            let (connection, item, reported) = connections.last_mut().unwrap();
            *reported += 1;
            setup.send(*connection, item, update(sent, vec![], &withdrawn, &format!("c{step}")), minute);
            let counted: Vec<_> = counted_rows(&setup).into_iter().filter(|row| row.0 != savings.0).collect();
            let right: Vec<_> = expected(&feeds, &said, &imports).into_iter().collect();
            prop_assert_eq!(counted, right);
            let most = connections.iter().map(|(_, _, reported)| *reported).max();
            prop_assert_eq!(Some(setup.counted(savings, 500).len()), most);
        }
    }
}
