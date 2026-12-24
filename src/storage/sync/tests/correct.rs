//! The owner's correction of the stored account that a bank's account belongs to (issue #329).

use super::*;
use crate::storage::rules::Setter;
use crate::storage::sync::correct::{BankAccount, Corrected};
use crate::storage::testing::{account_rows, add_closed_account, earlier_connection, journal_feed};
use crate::storage::{Account, CategoryId, NewAccount};
use std::collections::BTreeSet;

/// The provider's identifier for the same account on the bank's second connection.
const AGAIN: &str = "account-checking-again";
/// The provider's identifier for the same account on the bank's third connection.
const THIRD: &str = "account-checking-third";
/// The account another bank reports.
const ELSEWHERE: &str = "account-elsewhere";

/// A live link: its transaction's account, amount, posted date and category, and its connection, provider account and identifier.
type Holding = (i64, i64, String, Option<i64>, i64, String, String);

/// Records `bank` as Plaid's identifier for the bank of `connection`.
fn name_bank(path: &Path, connection: ConnectionId, bank: &str) {
    Connection::open(path)
        .unwrap()
        .execute(
            "UPDATE provider_connections SET provider_institution = ?1 WHERE id = ?2",
            rusqlite::params![bank, connection.0],
        )
        .unwrap();
}

/// Adds a connection to the bank of the first one.
fn add_connection(path: &Path, provider_item: &str, access_token: &str) -> ConnectionId {
    let connection = super::add_connection(path, provider_item, access_token);
    name_bank(path, connection, "bank-1");
    connection
}

/// A new database with one connection, whose feed is journaled.
fn setup() -> Setup {
    let setup = super::setup();
    name_bank(&setup.path, setup.connection, "bank-1");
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

    /// Makes the closed `account` the one that the provider's `provider_account` of an earlier connection fed, which the owner removed. It is a connection to the bank of `like`.
    fn leave_by_an_earlier_connection(
        &self,
        account: AccountId,
        like: ConnectionId,
        provider_account: &str,
    ) {
        let earlier = earlier_connection(&self.path, account, like, provider_account);
        self.remove(earlier, 0);
    }

    /// Adds the account of a removed connection to another bank, which is called `institution`.
    fn other_bank(&self, institution: &str) -> AccountId {
        let connection = super::add_connection(&self.path, "item-elsewhere", "token-elsewhere");
        name_bank(&self.path, connection, "bank-2");
        let account = add_account(&self.path, connection, ELSEWHERE);
        self.describe(account, institution, "1111");
        let sent = bought(ELSEWHERE, "elsewhere", &[1_000]);
        self.send(
            connection,
            "item-elsewhere",
            update(sent, vec![], &[], "z1"),
            1,
        );
        self.remove(connection, 1);
        account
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

    /// Excludes a file, and returns the batch that did it.
    fn exclude(&self, import: ImportId) -> BatchId {
        let (batch, _) = self
            .owner(Operation::ExcludeImport, move |journal| {
                journal.exclude_import(import)
            })
            .unwrap();
        batch.unwrap()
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

    /// Whether each account is closed, and its feed, in the order of the accounts.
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

    /// The row that the list of `connection` shows for `provider_account`.
    fn row(&self, connection: ConnectionId, provider_account: &str) -> BankAccount {
        self.listed(connection)
            .unwrap()
            .into_iter()
            .find(|row| row.provider_account == provider_account)
            .unwrap()
    }

    /// Checks that the owner's undo refuses the correction `batch`, names the command, and changes nothing.
    fn refuses_to_undo(&self, batch: BatchId) {
        let (feeds, links, total) = (self.feeds(), self.holdings(), self.total());
        let made = batches(&self.path).len();
        let error = self
            .owner(Operation::Undo, move |journal| journal.owner_undo(batch))
            .unwrap_err();
        let StorageError::BatchNotUndoable { reason, .. } = error else {
            panic!("a correction is not undoable: {error:?}");
        };
        assert!(reason.contains("bagang bank accounts"));
        assert_eq!(
            (self.feeds(), self.holdings(), self.total()),
            (feeds, links, total)
        );
        assert_eq!(batches(&self.path).len(), made);
    }
}

/// The identifiers of `accounts`.
fn ids(accounts: &[Account]) -> Vec<AccountId> {
    accounts.iter().map(|account| account.id).collect()
}

/// An account whose first feed reported only a pending purchase of 7.00 that the bank withdrew, and a closed account of the same bank.
fn withdrawn() -> (Setup, AccountId) {
    let setup = setup();
    setup.describe(setup.account, "First Bank", "1111");
    let other = add_closed_account(&setup.path, "Card", "First Bank", "2222");
    setup.leave_by_an_earlier_connection(other, setup.connection, "account-card");
    let waiting = Transaction {
        account_id: FIRST_FEED.to_owned(),
        ..pending("waiting", 700, "2026-12-02", "SHOP")
    };
    setup.apply(update(vec![waiting], vec![], &[], "c1"), 0);
    setup.apply(update(vec![], vec![], &["waiting"], "c2"), 1);
    (setup, other)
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
fn a_purchase_only_the_corrected_feed_reported_keeps_its_transaction() {
    let (setup, second) = wrong_continued();
    let before = setup.counted(setup.account, 499_550);
    assert_eq!(before.len(), 1);
    let stored = transactions(&setup.path).len();

    let (_, new) = setup.correct(second, AGAIN, setup.account, None).unwrap();
    assert_eq!(setup.counted(new, 499_550), before);

    setup
        .correct(second, AGAIN, new, Some(setup.account))
        .unwrap();
    assert_eq!(setup.counted(setup.account, 499_550), before);
    // Only the purchase of 4.50 that both accounts reported needed a transaction of its own.
    assert_eq!(transactions(&setup.path).len(), stored + 1);
}

#[test]
fn a_correction_stores_no_second_copy_of_a_withdrawn_pending_purchase() {
    let (setup, other) = withdrawn();
    let stored: Vec<TransactionId> = transactions(&setup.path).iter().map(|row| row.id).collect();

    setup
        .correct(setup.connection, FIRST_FEED, setup.account, Some(other))
        .unwrap();

    let after: Vec<TransactionId> = transactions(&setup.path).iter().map(|row| row.id).collect();
    assert_eq!(after, stored);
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
    let elsewhere = setup.other_bank("Second Bank");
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
fn the_owners_undo_refuses_a_correction_that_moved_purchases_and_the_way_back_works() {
    let (setup, second, wrong) = wrong_new();
    let before = (setup.feeds(), setup.holdings());
    let first = setup
        .correct(second, AGAIN, wrong, Some(setup.account))
        .unwrap();
    setup.refuses_to_undo(first.0.unwrap());
    assert_eq!(setup.row(second, AGAIN).account.id, setup.account);
    assert_eq!(setup.total(), 2_000_000);

    let back = setup
        .correct(second, AGAIN, setup.account, Some(wrong))
        .unwrap();
    setup.refuses_to_undo(first.0.unwrap());
    setup.refuses_to_undo(back.0.unwrap());
    assert_eq!(setup.row(second, AGAIN).account.id, wrong);
    assert_eq!(
        (setup.feeds()[1].clone(), setup.holdings()),
        (before.0[1].clone(), before.1)
    );
    assert_eq!(setup.total(), 4_000_000);

    let sent = bought(AGAIN, "later", &[300]);
    setup.send(second, "item-2", update(sent, vec![], &[], "d2"), 5);
    assert_eq!(setup.total_of(wrong), 2_000_300);
    assert_eq!(setup.total(), 4_000_300);
}

#[test]
fn the_owners_undo_refuses_a_correction_that_moved_nothing_and_the_way_back_works() {
    let (setup, other) = withdrawn();
    let bank = setup.connection;
    let first = setup
        .correct(bank, FIRST_FEED, setup.account, Some(other))
        .unwrap();
    setup.refuses_to_undo(first.0.unwrap());
    assert_eq!(setup.row(bank, FIRST_FEED).account.id, other);
    let sent = bought(FIRST_FEED, "one", &[300]);
    setup.apply(update(sent, vec![], &[], "c3"), 5);
    assert_eq!((setup.total(), setup.total_of(other)), (300, 300));

    let back = setup
        .correct(bank, FIRST_FEED, other, Some(setup.account))
        .unwrap();
    setup.refuses_to_undo(first.0.unwrap());
    setup.refuses_to_undo(back.0.unwrap());
    assert_eq!(setup.row(bank, FIRST_FEED).account.id, setup.account);
    let sent = bought(FIRST_FEED, "two", &[400]);
    setup.apply(update(sent, vec![], &[], "c4"), 6);
    assert_eq!((setup.total(), setup.total_of(setup.account)), (700, 700));
}

#[test]
fn an_answer_that_moves_no_purchase_is_kept_for_a_replaced_feed() {
    let (setup, other) = withdrawn();
    setup.continue_account(setup.account, setup.connection, NEW_FEED);
    let (bank, feeds) = (setup.connection, setup.feeds());

    let (batch, joined) = setup
        .correct(bank, FIRST_FEED, setup.account, Some(other))
        .unwrap();
    assert!(batch.is_some(), "the owner's answer is a change");
    assert_eq!(joined, other);
    assert_eq!(setup.row(bank, FIRST_FEED).account.id, other);
    assert_eq!(setup.row(bank, NEW_FEED).account.id, setup.account);
    assert_eq!((setup.feeds(), setup.total()), (feeds, 0));

    let again = setup.correct(bank, FIRST_FEED, other, Some(other)).unwrap();
    assert_eq!(again, (None, other), "the answer in force already");
    setup
        .correct(bank, FIRST_FEED, other, Some(setup.account))
        .unwrap();
    assert_eq!(setup.row(bank, FIRST_FEED).account.id, setup.account);
}

#[test]
fn an_answer_that_moves_no_purchase_is_kept_for_a_removed_connection() {
    let (setup, _) = withdrawn();
    let bank = setup.connection;
    setup.remove(bank, 2);
    let second = add_connection(&setup.path, "item-2", "sentinel-access-token-2");
    let live = add_account(&setup.path, second, AGAIN);

    let (batch, joined) = setup
        .correct(bank, FIRST_FEED, setup.account, Some(live))
        .unwrap();

    assert!(batch.is_some());
    assert_eq!(joined, live);
    assert_eq!(setup.row(second, FIRST_FEED).account.id, live);
    assert_eq!(setup.row(second, AGAIN).account.id, live);
    let reported = (false, Some(second.0), Some(AGAIN.to_owned()));
    assert_eq!(setup.feeds().pop(), Some(reported));
}

#[test]
fn an_answer_that_moves_no_purchase_is_kept_for_a_replaced_feed_and_an_account_that_is_reported() {
    let (setup, _) = withdrawn();
    let card = add_account(&setup.path, setup.connection, "account-live-card");
    setup.continue_account(setup.account, setup.connection, NEW_FEED);
    let (bank, feeds) = (setup.connection, setup.feeds());

    let (batch, joined) = setup
        .correct(bank, FIRST_FEED, setup.account, Some(card))
        .unwrap();

    assert!(batch.is_some());
    assert_eq!(joined, card);
    assert_eq!(setup.row(bank, FIRST_FEED).account.id, card);
    assert_eq!(setup.row(bank, NEW_FEED).account.id, setup.account);
    assert_eq!((setup.feeds(), setup.total()), (feeds, 0));
}

#[test]
fn an_answer_that_moves_no_purchase_is_kept_for_a_removed_connection_and_a_closed_account() {
    let (setup, other) = withdrawn();
    let bank = setup.connection;
    setup.remove(bank, 2);
    let mut feeds = setup.feeds();

    let (batch, joined) = setup
        .correct(bank, FIRST_FEED, setup.account, Some(other))
        .unwrap();

    assert!(batch.is_some());
    assert_eq!(joined, other);
    assert_eq!(setup.row(bank, FIRST_FEED).account.id, other);
    feeds.reverse();
    assert_eq!((setup.feeds(), setup.total()), (feeds, 0));
}

#[test]
fn an_account_continued_before_the_journal_kept_names_shows_the_first_accounts_name() {
    let (setup, other) = withdrawn();
    let right = add_closed_account(&setup.path, "Another card", "First Bank", "3333");
    setup.leave_by_an_earlier_connection(right, setup.connection, "account-another");
    setup.continue_account(other, setup.connection, NEW_FEED);
    let shown = |setup: &Setup| {
        let row = setup.row(setup.connection, NEW_FEED);
        (row.name, row.last_four, row.account.id)
    };
    let (name, digits) = ("Card".to_owned(), Some("2222".to_owned()));
    assert_eq!(shown(&setup), (name.clone(), digits.clone(), other));

    setup
        .correct(setup.connection, NEW_FEED, other, Some(right))
        .unwrap();
    assert_eq!(shown(&setup), (name, digits, right));
}

#[test]
fn a_new_answer_that_moves_no_purchase_makes_one_account() {
    let (setup, _) = withdrawn();
    setup.continue_account(setup.account, setup.connection, NEW_FEED);
    let bank = setup.connection;
    let (batch, new) = setup
        .correct(bank, FIRST_FEED, setup.account, None)
        .unwrap();
    assert!(batch.is_some());
    assert_eq!(setup.row(bank, FIRST_FEED).account.id, new);
    let accounts = account_rows(&setup.path);

    let error = setup
        .correct(bank, FIRST_FEED, setup.account, None)
        .unwrap_err();
    assert!(matches!(error, StorageError::BankAccountChanged));
    let again = setup.correct(bank, FIRST_FEED, new, None).unwrap();
    assert_eq!(again, (None, new));
    assert_eq!(account_rows(&setup.path), accounts);
}

#[test]
fn a_correction_is_kept_in_a_database_of_the_last_release() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(DATABASE_FILE);
    let released = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/upgrades/v0.0.2.sqlite3");
    std::fs::copy(released, &path).unwrap();
    let Opened::Ready(database) = open(&path).unwrap() else {
        panic!("a released database is never newer");
    };
    let connection = add_connection(&path, "item-1", TOKEN);
    let account = add_account(&path, connection, FIRST_FEED);
    let setup = Setup {
        _dir: dir,
        path,
        database,
        connection,
        account,
    };
    let sent = bought(FIRST_FEED, "one", &[500]);
    setup.apply(update(sent, vec![], &[], "c1"), 0);
    setup.continue_account(account, connection, NEW_FEED);

    let (batch, new) = setup
        .correct(connection, FIRST_FEED, account, None)
        .unwrap();

    let answer: String = setup
        .raw()
        .query_row(
            "SELECT new_value FROM journal_entries WHERE batch_id = ?1 AND account_id = ?2 AND field = 'bank_account'",
            [batch.unwrap().0, new.0],
            |row| row.get(0),
        )
        .unwrap();
    let answer: serde_json::Value = serde_json::from_str(&answer).unwrap();
    assert_eq!(answer["provider_connection"], connection.0);
    assert_eq!(answer["provider_account"], FIRST_FEED);
    assert_eq!(setup.row(connection, FIRST_FEED).account.id, new);
    assert_eq!((setup.total(), setup.total_of(new)), (500, 500));
}

#[test]
fn the_account_of_a_removed_connection_s_feed_is_closed_after_a_correction() {
    let (setup, second, wrong) = wrong_new();
    setup.remove(second, 3);

    setup
        .correct(second, AGAIN, wrong, Some(setup.account))
        .unwrap();

    assert!(setup.feeds().iter().all(|(closed, ..)| *closed));
    assert_eq!(setup.row(second, AGAIN).account.id, setup.account);
    assert_eq!(setup.total(), 2_000_000);
}

#[test]
fn the_list_names_each_account_of_the_bank_and_what_it_may_belong_to() {
    let (setup, second) = connected_again(&[1_000]);
    setup.other_bank("Second Bank");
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
    setup.leave_by_an_earlier_connection(other, setup.connection, "account-card");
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
        setup.leave_by_an_earlier_connection(other, setup.connection, "account-card");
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
    setup.leave_by_an_earlier_connection(other, setup.connection, "account-card");
    let third = add_closed_account(&setup.path, "Third", "First Bank", "3333");
    setup.leave_by_an_earlier_connection(third, setup.connection, "account-savings");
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
    let category = add_spending_category(&setup.path, "Food");
    setup.continue_account(setup.account, second, AGAIN);
    let sent = bought(AGAIN, "again", &[2_000]);
    setup.send(second, "item-2", update(sent, vec![], &[], "d1"), 2);
    setup.categorize(setup.counted(setup.account, 2_000)[0], category);
    let (_, other) = setup
        .correct(setup.connection, FIRST_FEED, setup.account, None)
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
    let category = add_spending_category(&setup.path, "Food");
    setup.continue_account(setup.account, second, AGAIN);
    let sent = bought(AGAIN, "again", &[1_110]);
    setup.send(second, "item-2", update(sent, vec![], &[], "d1"), 2);
    let (_, other) = setup
        .correct(setup.connection, FIRST_FEED, setup.account, None)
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
    setup.leave_by_an_earlier_connection(other, setup.connection, "account-card");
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
fn two_banks_of_the_same_name_stay_two_banks() {
    let (setup, second, wrong) = posted_again(&[1_000]);
    let elsewhere = setup.other_bank("First Bank");
    assert_eq!(setup.total_of(elsewhere), 1_000);

    let listed = setup.listed(second).unwrap();
    assert!(listed.iter().all(|row| row.provider_account != ELSEWHERE
        && row.choices.iter().all(|choice| choice.id != elsewhere)));
    let total = setup.total();
    let error = setup
        .correct(second, AGAIN, wrong, Some(elsewhere))
        .unwrap_err();

    assert!(matches!(error, StorageError::AccountOfAnotherBank));
    assert_eq!(setup.total(), total);
    assert_eq!(setup.total_of(elsewhere), 1_000);
}

#[test]
fn a_bank_that_changed_its_name_is_still_the_same_bank() {
    let (setup, second, wrong) = posted_again(&[1_000]);
    setup.describe(wrong, "First Bank & Trust", "1111");

    let listed = setup.listed(second).unwrap();
    assert_eq!(listed.len(), 2);
    assert_eq!(listed[0].choices[0].id, setup.account);
    setup
        .correct(second, AGAIN, wrong, Some(setup.account))
        .unwrap();

    assert_eq!(setup.total(), 1_000);
}

#[test]
fn an_account_that_two_banks_reported_is_of_neither() {
    let (setup, second, wrong) = posted_again(&[1_000]);
    let elsewhere = setup.other_bank("First Bank");
    journal_feed(&setup.path, elsewhere, setup.connection, "account-joined");

    let error = setup
        .correct(second, AGAIN, wrong, Some(elsewhere))
        .unwrap_err();

    assert!(matches!(error, StorageError::AccountOfAnotherBank));
}

#[test]
fn an_account_of_a_bank_plaid_has_not_named_becomes_a_new_account_or_one_it_belonged_to() {
    let setup = super::setup();
    journal_feed(&setup.path, setup.account, setup.connection, FIRST_FEED);
    setup.describe(setup.account, "First Bank", "1111");
    setup.apply(
        update(bought(FIRST_FEED, "old", &[1_000]), vec![], &[], "c1"),
        0,
    );
    setup.remove(setup.connection, 1);
    let second = super::add_connection(&setup.path, "item-2", "sentinel-access-token-2");
    let account = setup.account;
    setup.continue_account(account, second, AGAIN);
    let sent = bought(AGAIN, "again", &[1_000]);
    setup.send(second, "item-2", update(sent, vec![], &[], "d1"), 2);
    let other = add_account(&setup.path, setup.connection, "account-other");

    let listed = setup.listed(second).unwrap();
    assert_eq!(listed.len(), 1);
    assert!(listed[0].choices.is_empty());
    assert!(matches!(
        setup.correct(second, AGAIN, account, Some(other)),
        Err(StorageError::AccountOfAnotherBank)
    ));
    assert_eq!(setup.total(), 1_000);

    let (_, new) = setup.correct(second, AGAIN, account, None).unwrap();
    assert_eq!(setup.total_of(new), 1_000);
    assert_eq!(setup.total(), 2_000);

    assert_eq!(ids(&setup.row(second, AGAIN).choices), [account]);
    assert!(matches!(
        setup.correct(second, AGAIN, new, Some(other)),
        Err(StorageError::AccountOfAnotherBank)
    ));
    setup.correct(second, AGAIN, new, Some(account)).unwrap();
    assert_eq!((setup.total(), setup.total_of(account)), (1_000, 1_000));
}

/// The account with the `amounts` of its first feed, which a repair then replaced by [`NEW_FEED`], and a closed account of the same bank.
fn repaired(amounts: &[i64]) -> (Setup, AccountId) {
    let setup = setup();
    setup.describe(setup.account, "First Bank", "1111");
    let other = add_closed_account(&setup.path, "Card", "First Bank", "2222");
    setup.leave_by_an_earlier_connection(other, setup.connection, "account-card");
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
fn a_replaced_feed_is_listed_as_ended_and_can_join_an_account_the_bank_still_reports() {
    let (setup, other) = repaired(&[1_500_000, 500_000]);
    let bank = setup.connection;
    let live = add_account(&setup.path, bank, SAVINGS);

    let (replaced, reported) = (setup.row(bank, FIRST_FEED), setup.row(bank, NEW_FEED));
    assert!(replaced.ended);
    assert_eq!(ids(&replaced.choices), [other, live]);
    assert!(!reported.ended);
    assert_eq!(ids(&reported.choices), [other]);

    let feeds = setup.feeds();
    setup
        .correct(bank, FIRST_FEED, setup.account, Some(live))
        .unwrap();
    assert_eq!(setup.total_of(live), 2_000_000);
    assert_eq!((setup.total(), setup.feeds()), (2_000_000, feeds));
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
    setup.leave_by_an_earlier_connection(other, setup.connection, "account-card");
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

/// The bank withdraws the replaced feed's report of a purchase that the new feed reports under another identifier, in the sync that brings the new report or in a later one.
#[test]
fn a_withdrawn_report_of_a_replaced_feed_does_not_come_back_when_either_feed_moves() {
    for later in [false, true] {
        for moved in [NEW_FEED, FIRST_FEED] {
            let (setup, other) = repaired(&[500]);
            let again = bought(NEW_FEED, "two", &[500]);
            if later {
                setup.apply(update(again, vec![], &[], "c2"), 1);
                setup.apply(update(vec![], vec![], &["one-0"], "c3"), 2);
            } else {
                setup.apply(update(again, vec![], &["one-0"], "c2"), 1);
            }
            assert_eq!(setup.total(), 500, "{moved}, later: {later}");

            setup
                .correct(setup.connection, moved, setup.account, Some(other))
                .unwrap();
            let stays = if moved == NEW_FEED { 0 } else { 500 };
            assert_eq!(
                (setup.total_of(setup.account), setup.total_of(other)),
                (stays, 500 - stays),
                "{moved}, later: {later}"
            );
            setup
                .correct(setup.connection, moved, other, Some(setup.account))
                .unwrap();
            assert_eq!(
                (setup.total_of(setup.account), setup.total_of(other)),
                (500, 0),
                "{moved}, later: {later}"
            );
        }
    }
}

#[test]
fn a_purchase_withdrawn_under_both_its_names_does_not_come_back_when_either_feed_moves() {
    for withdrawn in [["one-0", "two-0"], ["two-0", "one-0"]] {
        for moved in [NEW_FEED, FIRST_FEED] {
            let (setup, other) = repaired(&[500]);
            let again = bought(NEW_FEED, "two", &[500]);
            setup.apply(update(again, vec![], &[], "c2"), 1);
            setup.apply(update(vec![], vec![], &withdrawn, "c3"), 2);
            assert_eq!(setup.total(), 0, "{moved}, {withdrawn:?}");

            for (from, to) in [(setup.account, other), (other, setup.account)] {
                setup
                    .correct(setup.connection, moved, from, Some(to))
                    .unwrap();
                assert_eq!(setup.total(), 0, "{moved}, {withdrawn:?}");
            }
        }
    }
}

/// The replaced feed's report ends together with the new feed's, and the bank withdraws it by its own name in a later sync. That withdrawal is journaled once, so a correction does not bring the purchase back.
#[test]
fn a_report_withdrawn_after_it_ended_with_another_does_not_come_back_when_either_feed_moves() {
    for moved in [NEW_FEED, FIRST_FEED] {
        let (setup, other) = repaired(&[500]);
        let again = bought(NEW_FEED, "two", &[500]);
        setup.apply(update(again, vec![], &[], "c2"), 1);
        let mut withdrawals = Vec::new();
        let syncs: [&[&str]; 4] = [&["two-0"], &["two-0"], &["one-0"], &["one-0", "two-0"]];
        for (sync, minute) in syncs.into_iter().zip(2..) {
            setup.apply(update(vec![], vec![], sync, &format!("d{minute}")), minute);
            assert_eq!(setup.total(), 0, "{moved}");
            withdrawals.push(
                entries(&setup.path)
                    .iter()
                    .filter(|entry| entry.field.as_deref() == Some("removed_at"))
                    .count(),
            );
        }

        for (from, to) in [(setup.account, other), (other, setup.account)] {
            setup
                .correct(setup.connection, moved, from, Some(to))
                .unwrap();
            assert_eq!(setup.total(), 0, "{moved}");
        }
        assert_eq!(withdrawals, [2, 2, 3, 3], "a repeated one adds nothing");
    }
}

#[test]
fn the_answer_names_another_account_that_reported_the_same_purchase() {
    let (setup, other) = repaired(&[500]);
    let third = add_closed_account(&setup.path, "Third", "First Bank", "3333");
    setup.leave_by_an_earlier_connection(third, setup.connection, "account-savings");
    let again = bought(NEW_FEED, "one", &[500]);
    setup.apply(update(again, vec![], &[], "c2"), 1);
    let bank = setup.connection;

    let (_, corrected) = setup
        .corrected(bank, NEW_FEED, setup.account, Some(other))
        .unwrap();
    assert_eq!(corrected.account, other);
    assert_eq!(ids(&corrected.unsure), [setup.account]);

    let (_, corrected) = setup.corrected(bank, NEW_FEED, other, Some(third)).unwrap();
    assert_eq!(corrected.account, third);
    assert_eq!(ids(&corrected.unsure), [setup.account]);
    assert_eq!((setup.total(), setup.total_of(third)), (500, 500));
}

#[test]
fn the_answer_names_the_account_of_another_connection_that_is_still_wrong() {
    let (setup, second, wrong) = wrong_new();
    setup.remove(second, 3);
    let third = add_connection(&setup.path, "item-3", "sentinel-access-token-3");
    let last = add_account(&setup.path, third, THIRD);
    let sent = bought(THIRD, "third", &[1_500_000, 500_000]);
    setup.send(third, "item-3", update(sent, vec![], &[], "e1"), 4);
    assert_eq!(setup.total(), 6_000_000);

    let (_, corrected) = setup
        .corrected(third, THIRD, last, Some(setup.account))
        .unwrap();
    assert_eq!(setup.total(), 4_000_000);
    assert_eq!(setup.total_of(wrong), 2_000_000);
    assert_eq!(ids(&corrected.unsure), [wrong]);

    let (_, corrected) = setup
        .corrected(second, AGAIN, wrong, Some(setup.account))
        .unwrap();
    assert_eq!(setup.total(), 2_000_000);
    assert_eq!(corrected.unsure, []);
}

#[test]
fn the_answer_names_the_account_the_feed_left_when_another_connection_is_still_wrong_there() {
    let (setup, second, wrong) = wrong_new();
    setup.remove(second, 3);
    let third = add_connection(&setup.path, "item-3", "sentinel-access-token-3");
    setup.continue_account(wrong, third, THIRD);
    let sent = bought(THIRD, "third", &[1_500_000, 500_000]);
    setup.send(third, "item-3", update(sent, vec![], &[], "e1"), 4);
    assert_eq!(setup.total(), 4_000_000);

    let (_, corrected) = setup
        .corrected(second, AGAIN, wrong, Some(setup.account))
        .unwrap();
    assert_eq!(setup.total(), 4_000_000);
    assert_eq!(ids(&corrected.unsure), [wrong]);

    let (_, corrected) = setup
        .corrected(third, THIRD, wrong, Some(setup.account))
        .unwrap();
    assert_eq!(setup.total(), 2_000_000);
    assert_eq!(corrected.unsure, []);
}

#[test]
fn the_answer_names_an_account_of_a_bank_not_known_but_none_of_another_bank() {
    for (bank, named) in [(Some("bank-2"), false), (None, true)] {
        let (setup, second, wrong) = posted_again(&[1_000]);
        let third = super::add_connection(&setup.path, "item-3", "sentinel-access-token-3");
        if let Some(bank) = bank {
            name_bank(&setup.path, third, bank);
        }
        let elsewhere = add_account(&setup.path, third, ELSEWHERE);
        let sent = bought(ELSEWHERE, "elsewhere", &[1_000]);
        setup.send(third, "item-3", update(sent, vec![], &[], "e1"), 3);
        let (_, corrected) = setup
            .corrected(second, AGAIN, wrong, Some(setup.account))
            .unwrap();
        let expected = if named { vec![elsewhere] } else { vec![] };
        assert_eq!(ids(&corrected.unsure), expected, "{bank:?}");
    }
}

#[test]
fn the_answer_names_no_account_whose_purchases_differ() {
    let (setup, second, wrong) = posted_again(&[1_000]);
    let other = add_account(&setup.path, second, SAVINGS);
    let sent = bought(SAVINGS, "savings", &[999]);
    setup.send(second, "item-2", update(sent, vec![], &[], "d2"), 3);

    let (_, corrected) = setup
        .corrected(second, AGAIN, wrong, Some(setup.account))
        .unwrap();

    assert_eq!(corrected.unsure, []);
    assert_eq!((setup.total(), setup.total_of(other)), (1_999, 999));
}

#[test]
fn a_correction_leaves_an_account_that_another_live_connection_reports() {
    let setup = setup();
    setup.describe(setup.account, "First Bank", "1111");
    let sent = bought(FIRST_FEED, "one", &[1_000, 500]);
    setup.apply(update(sent, vec![], &[], "c1"), 0);
    let second = super::add_connection(&setup.path, "item-2", "sentinel-access-token-2");
    name_bank(&setup.path, second, "bank-2");
    let wrong = add_account(&setup.path, second, AGAIN);
    let other = add_closed_account(&setup.path, "Card", "First Bank", "2222");
    setup.leave_by_an_earlier_connection(other, second, "account-card");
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
    setup.leave_by_an_earlier_connection(other, setup.connection, "account-card");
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

/// The identifiers under which a connection reports its purchases, until a repair gives them other ones. Each has amounts of its own, so an amount names one purchase.
const PURCHASES: [(&str, [i64; 2]); 2] = [("n-0", [500, 510]), ("n-1", [600, 610])];

/// One step of the property of three connections.
#[derive(Clone, Copy, Debug)]
enum Statement {
    /// The live connection reports a purchase with one of its amounts, for the first time, again, or changed.
    Report(usize, usize),
    Withdraw(usize),
    /// The live connection withdraws a purchase under the identifier it had before the repair that gave it another one, and in the same sync also under its present one: not, before, or after.
    WithdrawOld(usize, Option<bool>),
    /// A repair of the live connection gives its account a new identifier, and its purchases other identifiers when set: `true` when it reports them again at once.
    Repair(Option<bool>),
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
        2 => (0..2_usize).prop_map(Statement::Withdraw),
        3 => (0..2_usize, any::<Option<bool>>()).prop_map(|(purchase, both)| Statement::WithdrawOld(purchase, both)),
        1 => prop::option::of(Just(false)).prop_map(Statement::Repair),
        2 => Just(Statement::Repair(Some(true))),
        2 => Just(Statement::Reconnect),
        6 => (0..5_usize, any::<bool>()).prop_map(|(which, stays)| Statement::Correct(which, stays)),
        1 => (0..2_usize, prop::sample::select(vec![500_i64, 510, 600, 610]))
            .prop_map(|(account, amount)| Statement::Import(account, amount)),
    ];
    // The bank withdraws a purchase under both its names in two syncs, the present name first.
    let late = (0..2_usize).prop_map(|purchase| {
        vec![
            Statement::Withdraw(purchase),
            Statement::WithdrawOld(purchase, None),
        ]
    });
    let steps = prop_oneof![22 => step.prop_map(|step| vec![step]), 3 => late];
    prop::collection::vec(steps, 4..24).prop_map(|steps| steps.concat())
}

/// One of the bank's identifiers for the account: the place of its connection, the identifier, and the stored account the owner's answers give it.
type Answered = (usize, String, AccountId);

/// Everything a connection said of each purchase under one identifier, in order: the feed that spoke and the amount, or that the purchase is gone. The first place counts the identifiers of a purchase over all connections, the oldest first.
type Said = BTreeMap<(usize, usize), Vec<(usize, Option<i64>)>>;

/// An account and the amount of a purchase in it.
type Counted = (i64, i64);

/// The accounts and amounts that count, with today's answers: what a file reported, and what was said last of a purchase under each identifier, unless the same was said under a later one and then something else. A withdrawal by another feed than the one that reported the purchase last ends only the report under that identifier: an earlier identifier under which the same was said keeps the purchase as it was changed last (ADR-0006 decision 11). It knows nothing of links or transactions.
fn expected(feeds: &[Answered], said: &Said, imports: &[(AccountId, i64)]) -> BTreeSet<Counted> {
    let mut told: BTreeMap<(usize, usize), Vec<Option<Counted>>> = BTreeMap::new();
    for (&(name, purchase), words) in said {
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
        told.insert((name, purchase), own);
    }
    let mut counted: BTreeSet<_> = imports
        .iter()
        .map(|(account, amount)| (account.0, *amount))
        .collect();
    for ((name, purchase), words) in &told {
        let last = words.last().copied().flatten();
        let ended = told.iter().any(|((later, other), words)| {
            later > name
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

    /// Three connections of one bank, connected one after the other and each repaired now and then, with or without other identifiers for the purchases, and two stored accounts. Whatever the connections report, change and withdraw, whatever files the owner imports, and however often the owner corrects the account of any feed, each account counts exactly what a simple model of those statements says. A correction and the correction back give the same totals, and every live link is there again. The bank's other account, which every sync reports too, is never touched.
    #[test]
    fn corrections_of_three_connections_count_what_each_account_was_told(steps in statements()) {
        let setup = setup();
        setup.describe(setup.account, "First Bank", "1111");
        let other = add_closed_account(&setup.path, "Card", "First Bank", "2222");
        setup.leave_by_an_earlier_connection(other, setup.connection, "account-card");
        let savings = add_closed_account(&setup.path, "Savings", "First Bank", "3333");
        setup.leave_by_an_earlier_connection(savings, setup.connection, "account-savings");
        setup.continue_account(savings, setup.connection, SAVINGS);
        let accounts = [setup.account, other];
        let mut connections = vec![(setup.connection, "item-1", 0)];
        let mut feeds: Vec<Answered> = vec![(0, FIRST_FEED.to_owned(), setup.account)];
        // What each name of the purchases adds to their identifiers.
        let mut names = vec![String::new()];
        let mut said = Said::new();
        let mut imports = Vec::new();
        for (step, taken) in steps.into_iter().enumerate() {
            let minute = i64::try_from(step).unwrap();
            let last = connections.len() - 1;
            let live = feeds.len() - 1;
            let name = names.len() - 1;
            let named = |name: usize, purchase: usize| format!("{}{}", PURCHASES[purchase].0, names[name]);
            let mut sent = vec![sent_by(SAVINGS, &format!("s-{step}"), 500)];
            let mut withdrawn = Vec::new();
            match taken {
                Statement::Report(purchase, amount) => {
                    let amount = PURCHASES[purchase].1[amount];
                    said.entry((name, purchase)).or_default().push((live, Some(amount)));
                    sent.push(sent_by(&feeds[live].1, &named(name, purchase), amount));
                }
                Statement::Withdraw(purchase) => {
                    said.entry((name, purchase)).or_default().push((live, None));
                    withdrawn.push(named(name, purchase));
                }
                Statement::WithdrawOld(purchase, both) => {
                    if !names[name].is_empty() {
                        said.entry((name - 1, purchase)).or_default().push((live, None));
                        withdrawn.push(named(name - 1, purchase));
                        if let Some(first) = both {
                            said.entry((name, purchase)).or_default().push((live, None));
                            withdrawn.insert(usize::from(!first), named(name, purchase));
                        }
                    }
                }
                Statement::Repair(renames) => {
                    if feeds.len() < 5 {
                        let (_, _, account) = feeds[live];
                        let feed = format!("account-repaired-{live}");
                        setup.continue_account(account, connections[last].0, &feed);
                        feeds.push((last, feed, account));
                        if let Some(again) = renames {
                            names.push(format!("-{live}"));
                            for (purchase, known) in PURCHASES.iter().enumerate() {
                                let last = said.get(&(name, purchase)).and_then(|words| words.last());
                                if let Some(&(_, Some(amount))) = last.filter(|_| again) {
                                    said.insert((name + 1, purchase), vec![(live + 1, Some(amount))]);
                                    let identifier = format!("{}-{live}", known.0);
                                    sent.push(sent_by(&feeds[live + 1].1, &identifier, amount));
                                }
                            }
                        }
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
                        names.push(String::new());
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
            let withdrawn: Vec<&str> = withdrawn.iter().map(String::as_str).collect();
            setup.send(*connection, item, update(sent, vec![], &withdrawn, &format!("c{step}")), minute);
            let counted: Vec<_> = counted_rows(&setup).into_iter().filter(|row| row.0 != savings.0).collect();
            let right: Vec<_> = expected(&feeds, &said, &imports).into_iter().collect();
            prop_assert_eq!(counted, right);
            let most = connections.iter().map(|(_, _, reported)| *reported).max();
            prop_assert_eq!(Some(setup.counted(savings, 500).len()), most);
        }
    }
}

/// The total before `feed` of `connection` goes from the account `from` to `to`, after that, and after the way back.
fn there_and_back(
    setup: &Setup,
    (connection, feed): (ConnectionId, &str),
    from: AccountId,
    to: AccountId,
) -> [i64; 3] {
    let before = setup.total();
    setup.correct(connection, feed, from, Some(to)).unwrap();
    let corrected = setup.total();
    setup.correct(connection, feed, to, Some(from)).unwrap();
    [before, corrected, setup.total()]
}

/// What the bank says of the purchase "q-0" of `feed`: another amount when `changed`, or else that it is gone.
fn changed_or_withdrawn(feed: &str, changed: bool, cursor: &str) -> Changes {
    if changed {
        update(vec![], bought(feed, "q", &[900]), &[], cursor)
    } else {
        update(vec![], vec![], &["q-0"], cursor)
    }
}

#[test]
fn a_statement_of_one_of_two_accounts_listed_side_by_side_leaves_the_other_ones_purchase() {
    for (changed, total) in [(false, 10_000), (true, 10_900)] {
        let setup = setup();
        let card = add_account(&setup.path, setup.connection, "account-card");
        setup.apply(
            update(bought(FIRST_FEED, "p", &[10_000]), vec![], &[], "c1"),
            0,
        );
        setup.apply(
            update(bought("account-card", "q", &[10_000]), vec![], &[], "c2"),
            1,
        );
        setup.apply(changed_or_withdrawn("account-card", changed, "c3"), 2);
        setup.continue_account(setup.account, setup.connection, "account-repaired");

        assert_eq!(
            there_and_back(&setup, (setup.connection, FIRST_FEED), setup.account, card),
            [total; 3],
            "changed: {changed}"
        );
    }
}

#[test]
fn a_statement_of_one_of_two_accounts_listed_side_by_side_is_kept_when_joining_them_is_refused() {
    for changed in [false, true] {
        let setup = setup();
        let bank = setup.connection;
        let card = add_account(&setup.path, bank, "account-card");
        let sent = update(bought(FIRST_FEED, "p", &[10_000]), vec![], &[], "c1");
        setup.apply(sent, 0);
        let sent = update(bought("account-card", "q", &[10_000]), vec![], &[], "c2");
        setup.apply(sent, 1);
        setup.apply(changed_or_withdrawn("account-card", changed, "c3"), 2);
        setup.remove(bank, 3);
        let before = (setup.holdings(), batches(&setup.path).len());

        let error = setup
            .correct(bank, FIRST_FEED, setup.account, Some(card))
            .unwrap_err();

        assert!(matches!(error, StorageError::AccountReportedAlready));
        assert_eq!((setup.holdings(), batches(&setup.path).len()), before);
    }
}

/// The first connection, and a second one of the same bank, whose name comes only once the first is removed, with the account it lists.
fn overlapping() -> (Setup, ConnectionId, AccountId) {
    let setup = setup();
    let second = super::add_connection(&setup.path, "item-2", "access-sandbox-two");
    let other = add_account(&setup.path, second, AGAIN);
    (setup, second, other)
}

#[test]
fn a_statement_made_while_another_connection_was_still_there_leaves_that_ones_purchase() {
    for (changed, total) in [(false, 10_000), (true, 10_900)] {
        for older_moves in [false, true] {
            let (setup, second, other) = overlapping();
            setup.apply(
                update(bought(FIRST_FEED, "p", &[10_000]), vec![], &[], "c1"),
                0,
            );
            let sent = update(bought(AGAIN, "q", &[10_000]), vec![], &[], "d1");
            setup.send(second, "item-2", sent, 1);
            let said = changed_or_withdrawn(AGAIN, changed, "d2");
            setup.send(second, "item-2", said, 2);
            setup.remove(setup.connection, 3);
            name_bank(&setup.path, second, "bank-1");

            let totals = if older_moves {
                let older = (setup.connection, FIRST_FEED);
                there_and_back(&setup, older, setup.account, other)
            } else {
                there_and_back(&setup, (second, AGAIN), other, setup.account)
            };
            assert_eq!(
                totals, [total; 3],
                "changed: {changed}, the older feed moves: {older_moves}"
            );
        }
    }
}

#[test]
fn a_change_made_after_another_connection_was_removed_takes_its_purchase_along() {
    let (setup, second, other) = overlapping();
    let sent = update(bought(AGAIN, "q", &[10_000]), vec![], &[], "d1");
    setup.send(second, "item-2", sent, 0);
    setup.apply(
        update(bought(FIRST_FEED, "p", &[10_000]), vec![], &[], "c1"),
        1,
    );
    setup.remove(setup.connection, 2);
    setup.send(second, "item-2", changed_or_withdrawn(AGAIN, true, "d2"), 3);
    name_bank(&setup.path, second, "bank-1");

    assert_eq!(
        there_and_back(&setup, (second, AGAIN), other, setup.account),
        [10_900, 900, 10_900]
    );
}

#[test]
fn a_purchase_changed_before_the_other_connection_was_removed_and_withdrawn_after_it_leaves_that_ones_purchase()
 {
    let (setup, second, other) = overlapping();
    let sent = update(bought(AGAIN, "q", &[10_000]), vec![], &[], "d1");
    setup.send(second, "item-2", sent, 0);
    setup.apply(
        update(bought(FIRST_FEED, "p", &[10_000]), vec![], &[], "c1"),
        1,
    );
    setup.send(second, "item-2", changed_or_withdrawn(AGAIN, true, "d2"), 2);
    setup.remove(setup.connection, 3);
    setup.send(
        second,
        "item-2",
        changed_or_withdrawn(AGAIN, false, "d3"),
        4,
    );
    name_bank(&setup.path, second, "bank-1");

    assert_eq!(
        there_and_back(&setup, (second, AGAIN), other, setup.account),
        [10_000; 3]
    );
}

/// The purchase "q-0" of `feed`, sent again as pending.
fn pending_again(feed: &str, cursor: &str) -> Changes {
    let mut sent = bought(feed, "q", &[10_000]);
    sent[0].pending = true;
    update(vec![], sent, &[], cursor)
}

/// The accounts that hold a pending purchase the bank reports.
fn accounts_with_pending(setup: &Setup) -> Vec<AccountId> {
    let raw = setup.raw();
    let mut statement = raw
        .prepare(
            "SELECT account_id FROM transactions WHERE state = 'pending' AND EXISTS (
                 SELECT 1 FROM transaction_links WHERE transaction_id = transactions.id AND removed_at IS NULL
             ) ORDER BY id",
        )
        .unwrap();
    let rows = statement.query_map([], |row| row.get(0).map(AccountId));
    rows.unwrap().collect::<Result<_, _>>().unwrap()
}

#[test]
fn a_purchase_sent_again_as_pending_leaves_the_removed_banks_one_once_corrected() {
    for older_moves in [false, true] {
        let setup = setup();
        let third = super::add_connection(&setup.path, "item-3", "access-sandbox-three");
        let other = add_account(&setup.path, third, "account-other");
        let sent = update(bought(FIRST_FEED, "p", &[10_000]), vec![], &[], "c1");
        setup.apply(sent, 0);
        setup.remove(setup.connection, 1);
        name_bank(&setup.path, third, "bank-1");
        setup.remove(third, 1);
        let second = super::add_connection(&setup.path, "item-2", "access-sandbox-two");
        name_bank(&setup.path, second, "bank-1");
        setup.continue_account(setup.account, second, AGAIN);
        let sent = update(bought(AGAIN, "q", &[10_000]), vec![], &[], "d1");
        setup.send(second, "item-2", sent, 2);
        assert_eq!(setup.total(), 10_000);
        setup.send(second, "item-2", pending_again(AGAIN, "d2"), 3);

        let (connection, feed, pending) = if older_moves {
            (setup.connection, FIRST_FEED, setup.account)
        } else {
            (second, AGAIN, other)
        };
        assert_eq!(
            there_and_back(&setup, (connection, feed), setup.account, other),
            [0, 10_000, 0],
            "the older feed moves: {older_moves}"
        );
        assert_eq!(accounts_with_pending(&setup), [setup.account]);
        setup
            .correct(connection, feed, setup.account, Some(other))
            .unwrap();
        assert_eq!(accounts_with_pending(&setup), [pending]);
        let sent = update(vec![], bought(AGAIN, "q", &[10_000]), &[], "d3");
        setup.send(second, "item-2", sent, 4);
        assert_eq!(
            [setup.total_of(setup.account), setup.total_of(other)],
            [10_000; 2],
            "the older feed moves: {older_moves}"
        );
    }
}

#[test]
fn a_purchase_sent_again_as_pending_leaves_the_replaced_accounts_one_once_corrected() {
    let setup = setup();
    let sent = update(bought(FIRST_FEED, "p", &[10_000]), vec![], &[], "c1");
    setup.apply(sent, 0);
    setup.continue_account(setup.account, setup.connection, NEW_FEED);
    let sent = update(bought(NEW_FEED, "q", &[10_000]), vec![], &[], "c2");
    setup.apply(sent, 1);
    setup.apply(pending_again(NEW_FEED, "c3"), 2);
    assert_eq!(setup.total(), 0);

    let (_, own) = setup
        .correct(setup.connection, FIRST_FEED, setup.account, None)
        .unwrap();
    assert_eq!(
        [setup.total_of(setup.account), setup.total_of(own)],
        [0, 10_000]
    );
    assert_eq!(accounts_with_pending(&setup), [setup.account]);
    setup
        .correct(setup.connection, FIRST_FEED, own, Some(setup.account))
        .unwrap();
    assert_eq!(setup.total(), 0);
}

#[test]
fn a_purchase_sent_as_pending_before_the_other_connection_was_removed_leaves_that_ones_purchase() {
    for (changed, total) in [(false, 10_000), (true, 10_900)] {
        let (setup, second, other) = overlapping();
        let sent = update(bought(FIRST_FEED, "p", &[10_000]), vec![], &[], "c1");
        setup.apply(sent, 0);
        let sent = update(bought(AGAIN, "q", &[10_000]), vec![], &[], "d1");
        setup.send(second, "item-2", sent, 1);
        setup.send(second, "item-2", pending_again(AGAIN, "d2"), 2);
        setup.remove(setup.connection, 3);
        let said = changed_or_withdrawn(AGAIN, changed, "d3");
        setup.send(second, "item-2", said, 4);
        name_bank(&setup.path, second, "bank-1");

        assert_eq!(
            there_and_back(&setup, (second, AGAIN), other, setup.account),
            [total; 3],
            "changed: {changed}"
        );
    }
}

#[test]
fn a_purchase_that_was_pending_when_its_connection_was_removed_stays_uncounted_after_a_correction()
{
    let (setup, second, other) = overlapping();
    let sent = update(bought(AGAIN, "q", &[10_000]), vec![], &[], "d1");
    setup.send(second, "item-2", sent, 0);
    setup.send(second, "item-2", pending_again(AGAIN, "d2"), 1);
    setup.remove(second, 2);
    name_bank(&setup.path, second, "bank-1");

    assert_eq!(
        there_and_back(&setup, (second, AGAIN), other, setup.account),
        [0; 3]
    );
    assert_eq!(accounts_with_pending(&setup), []);
}

#[test]
fn an_equal_purchase_of_a_second_connection_answered_as_the_replaced_account_counts_again_once_corrected()
 {
    let (setup, second, other) = overlapping();
    let sent = update(bought(FIRST_FEED, "p", &[500]), vec![], &[], "c1");
    setup.apply(sent, 0);
    setup.continue_account(other, second, "account-unused");
    setup.continue_account(setup.account, second, AGAIN);
    let sent = update(bought(AGAIN, "q", &[500]), vec![], &[], "d1");
    setup.send(second, "item-2", sent, 1);
    setup.remove(second, 2);

    assert_eq!(setup.total(), 500);
    let (_, new) = setup.correct(second, AGAIN, setup.account, None).unwrap();
    assert_eq!(setup.total(), 1_000);
    setup
        .correct(second, AGAIN, new, Some(setup.account))
        .unwrap();
    assert_eq!(setup.total(), 500);
}

#[test]
fn a_purchase_the_bank_moved_goes_with_its_later_name_and_not_with_the_account_it_left() {
    let setup = setup();
    let left = add_account(&setup.path, setup.connection, "account-left");
    let say = |feed: &str, identifier: &str, amount: i64, minute: i64| {
        let cursor = format!("c{minute}");
        let sent = vec![sent_by(feed, identifier, amount)];
        setup.apply(update(vec![], sent, &[], &cursor), minute);
    };
    let totals = || [setup.total_of(setup.account), setup.total_of(left)];

    say("account-left", "shared", 500, 0);
    say("account-left", "a", 900, 1);
    say(FIRST_FEED, "shared", 900, 2);
    assert_eq!(totals(), [900, 900]);
    setup.continue_account(setup.account, setup.connection, NEW_FEED);
    say(NEW_FEED, "b", 500, 3);
    say(NEW_FEED, "p", 900, 4);
    assert_eq!(totals(), [1_400, 900]);

    setup.apply(update(vec![], vec![], &["p"], "c5"), 5);

    assert_eq!(totals(), [500, 900]);
}

#[test]
fn a_purchase_withdrawn_under_its_later_name_first_stays_withdrawn_when_that_name_comes_and_goes() {
    let setup = setup();
    let sent = vec![sent_by(FIRST_FEED, "p", 600)];
    setup.apply(update(sent, vec![], &[], "c1"), 0);
    setup.continue_account(setup.account, setup.connection, NEW_FEED);
    let again = || vec![sent_by(NEW_FEED, "q", 600)];
    setup.apply(update(again(), vec![], &[], "c2"), 1);
    assert_eq!(setup.total(), 600);
    setup.apply(update(vec![], vec![], &["q"], "c3"), 2);
    setup.apply(update(vec![], vec![], &["p"], "c4"), 3);
    assert_eq!(setup.total(), 0);
    setup.apply(update(again(), vec![], &[], "c5"), 4);
    assert_eq!(setup.total(), 600);
    setup.continue_account(setup.account, setup.connection, "account-newest");

    setup.apply(update(vec![], vec![], &["q"], "c6"), 5);

    assert_eq!(setup.total(), 0);
}

#[test]
fn a_removed_banks_purchase_stays_when_the_next_bank_moves_replaces_and_withdraws_its_own() {
    let setup = setup();
    let sent = update(bought(FIRST_FEED, "a", &[10_000]), vec![], &[], "c1");
    setup.apply(sent, 0);
    setup.remove(setup.connection, 1);
    let second = super::add_connection(&setup.path, "item-2", "access-sandbox-two");
    name_bank(&setup.path, second, "bank-1");
    setup.continue_account(setup.account, second, AGAIN);
    let moved = add_account(&setup.path, second, "account-moved");
    let sent = update(bought(AGAIN, "p", &[10_000]), vec![], &[], "d1");
    setup.send(second, "item-2", sent, 2);
    let sent = update(vec![], bought("account-moved", "p", &[10_000]), &[], "d2");
    setup.send(second, "item-2", sent, 3);
    let (_, own) = setup.correct(second, "account-moved", moved, None).unwrap();
    setup.continue_account(own, second, "account-moved-again");
    setup.send(second, "item-2", update(vec![], vec![], &["p-0"], "d3"), 4);

    let (_, new) = setup.correct(second, AGAIN, setup.account, None).unwrap();

    assert_eq!(
        [setup.account, moved, own, new].map(|account| setup.total_of(account)),
        [10_000, 0, 0, 0]
    );
}

/// The bank reports a purchase of `cents` under `feed` and the identifier `<name>-0`, at `minute`.
fn report(setup: &Setup, feed: &str, name: &str, cents: i64, minute: i64) {
    let sent = bought(feed, name, &[cents]);
    setup.apply(update(vec![], sent, &[], &format!("c{minute}")), minute);
}

#[test]
fn a_purchase_moved_on_to_a_third_account_still_counts_where_a_replaced_feed_reported_it() {
    let setup = setup();
    let second = add_account(&setup.path, setup.connection, "account-second");
    let third = add_account(&setup.path, setup.connection, "account-third");
    report(&setup, "account-second", "p", 10_000, 0);
    report(&setup, "account-second", "q", 10_000, 1);
    report(&setup, FIRST_FEED, "q", 10_000, 2);
    setup.continue_account(setup.account, setup.connection, NEW_FEED);
    report(&setup, NEW_FEED, "again", 10_000, 3);
    report(&setup, "account-third", "again", 10_000, 4);
    let accounts = [setup.account, second, third];
    let before = accounts.map(|account| setup.total_of(account));

    let (_, new) = setup
        .correct(setup.connection, FIRST_FEED, setup.account, None)
        .unwrap();

    assert_eq!(before, [0, 10_000, 10_000]);
    assert_eq!(
        [setup.account, second, third, new].map(|account| setup.total_of(account)),
        [0, 10_000, 10_000, 10_000]
    );
}

#[test]
fn a_new_amount_reaches_a_purchase_that_moved_twice_with_a_replaced_feed_in_between() {
    let setup = setup();
    let second = add_account(&setup.path, setup.connection, "account-second");
    let third = add_account(&setup.path, setup.connection, "account-third");
    report(&setup, "account-third", "p", 10_000, 0);
    report(&setup, "account-second", "p", 10_000, 1);
    setup.continue_account(second, setup.connection, "account-second-again");
    report(&setup, "account-second-again", "again", 10_000, 2);
    report(&setup, FIRST_FEED, "again", 10_000, 3);

    report(&setup, FIRST_FEED, "again", 900, 4);

    assert_eq!(
        [setup.account, second, third].map(|account| setup.total_of(account)),
        [900, 0, 0]
    );
}

#[test]
fn a_purchase_withdrawn_under_two_names_of_replaced_feeds_stays_withdrawn_after_a_correction() {
    let setup = setup();
    let second = add_account(&setup.path, setup.connection, "account-second");
    report(&setup, "account-second", "p", 10_000, 0);
    setup.continue_account(second, setup.connection, "account-second-again");
    report(&setup, "account-second-again", "again", 10_000, 1);
    report(&setup, FIRST_FEED, "again", 10_000, 2);
    setup.continue_account(setup.account, setup.connection, NEW_FEED);
    setup.apply(update(vec![], vec![], &["again-0", "p-0"], "c3"), 3);
    setup.remove(setup.connection, 4);

    let (_, new) = setup
        .correct(setup.connection, "account-second", second, None)
        .unwrap();

    assert_eq!(
        [setup.account, second, new].map(|account| setup.total_of(account)),
        [0, 0, 0]
    );
}

#[test]
fn a_purchase_withdrawn_under_its_new_name_only_counts_again_for_the_replaced_feed_alone() {
    let setup = setup();
    let second = add_account(&setup.path, setup.connection, "account-second");
    report(&setup, FIRST_FEED, "p", 10_000, 0);
    report(&setup, "account-second", "p", 10_000, 1);
    setup.continue_account(second, setup.connection, "account-second-again");
    report(&setup, "account-second-again", "again", 10_000, 2);
    setup.apply(update(vec![], vec![], &["again-0"], "c3"), 3);
    let before = [setup.account, second].map(|account| setup.total_of(account));

    let (_, new) = setup
        .correct(setup.connection, "account-second", second, None)
        .unwrap();

    assert_eq!(before, [0, 0]);
    assert_eq!(
        [setup.account, second, new].map(|account| setup.total_of(account)),
        [0, 0, 10_000]
    );
}

#[test]
fn a_purchase_withdrawn_under_all_its_names_stays_withdrawn_after_a_correction_there_and_back() {
    let setup = setup();
    let other = add_account(&setup.path, setup.connection, "account-other");
    report(&setup, FIRST_FEED, "a", 50_000, 0);
    setup.continue_account(setup.account, setup.connection, "account-again");
    report(&setup, "account-again", "b", 50_000, 1);
    setup.continue_account(setup.account, setup.connection, "account-third");
    report(&setup, "account-third", "c", 50_000, 2);
    setup.continue_account(setup.account, setup.connection, NEW_FEED);
    report(&setup, NEW_FEED, "c", 50_000, 3);
    setup.apply(update(vec![], vec![], &["c-0"], "c4"), 4);
    setup.apply(update(vec![], vec![], &["b-0"], "c5"), 5);
    let accounts = [setup.account, other];
    let before = accounts.map(|account| setup.total_of(account));

    setup
        .correct(setup.connection, FIRST_FEED, setup.account, Some(other))
        .unwrap();
    let moved = accounts.map(|account| setup.total_of(account));
    setup
        .correct(setup.connection, FIRST_FEED, other, Some(setup.account))
        .unwrap();

    // The bank never withdrew `a`: alone in the other account it counts, and beside its later names it is the purchase that they ended.
    assert_eq!(before, [0, 0]);
    assert_eq!(moved, [0, 50_000]);
    assert_eq!(accounts.map(|account| setup.total_of(account)), [0, 0]);
}

#[test]
fn an_account_back_at_its_first_feed_counts_every_purchase_that_feed_reports() {
    let setup = setup();
    report(&setup, FIRST_FEED, "a", 10_000, 0);
    setup.continue_account(setup.account, setup.connection, NEW_FEED);
    report(&setup, NEW_FEED, "b", 10_000, 1);
    setup.continue_account(setup.account, setup.connection, FIRST_FEED);

    report(&setup, FIRST_FEED, "b", 11_000, 2);

    // The first feed reported both identifiers and withdrew neither, so they are two purchases.
    assert_eq!(setup.total_of(setup.account), 21_000);
}

#[test]
fn a_purchase_moved_there_and_back_under_a_new_name_counts_once_after_a_correction() {
    let setup = setup();
    let moved = add_account(&setup.path, setup.connection, "account-moved");
    report(&setup, "account-moved", "a", 10_000, 0);
    report(&setup, FIRST_FEED, "a", 10_000, 1);
    setup.continue_account(setup.account, setup.connection, NEW_FEED);
    report(&setup, NEW_FEED, "b", 10_000, 2);
    report(&setup, "account-moved", "b", 10_000, 3);

    let (_, new) = setup
        .correct(setup.connection, "account-moved", moved, None)
        .unwrap();

    assert_eq!(
        [setup.account, moved, new].map(|account| setup.total_of(account)),
        [0, 0, 10_000]
    );
}

#[test]
fn a_purchase_withdrawn_under_two_replaced_accounts_at_once_stays_withdrawn() {
    for gone in [["one-0", "two-0"], ["two-0", "one-0"]] {
        let (setup, card) = withdrawn();
        for (step, (feed, prefix)) in [(FIRST_FEED, "one"), (NEW_FEED, "two")]
            .into_iter()
            .enumerate()
        {
            setup.continue_account(setup.account, setup.connection, feed);
            let sent = update(bought(feed, prefix, &[300]), vec![], &[], prefix);
            setup.apply(sent, 2 + i64::try_from(step).unwrap());
        }
        assert_eq!(setup.total(), 300);
        setup.continue_account(setup.account, setup.connection, "account-repaired");
        setup.apply(update(vec![], vec![], &gone, "c5"), 5);

        for feed in [FIRST_FEED, NEW_FEED] {
            assert_eq!(
                there_and_back(&setup, (setup.connection, feed), setup.account, card),
                [0; 3],
                "{gone:?}, {feed}"
            );
        }
    }
}

#[test]
fn an_account_that_was_replaced_came_back_and_was_replaced_again_speaks_for_itself_in_between() {
    let (setup, card) = withdrawn();
    let bank = setup.connection;
    let old = update(bought(FIRST_FEED, "p", &[10_000]), vec![], &[], "c3");
    setup.apply(old, 2);
    setup.continue_account(setup.account, bank, NEW_FEED);
    let new = update(bought(NEW_FEED, "q", &[10_000]), vec![], &[], "c4");
    setup.apply(new, 3);
    assert_eq!(setup.total(), 10_000);
    setup.continue_account(setup.account, bank, FIRST_FEED);
    let changed = update(vec![], bought(FIRST_FEED, "p", &[10_900]), &[], "c5");
    setup.apply(changed, 4);
    setup.continue_account(setup.account, bank, NEW_FEED);
    assert_eq!(setup.total(), 20_900);

    for feed in [FIRST_FEED, NEW_FEED] {
        assert_eq!(
            there_and_back(&setup, (bank, feed), setup.account, card),
            [20_900; 3],
            "{feed}"
        );
    }
    setup.apply(update(vec![], vec![], &["q-0"], "c6"), 5);
    for feed in [FIRST_FEED, NEW_FEED] {
        assert_eq!(
            there_and_back(&setup, (bank, feed), setup.account, card),
            [10_900; 3],
            "{feed}"
        );
    }
}

#[test]
fn two_connections_removed_in_one_minute_keep_what_each_said_last() {
    let (setup, second, other) = overlapping();
    let sent = update(bought(FIRST_FEED, "p", &[10_000]), vec![], &[], "c1");
    setup.apply(sent, 0);
    let sent = update(bought(AGAIN, "q", &[10_000]), vec![], &[], "d1");
    setup.send(second, "item-2", sent, 1);
    let changed = changed_or_withdrawn(AGAIN, true, "d2");
    setup.send(second, "item-2", changed, 2);
    setup.remove(second, 3);
    setup.remove(setup.connection, 3);
    name_bank(&setup.path, second, "bank-1");

    for (feed, from, to) in [
        ((second, AGAIN), other, setup.account),
        ((setup.connection, FIRST_FEED), setup.account, other),
    ] {
        assert_eq!(there_and_back(&setup, feed, from, to), [10_900; 3]);
    }
}

#[test]
fn a_purchase_the_bank_moved_to_another_account_and_back_stays_where_it_is() {
    let (setup, third) = withdrawn();
    let bank = setup.connection;
    let card = add_account(&setup.path, bank, "account-live-card");
    for (minute, feed) in [(2, FIRST_FEED), (3, "account-live-card"), (4, FIRST_FEED)] {
        let sent = update(
            bought(feed, "p", &[500]),
            vec![],
            &[],
            &format!("c{minute}"),
        );
        setup.apply(sent, minute);
    }
    let totals = |setup: &Setup| [setup.account, card, third].map(|held| setup.total_of(held));
    assert_eq!(totals(&setup), [500, 0, 0]);

    setup
        .correct(bank, "account-live-card", card, Some(third))
        .unwrap();
    assert_eq!(totals(&setup), [500, 0, 0]);
    setup
        .correct(bank, "account-live-card", third, Some(card))
        .unwrap();
    assert_eq!(totals(&setup), [500, 0, 0]);
    setup
        .correct(bank, FIRST_FEED, setup.account, Some(third))
        .unwrap();
    assert_eq!(totals(&setup), [0, 0, 500]);
}

#[test]
fn a_purchase_the_bank_moved_to_a_corrected_account_moves_with_it() {
    let (setup, new) = withdrawn();
    let bank = setup.connection;
    let card = add_account(&setup.path, bank, "account-live-card");
    let sent = vec![
        sent_by(FIRST_FEED, "p-0", 10_000),
        sent_by("account-live-card", "q-0", 10_000),
    ];
    setup.apply(update(sent, vec![], &[], "c3"), 2);
    let moved = vec![sent_by(FIRST_FEED, "q-0", 10_000)];
    setup.apply(update(moved, vec![], &[], "c4"), 3);
    let totals = |setup: &Setup| [setup.account, card, new].map(|held| setup.total_of(held));
    assert_eq!(totals(&setup), [20_000, 0, 0]);

    setup
        .correct(bank, FIRST_FEED, setup.account, Some(new))
        .unwrap();
    assert_eq!(totals(&setup), [0, 0, 20_000]);
    setup
        .correct(bank, FIRST_FEED, new, Some(setup.account))
        .unwrap();
    assert_eq!(totals(&setup), [20_000, 0, 0]);
}

#[test]
fn a_purchase_the_bank_moved_to_a_wrongly_continued_account_leaves_the_removed_banks_purchase() {
    let (setup, second, _) = overlapping();
    let card = add_account(&setup.path, second, "account-live-card");
    let new = add_closed_account(&setup.path, "Card", "First Bank", "2222");
    setup.leave_by_an_earlier_connection(new, setup.connection, "account-new-card");
    setup.describe(setup.account, "First Bank", "1111");
    let sent = update(bought(FIRST_FEED, "p", &[10_000]), vec![], &[], "c1");
    setup.apply(sent, 0);
    setup.remove(setup.connection, 1);
    name_bank(&setup.path, second, "bank-1");
    setup.continue_account(setup.account, second, NEW_FEED);
    for (minute, feed) in [(2, "account-live-card"), (3, NEW_FEED)] {
        let sent = update(
            bought(feed, "q", &[10_000]),
            vec![],
            &[],
            &format!("d{minute}"),
        );
        setup.send(second, "item-2", sent, minute);
    }
    let totals = |setup: &Setup| [setup.account, card, new].map(|held| setup.total_of(held));
    assert_eq!(totals(&setup), [10_000, 0, 0]);

    setup
        .correct(second, NEW_FEED, setup.account, Some(new))
        .unwrap();
    assert_eq!(totals(&setup), [10_000, 0, 10_000]);
    setup
        .correct(second, NEW_FEED, new, Some(setup.account))
        .unwrap();
    assert_eq!(totals(&setup), [10_000, 0, 0]);
}

/// A removed bank reported 100.00 and 7.00 for the first account, which the second connection's third feed continues. The bank moved a purchase of 0.50 from the second connection's first feed to its second one, and one of 100.00 from there to the third one. Returns the second connection, the accounts of its first two feeds, and a closed account of the same bank.
fn moved_twice() -> (Setup, ConnectionId, [AccountId; 3]) {
    let (setup, second, other) = overlapping();
    let card = add_account(&setup.path, second, "account-live-card");
    let new = add_closed_account(&setup.path, "Card", "First Bank", "2222");
    setup.leave_by_an_earlier_connection(new, setup.connection, "account-new-card");
    setup.describe(setup.account, "First Bank", "1111");
    let sent = update(bought(FIRST_FEED, "r", &[10_000, 700]), vec![], &[], "c1");
    setup.apply(sent, 0);
    setup.remove(setup.connection, 1);
    name_bank(&setup.path, second, "bank-1");
    setup.continue_account(setup.account, second, NEW_FEED);
    for (minute, sent) in [
        (
            2,
            vec![
                sent_by(AGAIN, "p", 50),
                sent_by("account-live-card", "q", 10_000),
            ],
        ),
        (3, vec![sent_by(NEW_FEED, "q", 10_000)]),
        (4, vec![sent_by("account-live-card", "p", 50)]),
        (5, vec![sent_by("account-live-card", "w", 300)]),
    ] {
        let sent = update(sent, vec![], &[], &format!("d{minute}"));
        setup.send(second, "item-2", sent, minute);
    }
    (setup, second, [other, card, new])
}

#[test]
fn accounts_linked_by_two_moved_purchases_keep_their_totals_after_a_correction() {
    let (setup, second, [other, card, new]) = moved_twice();
    let totals = || [setup.account, other, card, new].map(|held| setup.total_of(held));
    assert_eq!(totals(), [10_700, 0, 350, 0]);

    for (from, to) in [(other, new), (new, other)] {
        setup.correct(second, AGAIN, from, Some(to)).unwrap();
        assert_eq!(totals(), [10_700, 0, 350, 0]);
    }
}

#[test]
fn an_account_said_again_with_a_corrected_one_keeps_its_categories_exclusions_and_undo() {
    let (setup, second, [other, card, new]) = moved_twice();
    let apart = add_account(&setup.path, second, "account-apart");
    let sent = update(bought("account-apart", "x", &[10_000]), vec![], &[], "d6");
    setup.send(second, "item-2", sent, 6);
    setup.import_into(card, &[900]);
    let excluded = setup.exclude(ImportId(1));
    let categories =
        ["Rent", "Hobbies", "Food", "Garden"].map(|name| add_spending_category(&setup.path, name));
    for (account, amount, category) in [
        (setup.account, 10_000, categories[0]),
        (card, 50, categories[1]),
        (apart, 10_000, categories[3]),
    ] {
        setup.categorize(setup.counted(account, amount)[0], category);
    }
    let (_, agent) = setup
        .owner(Operation::CreateKey, |journal| {
            journal.create_key("claude", KeyKind::Full, &[1; 32])
        })
        .unwrap();
    let (purchase, category) = (setup.counted(card, 300)[0], CategoryId(categories[2]));
    let (set, _) = setup
        .by(Actor::Agent(agent), Operation::Classify, move |journal| {
            journal.classify(purchase, category, None)
        })
        .unwrap();
    let set = set.unwrap();
    let shown = || -> Vec<_> {
        let rows = transactions(&setup.path).into_iter();
        let mut shown: Vec<_> = rows
            .filter(|row| row.counted)
            .map(|row| {
                let by = row.category_set_by.map(|batch| batch.0);
                (row.account.0, row.amount, row.category, by)
            })
            .collect();
        shown.sort_unstable();
        shown
    };
    let before = shown();
    assert_eq!(before.len(), 5);

    for (from, to) in [(other, new), (new, other)] {
        let (batch, _) = setup.correct(second, AGAIN, from, Some(to)).unwrap();
        assert_eq!(shown(), before);
        assert_every_link_is_journaled(&setup);
        let changed = journaled_accounts(&setup, batch.unwrap());
        assert!(changed.contains(&card.0));
        assert!(!changed.contains(&apart.0));
    }
    setup
        .by(Actor::Agent(agent), Operation::Undo, move |journal| {
            journal.undo(set)
        })
        .unwrap();
    setup
        .owner(Operation::Undo, move |journal| journal.owner_undo(excluded))
        .unwrap();
    assert_eq!(setup.category(card, 300), None);
    assert_eq!(setup.category(card, 50), Some(categories[1]));
    assert_eq!(setup.total_of(card), 1_250);
}

/// The accounts that `batch` journaled a change of: their own, or that of a transaction or a link in them.
fn journaled_accounts(setup: &Setup, batch: BatchId) -> BTreeSet<i64> {
    let conn = setup.raw();
    let mut statement = conn
        .prepare(
            "SELECT coalesce(entries.account_id, transactions.account_id)
             FROM journal_entries AS entries
             LEFT JOIN transaction_links AS links ON links.id = entries.transaction_link_id
             LEFT JOIN transactions ON transactions.id = coalesce(entries.transaction_id, links.transaction_id)
             WHERE entries.batch_id = ?1
                 AND coalesce(entries.account_id, transactions.account_id) IS NOT NULL",
        )
        .unwrap();
    statement
        .query_map([batch.0], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

#[test]
fn a_correction_back_also_keeps_an_account_that_a_later_move_linked() {
    let (setup, new) = withdrawn();
    let bank = setup.connection;
    let card = add_account(&setup.path, bank, "account-card-two");
    let sent = vec![
        sent_by(FIRST_FEED, "p", 10_000),
        sent_by("account-card-two", "q", 10_000),
        sent_by("account-card-two", "w", 300),
    ];
    setup.apply(update(sent, vec![], &[], "c3"), 2);
    let category = add_spending_category(&setup.path, "Rent");
    setup.categorize(setup.counted(card, 300)[0], category);
    let totals = || [setup.account, card, new].map(|held| setup.total_of(held));

    let (there, _) = setup
        .correct(bank, FIRST_FEED, setup.account, Some(new))
        .unwrap();
    assert_eq!(totals(), [0, 10_300, 10_000]);
    let moved = vec![sent_by(FIRST_FEED, "q", 10_000)];
    setup.apply(update(moved, vec![], &[], "c4"), 3);
    assert_eq!(totals(), [0, 300, 20_000]);
    let (back, _) = setup
        .correct(bank, FIRST_FEED, new, Some(setup.account))
        .unwrap();

    assert_eq!(totals(), [20_000, 300, 0]);
    assert_eq!(setup.category(card, 300), Some(category));
    let changed = [there, back].map(|batch| journaled_accounts(&setup, batch.unwrap()));
    assert_eq!(
        changed.map(|accounts| accounts.contains(&card.0)),
        [false, true]
    );
}

/// The three accounts of `chain` in this order, then the one its feed belongs to after the correction.
type Chain = [AccountId; 4];

/// A connection with three accounts, taken in the order `roles`. The bank reports a purchase for the third account and moves it to the second one, reports another for the third and moves it to the first, and reports one more for the first. `import` runs before the first move or after the last one. Returns the feed of the second account as well.
fn chain(
    roles: [usize; 3],
    early: bool,
    import: impl Fn(&Setup, &Chain),
) -> (Setup, Chain, &'static str) {
    let (setup, new) = withdrawn();
    let names = [FIRST_FEED, "account-b", "account-c"];
    let accounts = [
        setup.account,
        add_account(&setup.path, setup.connection, names[1]),
        add_account(&setup.path, setup.connection, names[2]),
    ];
    let [x, y, z] = roles.map(|role| names[role]);
    let [first, second, third] = roles.map(|role| accounts[role]);
    let chain = [first, second, third, new];
    for (step, (feed, purchase)) in [(z, "p"), (y, "p"), (z, "q"), (x, "q"), (x, "r")]
        .into_iter()
        .enumerate()
    {
        if early && step == 1 {
            import(&setup, &chain);
        }
        let sent = vec![sent_by(feed, purchase, 10_000)];
        let minute = i64::try_from(step).unwrap() + 2;
        setup.apply(update(sent, vec![], &[], &format!("m{step}")), minute);
    }
    if !early {
        import(&setup, &chain);
    }
    (setup, chain, y)
}

#[test]
fn a_correction_beside_a_chain_of_moved_purchases_loses_none() {
    for roles in [[0, 1, 2], [2, 1, 0]] {
        let (setup, accounts, feed) = chain(roles, true, |_, _| ());
        let totals = || accounts.map(|account| setup.total_of(account));
        assert_eq!(totals(), [20_000, 10_000, 0, 0]);

        setup
            .correct(setup.connection, feed, accounts[1], Some(accounts[3]))
            .unwrap();
        assert_eq!(totals(), [20_000, 0, 0, 10_000], "{roles:?}");
        setup
            .correct(setup.connection, feed, accounts[3], Some(accounts[1]))
            .unwrap();
        assert_eq!(totals(), [20_000, 10_000, 0, 0], "{roles:?}");
    }
}

#[test]
fn a_file_beside_a_chain_of_moved_purchases_counts_what_it_reports() {
    for (holder, excluded, early) in [0, 1, 2, 3]
        .into_iter()
        .flat_map(|holder| [(holder, false), (holder, true)])
        .flat_map(|(holder, excluded)| [(holder, excluded, false), (holder, excluded, true)])
    {
        let (setup, accounts, feed) = chain([0, 1, 2], early, |setup, accounts| {
            setup.import_into_any(accounts[holder], &[10_000]);
            if excluded {
                setup.exclude(ImportId(1));
            }
        });
        let totals = || accounts.map(|account| setup.total_of(account));
        // An account counts what the source that reports the most of it reports.
        let right = |mut bank: [i64; 4]| {
            if !excluded {
                bank[holder] = bank[holder].max(10_000);
            }
            bank
        };
        let case = format!("file in {holder}, excluded: {excluded}, early: {early}");
        assert_eq!(totals(), right([20_000, 10_000, 0, 0]), "{case}");

        setup
            .correct(setup.connection, feed, accounts[1], Some(accounts[3]))
            .unwrap();
        assert_eq!(totals(), right([20_000, 0, 0, 10_000]), "{case}");
        setup
            .correct(setup.connection, feed, accounts[3], Some(accounts[1]))
            .unwrap();
        assert_eq!(totals(), right([20_000, 10_000, 0, 0]), "{case}");
    }
}

/// Two accounts that one connection listed side by side, each with a purchase of 100.00 on one day, after the connection was removed. When `again`, the bank was then connected again and reports both again.
fn listed_together(again: bool) -> (Setup, AccountId) {
    let setup = setup();
    setup.describe(setup.account, "First Bank", "1111");
    let card = add_account(&setup.path, setup.connection, "account-card");
    let sent = [
        bought(FIRST_FEED, "p", &[10_000]),
        bought("account-card", "q", &[10_000]),
    ];
    setup.apply(
        update(sent.into_iter().flatten().collect(), vec![], &[], "c1"),
        0,
    );
    setup.remove(setup.connection, 1);
    if again {
        let second = add_connection(&setup.path, "item-2", "sentinel-access-token-2");
        setup.continue_account(setup.account, second, AGAIN);
        setup.continue_account(card, second, "account-card-again");
        let sent = [
            bought(AGAIN, "p", &[10_000]),
            bought("account-card-again", "q", &[10_000]),
        ];
        setup.send(
            second,
            "item-2",
            update(sent.into_iter().flatten().collect(), vec![], &[], "d1"),
            2,
        );
    }
    (setup, card)
}

#[test]
fn two_accounts_a_removed_connection_listed_never_become_one_and_the_refusal_changes_nothing() {
    for again in [false, true] {
        let (setup, card) = listed_together(again);
        let bank = setup.connection;
        let state = || {
            let entries: i64 = setup
                .raw()
                .query_row("SELECT count(*) FROM journal_entries", [], |row| row.get(0))
                .unwrap();
            let batches = batches(&setup.path).len();
            (
                setup.holdings(),
                account_rows(&setup.path),
                batches,
                entries,
            )
        };
        let before = state();
        assert_eq!(
            [setup.account, card].map(|account| setup.total_of(account)),
            [10_000, 10_000]
        );

        for (feed, from, to) in [
            (FIRST_FEED, setup.account, card),
            ("account-card", card, setup.account),
        ] {
            assert!(!ids(&setup.row(bank, feed).choices).contains(&to));
            let error = setup.correct(bank, feed, from, Some(to)).unwrap_err();
            assert!(matches!(error, StorageError::AccountReportedAlready));
            assert_eq!(state(), before);
        }
    }
}

/// The bank connected again with its two accounts answered crosswise, and that connection removed when `removed`. The bank holds 100.00 and 30.00 in the first account, and 100.00 and 7.00 in the second.
fn crossed(removed: bool) -> (Setup, ConnectionId, AccountId) {
    let setup = setup();
    setup.describe(setup.account, "First Bank", "1111");
    let card = add_account(&setup.path, setup.connection, "account-card");
    let sent = |first: &str, second: &str| {
        let sent = [
            bought(first, "p", &[10_000, 3_000]),
            bought(second, "q", &[10_000, 700]),
        ];
        update(sent.into_iter().flatten().collect(), vec![], &[], "d1")
    };
    setup.apply(sent(FIRST_FEED, "account-card"), 0);
    setup.remove(setup.connection, 1);
    let second = add_connection(&setup.path, "item-2", "sentinel-access-token-2");
    setup.continue_account(card, second, AGAIN);
    setup.continue_account(setup.account, second, "account-card-again");
    setup.send(second, "item-2", sent(AGAIN, "account-card-again"), 2);
    if removed {
        setup.remove(second, 3);
    }
    (setup, second, card)
}

#[test]
fn two_accounts_answered_crosswise_are_swapped_through_a_new_one() {
    for removed in [false, true] {
        let (setup, second, card) = crossed(removed);
        let totals = || [setup.account, card].map(|account| setup.total_of(account));
        assert_eq!(totals(), [13_700, 13_700]);
        for (feed, from, to) in [
            (AGAIN, card, setup.account),
            ("account-card-again", setup.account, card),
        ] {
            let error = setup.correct(second, feed, from, Some(to)).unwrap_err();
            assert!(matches!(error, StorageError::AccountReportedAlready));
        }

        let (_, new) = setup.correct(second, AGAIN, card, None).unwrap();
        assert_eq!((totals(), setup.total_of(new)), ([13_700, 10_700], 13_000));

        let free = setup.row(second, "account-card-again").choices;
        assert!(ids(&free).contains(&card));
        setup
            .correct(second, "account-card-again", setup.account, Some(card))
            .unwrap();
        assert_eq!((totals(), setup.total_of(new)), ([13_000, 10_700], 13_000));

        let free = setup.row(second, AGAIN).choices;
        assert!(ids(&free).contains(&setup.account));
        setup
            .correct(second, AGAIN, new, Some(setup.account))
            .unwrap();
        assert_eq!((totals(), setup.total_of(new)), ([13_000, 10_700], 0));
    }
}

#[test]
fn a_repaired_account_answered_as_new_joins_the_one_whose_identifier_it_replaced() {
    for removed in [false, true] {
        let setup = setup();
        let bank = setup.connection;
        setup.describe(setup.account, "First Bank", "1111");
        let sent = bought(FIRST_FEED, "one", &[10_000, 3_000]);
        setup.apply(update(sent, vec![], &[], "c1"), 0);
        // The bank lists the account under another identifier, so no row names the old one any more.
        setup
            .raw()
            .execute(
                "UPDATE accounts SET closed = 1, provider_connection_id = NULL, provider_account = NULL WHERE id = ?1",
                [setup.account.0],
            )
            .unwrap();
        journal_feed(&setup.path, setup.account, bank, FIRST_FEED);
        let wrong = add_account(&setup.path, bank, NEW_FEED);
        let sent = bought(NEW_FEED, "two", &[10_000, 3_000]);
        setup.apply(update(sent, vec![], &[], "c2"), 1);
        if removed {
            setup.remove(bank, 2);
        }
        assert_eq!(setup.total(), 26_000);

        assert!(ids(&setup.row(bank, NEW_FEED).choices).contains(&setup.account));
        assert_eq!(
            there_and_back(&setup, (bank, NEW_FEED), wrong, setup.account),
            [26_000, 13_000, 26_000]
        );
    }
}

#[test]
fn an_account_that_two_of_one_connection_belong_to_can_give_one_away() {
    let setup = setup();
    let bank = setup.connection;
    setup.describe(setup.account, "First Bank", "1111");
    // No correction makes this state, so the journal learns of the second account's feed only after the first one joined it.
    let card = super::add_account(&setup.path, bank, "account-card");
    let sent = [
        bought(FIRST_FEED, "p", &[10_000]),
        bought("account-card", "q", &[10_000]),
    ];
    setup.apply(
        update(sent.into_iter().flatten().collect(), vec![], &[], "c1"),
        0,
    );
    setup.remove(bank, 1);
    let second = add_connection(&setup.path, "item-2", "sentinel-access-token-2");
    journal_feed(&setup.path, card, second, AGAIN);
    setup
        .correct(bank, FIRST_FEED, setup.account, Some(card))
        .unwrap();
    journal_feed(&setup.path, card, bank, "account-card");
    let of = |feed: &str| setup.row(bank, feed).account.id;
    assert_eq!([FIRST_FEED, "account-card"].map(of), [card, card]);

    setup
        .correct(bank, FIRST_FEED, card, Some(setup.account))
        .unwrap();

    assert_eq!(
        [setup.account, card].map(|account| setup.total_of(account)),
        [10_000, 10_000]
    );
    let error = setup
        .correct(bank, FIRST_FEED, setup.account, Some(card))
        .unwrap_err();
    assert!(matches!(error, StorageError::AccountReportedAlready));
}

/// The gap that ADR-0006 decision 14 names. The replaced identifier may be an earlier one of either account, so nothing refuses the answer, and two equal purchases of the two accounts count once. No repair replaces an identifier before issue #375, which settles this case.
#[test]
fn a_replaced_account_put_with_one_the_bank_listed_beside_it_counts_equal_purchases_once() {
    let setup = setup();
    let bank = setup.connection;
    setup.describe(setup.account, "First Bank", "1111");
    let card = add_account(&setup.path, bank, "account-card");
    let sent = [
        bought(FIRST_FEED, "p", &[10_000]),
        bought("account-card", "q", &[10_000]),
    ];
    setup.apply(
        update(sent.into_iter().flatten().collect(), vec![], &[], "c1"),
        0,
    );
    setup.continue_account(setup.account, bank, NEW_FEED);

    assert_eq!(
        there_and_back(&setup, (bank, FIRST_FEED), setup.account, card),
        [20_000, 10_000, 20_000]
    );
}

/// Checks that each link that a correction added or ended has its journal entries: the journal alone gives whether it is live.
fn assert_every_link_is_journaled(setup: &Setup) {
    let conn = setup.raw();
    let differing: i64 = conn
        .query_row(
            "SELECT count(*) FROM transaction_links AS links
             WHERE NOT EXISTS (SELECT 1 FROM journal_entries WHERE transaction_link_id = links.id AND field IS NULL)
                 OR removed_at IS NOT (
                     SELECT json_extract(new_value, '$') FROM journal_entries
                     WHERE transaction_link_id = links.id AND field = 'removed_at' ORDER BY id DESC LIMIT 1
                 )",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(differing, 0);
}

/// `transaction` while it is pending.
fn waiting(transaction: Transaction) -> Transaction {
    Transaction {
        pending: true,
        ..transaction
    }
}

/// `transaction` with the date 2026-12-02 instead of 2026-12-01.
fn a_day_later(transaction: Transaction) -> Transaction {
    Transaction {
        date: day("2026-12-02"),
        ..transaction
    }
}

/// Every kind of statement a sync stores, each as the syncs of AGAIN that say it. The bank's removed connection reported 100.00, 40.00 and a refund of 25.00 on 2026-12-01.
fn kinds() -> Vec<(&'static str, Vec<Changes>)> {
    let q = |amount| sent_by(AGAIN, "q-0", amount);
    let r = |amount| sent_by(AGAIN, "r-0", amount);
    let first = || update(vec![q(10_000), r(4_000)], vec![], &[], "k1");
    let changed = |to, cursor| update(vec![], vec![to], &[], cursor);
    let gone = |cursor| update(vec![], vec![], &["q-0"], cursor);
    let replacing = |amount| Transaction {
        pending_transaction_id: Some("q-0".to_owned()),
        ..sent_by(AGAIN, "q-1", amount)
    };
    let pending = || update(vec![waiting(q(10_000)), r(4_000)], vec![], &[], "k1");
    vec![
        ("posted", vec![first()]),
        ("pending", vec![pending()]),
        ("the same again", vec![first(), changed(q(10_000), "k2")]),
        ("another amount", vec![first(), changed(q(10_900), "k2")]),
        (
            "another amount and back",
            vec![first(), changed(q(10_900), "k2"), changed(q(10_000), "k3")],
        ),
        (
            "another date alone",
            vec![first(), changed(a_day_later(q(10_000)), "k2")],
        ),
        (
            "another date and back",
            vec![
                first(),
                changed(a_day_later(q(10_000)), "k2"),
                changed(q(10_000), "k3"),
            ],
        ),
        (
            "a refund",
            vec![update(vec![q(-2_500), r(2_500)], vec![], &[], "k1")],
        ),
        (
            "a purchase that becomes a refund",
            vec![first(), changed(q(-2_500), "k2")],
        ),
        (
            "posted, now pending",
            vec![first(), changed(waiting(q(10_000)), "k2")],
        ),
        (
            "posted, pending, posted",
            vec![
                first(),
                changed(waiting(q(10_000)), "k2"),
                changed(q(10_000), "k3"),
            ],
        ),
        (
            "pending, then posted under the same identifier",
            vec![pending(), changed(q(10_000), "k2")],
        ),
        (
            "pending, then posted under a new identifier",
            vec![
                pending(),
                update(vec![replacing(10_000)], vec![], &["q-0"], "k2"),
            ],
        ),
        (
            "pending, then posted under a new identifier with another amount",
            vec![
                pending(),
                update(vec![replacing(10_900)], vec![], &["q-0"], "k2"),
            ],
        ),
        (
            "posted under a new identifier before the pending one is withdrawn",
            vec![
                pending(),
                update(vec![replacing(10_000)], vec![], &[], "k2"),
                gone("k3"),
            ],
        ),
        ("pending, then gone", vec![pending(), gone("k2")]),
        ("withdrawn", vec![first(), gone("k2")]),
        (
            "withdrawn and sent again",
            vec![first(), gone("k2"), changed(q(10_000), "k3")],
        ),
        (
            "withdrawn and sent again as pending",
            vec![first(), gone("k2"), changed(waiting(q(10_000)), "k3")],
        ),
        (
            "withdrawn and sent under another identifier in one sync",
            vec![
                first(),
                update(vec![sent_by(AGAIN, "q-1", 10_000)], vec![], &["q-0"], "k2"),
            ],
        ),
        (
            "withdrawn and sent in one sync",
            vec![first(), update(vec![], vec![q(10_900)], &["q-0"], "k2")],
        ),
        (
            "new, withdrawn in the same sync",
            vec![update(vec![q(10_000), r(4_000)], vec![], &["q-0"], "k1")],
        ),
        (
            "twice in one sync, as new and as changed",
            vec![update(
                vec![q(10_900), r(4_000)],
                vec![q(10_000)],
                &[],
                "k1",
            )],
        ),
        (
            "twice in one sync, as new",
            vec![update(
                vec![waiting(q(10_000)), r(4_000), q(10_900)],
                vec![],
                &[],
                "k1",
            )],
        ),
        (
            "two equal ones, one withdrawn",
            vec![
                update(
                    vec![q(10_000), sent_by(AGAIN, "q-1", 10_000)],
                    vec![],
                    &[],
                    "k1",
                ),
                gone("k2"),
            ],
        ),
    ]
}

/// What a live provider link reports: whether its transaction is in the first account, its amount, date and state, whether it counts, and the link's connection, provider account and identifier.
type Report = (bool, i64, Option<String>, String, bool, i64, String, String);

impl Setup {
    /// What each live provider link reports.
    fn seen(&self) -> Vec<Report> {
        let conn = self.raw();
        let mut statement = conn
            .prepare(
                "SELECT account_id = ?1, amount, posted_date, state,
                        EXISTS (SELECT 1 FROM counted_transactions WHERE counted_transactions.id = transactions.id),
                        provider_connection_id, provider_account, source_identifier
                 FROM transaction_links JOIN transactions ON transactions.id = transaction_links.transaction_id
                 WHERE provider_connection_id IS NOT NULL AND removed_at IS NULL
                 ORDER BY provider_connection_id, provider_account, source_identifier",
            )
            .unwrap();
        statement
            .query_map([self.account.0], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                    row.get(7)?,
                ))
            })
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    /// Whether each counted transaction is in the first account, with its amount and date, sorted.
    fn counts(&self) -> Vec<(bool, i64, String)> {
        let mut counts: Vec<_> = transactions(&self.path)
            .into_iter()
            .filter(|row| row.counted)
            .map(|row| (row.account == self.account, row.amount, row.posted_date))
            .collect();
        counts.sort_unstable();
        counts
    }
}

#[test]
fn every_kind_of_statement_reads_after_a_correction_as_if_it_was_made_in_the_right_account() {
    // The bank's second account, which `syncs` report: the old one again when `continued`.
    let told = |syncs: Vec<Changes>, continued: bool, removed: bool| {
        let (setup, second) = connected_again(&[10_000, 4_000, -2_500]);
        let account = if continued {
            setup.continue_account(setup.account, second, AGAIN);
            setup.account
        } else {
            add_account(&setup.path, second, AGAIN)
        };
        for (minute, changes) in (2..).zip(syncs) {
            setup.send(second, "item-2", changes, minute);
        }
        if removed {
            setup.remove(second, 9);
        }
        (setup, second, account)
    };
    for (place, (kind, _)) in kinds().into_iter().enumerate() {
        let syncs = || kinds().remove(place).1;
        for removed in [false, true] {
            for continued in [false, true] {
                let (right, ..) = told(syncs(), continued, removed);
                let (setup, second, wrong) = told(syncs(), !continued, removed);
                let before = (setup.counts(), setup.seen());
                let to = continued.then_some(setup.account);
                let (_, corrected) = setup.correct(second, AGAIN, wrong, to).unwrap();
                assert_eq!(
                    (setup.counts(), setup.seen()),
                    (right.counts(), right.seen()),
                    "{kind}, removed: {removed}, continued: {continued}"
                );
                setup
                    .correct(second, AGAIN, corrected, Some(wrong))
                    .unwrap();
                assert_eq!(
                    (setup.counts(), setup.seen()),
                    before,
                    "{kind} and back, removed: {removed}, continued: {continued}"
                );
            }
        }
    }
}

#[test]
fn a_category_set_while_a_purchase_was_pending_stays_with_its_posting_after_a_correction() {
    for corrected_before in [false, true] {
        let (setup, second) = connected_again(&[1_000]);
        let wrong = add_account(&setup.path, second, AGAIN);
        let category = add_spending_category(&setup.path, "Garden");
        let sent = waiting(sent_by(AGAIN, "q-0", 700));
        setup.send(second, "item-2", update(vec![sent], vec![], &[], "k1"), 2);
        let pending = transactions(&setup.path)
            .into_iter()
            .find(|row| row.amount == 700)
            .unwrap();
        setup.categorize(pending.id, category);
        let correct = || {
            setup
                .correct(second, AGAIN, wrong, Some(setup.account))
                .unwrap();
        };
        if corrected_before {
            correct();
        }
        let posted = Transaction {
            pending_transaction_id: Some("q-0".to_owned()),
            ..sent_by(AGAIN, "q-1", 750)
        };
        let changes = update(vec![posted], vec![], &["q-0"], "k2");
        setup.send(second, "item-2", changes, 3);
        if !corrected_before {
            correct();
        }
        assert_eq!(setup.category(setup.account, 750), Some(category));
        assert_eq!(setup.total_of(wrong), 0);
        setup
            .correct(second, AGAIN, setup.account, Some(wrong))
            .unwrap();
        assert_eq!(setup.category(wrong, 750), Some(category));
        assert_eq!(setup.total(), 1_750);
    }
}

#[test]
fn a_purchase_sent_as_pending_after_its_withdrawal_takes_the_removed_banks_one_along_again() {
    for later in [None, Some(false), Some(true)] {
        let (setup, second, other) = overlapping();
        let sent = update(bought(FIRST_FEED, "p", &[10_000]), vec![], &[], "c1");
        setup.apply(sent, 0);
        setup.remove(setup.connection, 1);
        name_bank(&setup.path, second, "bank-1");
        setup
            .correct(second, AGAIN, other, Some(setup.account))
            .unwrap();
        for (minute, changes) in (2..).zip([
            update(bought(AGAIN, "q", &[10_000]), vec![], &[], "d1"),
            pending_again(AGAIN, "d2"),
        ]) {
            setup.send(second, "item-2", changes, minute);
        }
        assert_eq!(setup.total(), 0);
        match later {
            None => {}
            Some(false) => {
                setup.send(second, "item-2", update(vec![], vec![], &["q-0"], "d3"), 4);
            }
            Some(true) => setup.remove(second, 4),
        }
        assert_eq!(setup.total(), 0);
        let account = setup.correct(second, AGAIN, setup.account, None).unwrap().1;
        assert_eq!(setup.total_of(setup.account), 10_000);
        assert_eq!(setup.total(), 10_000);
        setup
            .correct(second, AGAIN, account, Some(setup.account))
            .unwrap();
        assert_eq!(setup.total(), 0);
    }
}

/// One step of the property of accounts listed side by side.
#[derive(Clone, Copy, Debug)]
enum Beside {
    /// The bank says a feed's purchase has an amount, for the first time, again, or changed, or that it is gone. A feed that was replaced can only withdraw it, and one whose connection is removed says nothing. When this is true, the same sync first sends a pending copy of the purchase with another amount, which counts for nothing.
    Say(usize, Option<i64>, bool),
    /// The bank sends a feed's purchase as pending, for the first time or again, also after it was posted.
    Pend(usize),
    /// One sync withdraws the purchases of both feeds of the first connection, in this order or the other one.
    Withdraw([usize; 2]),
    /// The bank moves a purchase of the first connection to the other one of its two feeds, under the same identifier.
    Move(usize),
    /// A repair gives the account that names a feed another identifier: the feed ends, and its connection stays.
    Replace(usize),
    /// The account that a replaced feed belongs to gets its old identifier back, unless a live feed reports it.
    Return(usize),
    /// The second connection, before it reports anything, is answered as an account that a repair of the first one replaced the feed of: both connections are live and report one account.
    Continue(usize),
    /// The owner removes one of the two connections. Once the first is gone, Plaid names the bank of the second.
    Remove(usize),
    /// The owner says that a feed's account belongs to one of the three stored accounts, and then either leaves it there or takes the answer back.
    Correct(usize, usize, bool),
    /// The first time, a file reports a purchase of 5.00 in one of the three stored accounts. After that, the owner excludes the file, or takes the exclusion back.
    File(usize),
}

fn beside() -> impl Strategy<Value = Vec<Beside>> {
    let say = (
        0..3_usize,
        prop::sample::select(vec![
            None,
            None,
            Some(500_i64),
            Some(500),
            Some(500),
            Some(510),
            Some(-500),
        ]),
        prop::bool::weighted(0.2),
    )
        .prop_map(|(feed, amount, twice)| Beside::Say(feed, amount, twice));
    let within = prop_oneof![
        prop::sample::select(vec![[0, 1], [1, 0]]).prop_map(Beside::Withdraw),
        (0..2_usize).prop_map(Beside::Move),
    ];
    let pend = (0..3_usize).prop_map(Beside::Pend);
    let say = prop_oneof![6 => say, 2 => within, 3 => pend].boxed();
    let correct = (0..3_usize, 0..3_usize, any::<bool>())
        .prop_map(|(feed, account, stays)| Beside::Correct(feed, account, stays))
        .boxed();
    let repair = (0..3_usize, any::<bool>())
        .prop_map(|(feed, returns)| {
            if returns {
                Beside::Return(feed)
            } else {
                Beside::Replace(feed)
            }
        })
        .boxed();
    let file = (0..3_usize).prop_map(Beside::File).boxed();
    let both_live = prop::collection::vec(
        prop_oneof![9 => say.clone(), 3 => correct.clone(), 3 => repair.clone(), 1 => file.clone()],
        5..16,
    );
    let first = (0..2_usize, prop::sample::select(vec![500, 510]))
        .prop_map(|(feed, amount)| Beside::Say(feed, Some(amount), false));
    let shared = (
        prop::collection::vec(first, 1..4),
        (0..2_usize).prop_map(Beside::Continue),
    )
        .prop_map(|(first, shared)| [first, vec![shared]].concat());
    // The first feed is replaced, and the other one of its connection goes on with its account and its purchase.
    let renamed = vec![
        Beside::Say(0, Some(500), false),
        Beside::Replace(0),
        Beside::Correct(1, 0, true),
        Beside::Say(1, Some(500), false),
    ];
    let start = prop_oneof![Just(Vec::new()), shared, Just(renamed)];
    let first_gone = prop_oneof![3 => Just(0_usize), 2 => Just(1)].prop_map(Beside::Remove);
    let remove = (0..2_usize).prop_map(Beside::Remove);
    let later = prop::collection::vec(
        prop_oneof![3 => say, 6 => correct, 1 => remove, 2 => repair, 1 => file],
        4..11,
    );
    (start, both_live, first_gone, later)
        .prop_map(|(start, before, removal, after)| [start, before, vec![removal], after].concat())
}

/// What the bank said of one of the three purchases: the feed that reports it now, its amount, and whether it is pending, or that it is gone. Then which of the three feeds were replaced and which of the two connections were removed by then.
type Spoken = (usize, Option<(usize, i64, bool)>, [bool; 3], [bool; 2]);

/// A purchase that is still there: the feed that reported it last, the account it is in, its amount, and, while it is pending, the statement that said so. A pending purchase never counts, and is one with another only when that one went along with it.
type Told = (usize, AccountId, i64, Option<usize>);

/// Where the three purchases are and what their amounts are, with today's answers. A purchase goes along with an equal purchase of the same account that a statement changes, moves or withdraws when nobody spoke for its own feed any more: its connection was removed before the statement, or, on the connection that makes the statement, its feed was replaced before and it is the older name of the purchase. A withdrawal under a feed that was replaced takes nothing along. It knows nothing of links or of a correction.
fn told_beside(spoken: &[Spoken], answers: &[AccountId; 3]) -> [Option<Told>; 3] {
    let place = |purchase: usize| usize::from(purchase == 2);
    let first = |purchase: usize| spoken.iter().position(|said| said.0 == purchase);
    let mut now: [Option<Told>; 3] = [None; 3];
    for (at, &(purchase, said, replaced, removed)) in spoken.iter().enumerate() {
        let told = said
            .map(|(feed, amount, pending)| (feed, answers[feed], amount, pending.then_some(at)));
        if let Some((by, account, amount, pending)) = now[purchase]
            && (told.is_some() || !replaced[by])
        {
            for other in (0..3).filter(|other| *other != purchase) {
                let Some((feed, held, equal, waiting)) = now[other] else {
                    continue;
                };
                let silent = if place(other) == place(purchase) {
                    replaced[feed] && first(other) < first(purchase)
                } else {
                    removed[place(other)]
                };
                if silent && (held, equal, waiting) == (account, amount, pending) {
                    now[other] = told.map(|told| (feed, told.1, told.2, told.3));
                }
            }
        }
        now[purchase] = told;
    }
    now
}

/// The files of a property, at most one per account, each with one purchase of 5.00: the file, and its exclusion while it is excluded.
#[derive(Default)]
struct Files(BTreeMap<AccountId, (ImportId, Option<BatchId>)>);

impl Files {
    /// Imports the file of `account` the first time, and then excludes it or takes the exclusion back.
    fn toggle(&mut self, setup: &Setup, account: AccountId) {
        let next = ImportId(i64::try_from(self.0.len()).unwrap() + 1);
        match self.0.get_mut(&account) {
            None => {
                setup.import_into_any(account, &[500]);
                self.0.insert(account, (next, None));
            }
            Some((file, excluded @ None)) => *excluded = Some(setup.exclude(*file)),
            Some((_, excluded)) => {
                let batch = excluded.take().unwrap();
                setup
                    .owner(Operation::Undo, move |journal| journal.owner_undo(batch))
                    .unwrap();
            }
        }
    }

    /// The accounts whose file counts.
    fn live(&self) -> impl Iterator<Item = AccountId> {
        let live = self
            .0
            .iter()
            .filter(|(_, (_, excluded))| excluded.is_none());
        live.map(|(account, _)| *account)
    }
}

/// What the bank says of a purchase, or of a refund when the amount is negative.
#[derive(Clone, Copy, Debug)]
struct Purchase {
    feed: usize,
    amount: i64,
    pending: bool,
    /// Whether its date is 2026-12-02 instead of 2026-12-01.
    later: bool,
}

impl Purchase {
    /// The purchase as the bank sends it for `feeds` under `identifier`.
    fn sent(self, feeds: &[&str; 4], identifier: &str) -> Transaction {
        let sent = Transaction {
            pending: self.pending,
            ..sent_by(feeds[self.feed], identifier, self.amount)
        };
        if self.later { a_day_later(sent) } else { sent }
    }
}

/// How one sync says what a purchase is now.
#[derive(Clone, Copy, Debug)]
enum How {
    /// Once, under the identifier it has.
    Once,
    /// After a copy of the same identifier with another amount, date and state, which the later copy or the withdrawal overrules.
    Twice,
    /// Under a new identifier, with the old one withdrawn. It names the old one when that was pending, as a bank does when a purchase posts.
    Renamed,
}

/// One step of the property of four accounts of one connection.
#[derive(Clone, Copy, Debug)]
enum Linked {
    /// The bank says of one of the five purchases where and what it is now, whatever it said before, or that it is gone, and how the sync says it.
    Say(usize, Option<Purchase>, How),
    /// The owner removes the connection, and connects the bank again when this is true. The second connection continues every account and reports today's purchases once. After a removal nothing else is said.
    Remove(bool),
    /// The owner says that the account of one of the four feeds, or of the second connection's four, belongs to one of the six stored accounts.
    Correct(usize, usize),
    /// As [`Beside::File`], for one of the six stored accounts.
    File(usize),
}

fn linked() -> impl Strategy<Value = Vec<Linked>> {
    let amount = prop::sample::select(vec![500_i64, 500, 500, 510, -500]);
    let said = (
        0..4_usize,
        amount,
        prop::bool::weighted(0.25),
        prop::bool::weighted(0.15),
    )
        .prop_map(|(feed, amount, pending, later)| Purchase {
            feed,
            amount,
            pending,
            later,
        });
    let word = prop_oneof![1 => Just(None), 9 => said.prop_map(Some)];
    let how = prop_oneof![6 => Just(How::Once), 1 => Just(How::Twice), 2 => Just(How::Renamed)];
    let correct = (0..8_usize, 0..6_usize)
        .prop_map(|(feed, account)| Linked::Correct(feed, account))
        .boxed();
    let file = (0..6_usize).prop_map(Linked::File).boxed();
    let step = prop_oneof![
        8 => (0..5_usize, word, how).prop_map(|(purchase, word, how)| Linked::Say(purchase, word, how)),
        4 => correct.clone(),
        2 => file.clone(),
    ];
    let removed = (
        any::<bool>().prop_map(Linked::Remove),
        prop::collection::vec(prop_oneof![4 => correct, 1 => file], 1..10),
    )
        .prop_map(|(removed, later)| [vec![removed], later].concat());
    (
        prop::collection::vec(step, 6..26),
        prop_oneof![Just(Vec::new()), removed],
    )
        .prop_map(|(steps, removed)| [steps, removed].concat())
}

/// What one connection reports: each of the five purchases that is there, and the stored account each feed belongs to.
type Listed = ([Option<Purchase>; 5], [AccountId; 4]);

/// The account, the amount and the date of a transaction that counts.
type Dated = (i64, i64, String);

/// The amounts that count in each account on each date: every one as often as the source that reports it most, one of the `connections` or a file.
fn told_linked(connections: &[Listed], files: &Files) -> Vec<Dated> {
    let on = |later: bool| ["2026-12-01", "2026-12-02"][usize::from(later)].to_owned();
    let files = files
        .live()
        .map(|account| vec![(account.0, 500, on(false))]);
    let banks = connections.iter().map(|(now, answers)| {
        let said = now.iter().flatten().filter(|said| !said.pending);
        said.map(|said| (answers[said.feed].0, said.amount, on(said.later)))
            .collect()
    });
    let mut most: BTreeMap<Dated, usize> = BTreeMap::new();
    for source in banks.chain(files) {
        let source: Vec<Dated> = source;
        for counted in &source {
            let times = source.iter().filter(|other| *other == counted).count();
            let most = most.entry(counted.clone()).or_default();
            *most = times.max(*most);
        }
    }
    most.into_iter()
        .flat_map(|(counted, times)| vec![counted; times])
        .collect()
}

/// `accounts`, and every account that a purchase the bank moved links to one of them, directly or through others. `spoke` holds the feeds each identifier was ever reported under.
fn reached(
    spoke: &BTreeMap<String, BTreeSet<usize>>,
    answers: &[AccountId; 4],
    mut accounts: BTreeSet<AccountId>,
) -> BTreeSet<AccountId> {
    for _ in 0..answers.len() {
        for feeds in spoke.values() {
            let held: BTreeSet<_> = feeds.iter().map(|feed| answers[*feed]).collect();
            if !held.is_disjoint(&accounts) {
                accounts.extend(held);
            }
        }
    }
    accounts
}

proptest! {
    #![proptest_config(crate::proptest_cases::config(48))]

    /// The bank reports, changes, withdraws, renames and moves five purchases and refunds, posted or pending, between the four accounts of one connection, so that a correction reaches an account through any number of others, in any order with files and corrections. In half of the runs the connection is then removed, and in half of these the bank is connected again. No identifier is ever replaced, so two accounts of one connection never belong to one stored account, and each stored account counts at least what one connection reported there: exactly what the connection or the file that says the most of an amount says. A correction journals nothing in an account that no moved purchase links to the two it corrects, and a refused one changes nothing.
    #[test]
    fn corrections_among_accounts_the_bank_moves_purchases_between_count_each_once(steps in linked()) {
        let setup = setup();
        setup.describe(setup.account, "First Bank", "1111");
        let feeds = [FIRST_FEED, "account-b", "account-c", "account-d"];
        let mut accounts = vec![setup.account];
        accounts.extend(feeds[1..].iter().map(|feed| add_account(&setup.path, setup.connection, feed)));
        for (feed, digits) in [("account-e", "2222"), ("account-f", "3333")] {
            let closed = add_closed_account(&setup.path, "Card", "First Bank", digits);
            setup.leave_by_an_earlier_connection(closed, setup.connection, feed);
            accounts.push(closed);
        }
        let again = feeds.map(|feed| format!("{feed}-again"));
        // What each connection reports. The second one is there after the bank was connected again.
        let mut banks: Vec<Listed> = vec![([None; 5], [accounts[0], accounts[1], accounts[2], accounts[3]])];
        let mut connections = vec![setup.connection];
        let mut spoke: BTreeMap<String, BTreeSet<usize>> = BTreeMap::new();
        let mut identifiers: [String; 5] = std::array::from_fn(|purchase| format!("p-{purchase}"));
        let mut files = Files::default();
        for (step, taken) in steps.into_iter().enumerate() {
            match taken {
                Linked::Say(purchase, said, how) => {
                    let before = banks[0].0[purchase];
                    if said.is_some() || before.is_some() {
                        let old = identifiers[purchase].clone();
                        if matches!(how, How::Renamed) && said.is_some() {
                            identifiers[purchase] = format!("p-{purchase}-{step}");
                        }
                        let identifier = &identifiers[purchase];
                        let mut sent: Vec<Transaction> = said.iter().map(|said| said.sent(&feeds, identifier)).collect();
                        let replaces = *identifier != old && before.is_some_and(|before| before.pending);
                        for sent in &mut sent {
                            sent.pending_transaction_id = replaces.then(|| old.clone());
                        }
                        let withdrawn = before.is_some() && (said.is_none() || *identifier != old);
                        let gone: &[&str] = if withdrawn { &[&old] } else { &[] };
                        let copy = said.or(before).filter(|_| matches!(how, How::Twice)).map(|now| {
                            let copy = Purchase { amount: 520, pending: !now.pending, later: !now.later, ..now };
                            copy.sent(&feeds, identifier)
                        });
                        let changes = match copy {
                            Some(copy) => update(vec![copy], sent, gone, &format!("c{step}")),
                            None => update(sent, vec![], gone, &format!("c{step}")),
                        };
                        setup.apply(changes, i64::try_from(step).unwrap());
                        banks[0].0[purchase] = said;
                        spoke.entry(identifier.clone()).or_default().extend(said.map(|said| said.feed));
                    }
                }
                Linked::File(account) => files.toggle(&setup, accounts[account]),
                Linked::Remove(reconnected) => {
                    setup.remove(setup.connection, i64::try_from(step).unwrap());
                    if reconnected {
                        let second = add_connection(&setup.path, "item-2", "sentinel-access-token-2");
                        let (now, answers) = banks[0];
                        for (account, feed) in answers.iter().zip(&again) {
                            setup.continue_account(*account, second, feed);
                        }
                        let sent = now.iter().flatten().enumerate();
                        let again = again.each_ref().map(String::as_str);
                        let sent = sent.map(|(place, said)| said.sent(&again, &format!("q-{place}")));
                        setup.send(second, "item-2", update(sent.collect(), vec![], &[], "d1"), i64::try_from(step).unwrap());
                        banks.push((now, answers));
                        connections.push(second);
                    }
                }
                Linked::Correct(feed, account) => {
                    let (bank, feed) = ((feed / 4).min(banks.len() - 1), feed % 4);
                    let name = [feeds[feed], &again[feed]][bank];
                    let (from, to) = (banks[bank].1[feed], accounts[account]);
                    if from != to {
                        match setup.correct(connections[bank], name, from, Some(to)) {
                            Ok((batch, _)) => {
                                banks[bank].1[feed] = to;
                                let reached = reached(&spoke, &banks[0].1, BTreeSet::from([from, to]));
                                let changed = journaled_accounts(&setup, batch.unwrap());
                                prop_assert!(changed.iter().all(|account| reached.contains(&AccountId(*account))));
                                assert_every_link_is_journaled(&setup);
                            }
                            Err(StorageError::AccountReportedAlready) => {}
                            Err(error) => panic!("{error}"),
                        }
                    }
                }
            }
            for (_, answers) in &banks {
                prop_assert_eq!(BTreeSet::from(*answers).len(), answers.len());
            }
            let mut counted: Vec<Dated> = transactions(&setup.path)
                .into_iter()
                .filter(|row| row.counted)
                .map(|row| (row.account.0, row.amount, row.posted_date))
                .collect();
            counted.sort_unstable();
            prop_assert_eq!(counted, told_linked(&banks, &files));
        }
    }

    /// Two accounts of one connection, and one of a second connection that is live beside it and whose bank Plaid names only after the first is removed. In half of the runs, the second connection's account was answered as one of the first connection's accounts. Each reports, changes and withdraws one purchase, also as pending after it was posted, two of them also in one sync, and the bank moves a purchase between the first two, in any order with the removals, the corrections, the repairs that end an account's identifier and bring it back, and files that are imported, excluded and taken back. Each account counts exactly what a simple model of those statements and files says, once per amount. Two accounts of one connection belong to one stored account only when one of them was replaced, so the purchases a connection reports there under the identifiers that were not replaced never exceed the ones that count, and neither do its refunds. A correction and the correction back give the same totals, and a refused one changes nothing.
    #[test]
    fn corrections_of_accounts_listed_side_by_side_keep_what_each_still_reports(steps in beside()) {
        let setup = setup();
        setup.describe(setup.account, "First Bank", "1111");
        let card = add_account(&setup.path, setup.connection, "account-card");
        let second = super::add_connection(&setup.path, "item-2", "item-2");
        let third = add_account(&setup.path, second, AGAIN);
        let accounts = [setup.account, card, third];
        let connections = [(setup.connection, "item-1"), (second, "item-2")];
        let feeds = [(0, FIRST_FEED), (0, "account-card"), (1, AGAIN)];
        let mut answers = accounts;
        let mut removed = [false; 2];
        let mut replaced = [false; 3];
        // The feed that each stored account names, when it is one of the three.
        let mut named = [Some(0), Some(1), Some(2)];
        let mut spoken: Vec<Spoken> = Vec::new();
        // The feed that reports each purchase, as the bank says it.
        let mut reported: [Option<usize>; 3] = [None; 3];
        let mut files = Files::default();
        for (step, taken) in steps.into_iter().enumerate() {
            let minute = i64::try_from(step).unwrap();
            match taken {
                Beside::Say(feed, amount, twice) => {
                    let (place, name) = feeds[feed];
                    let own = reported[feed].is_none().then_some(feed);
                    let purchase = reported.iter().position(|by| *by == Some(feed)).or(own);
                    let speaks = !removed[place] && (amount.is_none() || !replaced[feed]);
                    if let Some(purchase) = purchase.filter(|_| speaks) {
                        let identifier = format!("p-{purchase}");
                        let sent = amount.map(|amount| sent_by(name, &identifier, amount));
                        let copy = twice.then(|| waiting(sent_by(name, &identifier, 520)));
                        let gone: &[&str] = if amount.is_none() { &[&identifier] } else { &[] };
                        let (connection, item) = connections[place];
                        let changes = update(copy.into_iter().collect(), sent.into_iter().collect(), gone, &format!("c{step}"));
                        setup.send(connection, item, changes, minute);
                        reported[purchase] = amount.map(|_| feed);
                        spoken.push((purchase, amount.map(|amount| (feed, amount, false)), replaced, removed));
                    }
                }
                Beside::Pend(feed) => {
                    let (place, name) = feeds[feed];
                    let own = reported[feed].is_none().then_some(feed);
                    let purchase = reported.iter().position(|by| *by == Some(feed)).or(own);
                    if let Some(purchase) = purchase.filter(|_| !removed[place] && !replaced[feed]) {
                        let told = told_beside(&spoken, &answers)[purchase];
                        let amount = told.map_or(500, |told| told.2);
                        let sent = waiting(sent_by(name, &format!("p-{purchase}"), amount));
                        let (connection, item) = connections[place];
                        setup.send(connection, item, update(vec![sent], vec![], &[], &format!("c{step}")), minute);
                        reported[purchase] = Some(feed);
                        spoken.push((purchase, Some((feed, amount, true)), replaced, removed));
                    }
                }
                Beside::Withdraw(order) => {
                    if !removed[0] && order.iter().all(|purchase| reported[*purchase].is_some()) {
                        let gone = order.map(|purchase| format!("p-{purchase}"));
                        let changes = update(vec![], vec![], &[&gone[0], &gone[1]], &format!("c{step}"));
                        setup.apply(changes, minute);
                        // A sync takes the withdrawals of replaced feeds first.
                        let live = |purchase: &usize| reported[*purchase].is_some_and(|by| !replaced[by]);
                        let (last, first): (Vec<usize>, Vec<usize>) = order.into_iter().partition(live);
                        for purchase in first.into_iter().chain(last) {
                            spoken.push((purchase, None, replaced, removed));
                        }
                        reported[..2].fill(None);
                    }
                }
                Beside::Move(purchase) => {
                    let amount = told_beside(&spoken, &answers)[purchase].map(|told| told.2);
                    if let (Some(from), Some(amount), false) = (reported[purchase], amount, removed[0]) {
                        let to = 1 - from;
                        if !replaced[to] && !reported.contains(&Some(to)) {
                            let sent = sent_by(feeds[to].1, &format!("p-{purchase}"), amount);
                            setup.apply(update(vec![sent], vec![], &[], &format!("c{step}")), minute);
                            reported[purchase] = Some(to);
                            spoken.push((purchase, Some((to, amount, false)), replaced, removed));
                        }
                    }
                }
                Beside::File(account) => files.toggle(&setup, accounts[account]),
                Beside::Replace(feed) => {
                    if !replaced[feed] && !removed[feeds[feed].0] {
                        let account = named.iter().position(|named| *named == Some(feed)).unwrap();
                        let connection = connections[feeds[feed].0].0;
                        setup.continue_account(accounts[account], connection, &format!("account-repaired-{step}"));
                        named[account] = None;
                        replaced[feed] = true;
                    }
                }
                Beside::Continue(account) => {
                    setup.continue_account(accounts[2], second, "account-unused");
                    setup.continue_account(accounts[account], second, AGAIN);
                    named = [Some(0), Some(1), None];
                    named[account] = Some(2);
                    answers[2] = accounts[account];
                    replaced[account] = true;
                }
                Beside::Return(feed) => {
                    let (place, name) = feeds[feed];
                    let account = accounts.iter().position(|account| *account == answers[feed]).unwrap();
                    let taken = named[account].is_some_and(|other| !replaced[other] && !removed[feeds[other].0]);
                    if replaced[feed] && !removed[place] && !taken {
                        setup.continue_account(answers[feed], connections[place].0, name);
                        named[account] = Some(feed);
                        replaced[feed] = false;
                    }
                }
                Beside::Remove(place) => {
                    if !removed[place] {
                        setup.remove(connections[place].0, minute);
                        removed[place] = true;
                        if removed == [true, false] {
                            name_bank(&setup.path, second, "bank-1");
                        }
                    }
                }
                Beside::Correct(feed, account, stays) => {
                    let (place, name) = feeds[feed];
                    let (connection, from, to) = (connections[place].0, answers[feed], accounts[account]);
                    if from != to {
                        let before = counted_rows(&setup);
                        match setup.correct(connection, name, from, Some(to)) {
                            Ok(_) if stays => {
                                answers[feed] = to;
                                if !replaced[feed] && !removed[place] {
                                    named[accounts.iter().position(|account| *account == from).unwrap()] = None;
                                    named[account] = Some(feed);
                                }
                            }
                            Ok(_) => {
                                setup.correct(connection, name, to, Some(from)).unwrap();
                                prop_assert_eq!(counted_rows(&setup), before);
                            }
                            Err(StorageError::AccountOfAnotherBank | StorageError::AccountReportedAlready) => {
                                prop_assert_eq!(counted_rows(&setup), before);
                            }
                            Err(error) => panic!("{error}"),
                        }
                    }
                }
            }
            prop_assert!(answers[0] != answers[1] || replaced[0] || replaced[1]);
            let told = told_beside(&spoken, &answers).into_iter().flatten();
            let told: Vec<Told> = told.filter(|told| told.3.is_none()).collect();
            for (account, place) in accounts.into_iter().flat_map(|account| [(account, 0), (account, 1)]) {
                let listed = told.iter().filter(|(feed, held, ..)| *held == account && feeds[*feed].0 == place && !replaced[*feed]);
                let amounts: Vec<i64> = listed.map(|told| told.2).collect();
                let counted: Vec<i64> = counted_rows(&setup).into_iter().filter(|row| row.0 == account.0).map(|row| row.1).collect();
                for sign in [1, -1] {
                    let sum = |amounts: &[i64]| amounts.iter().map(|amount| (sign * amount).max(0)).sum::<i64>();
                    prop_assert!(sum(&amounts) <= sum(&counted));
                }
            }
            let mut right: BTreeSet<Counted> = told.into_iter().map(|(_, account, amount, _)| (account.0, amount)).collect();
            right.extend(files.live().map(|account| (account.0, 500)));
            prop_assert_eq!(counted_rows(&setup), right.into_iter().collect::<Vec<_>>());
        }
    }
}

#[test]
fn a_replaced_account_of_a_connection_that_is_still_there_keeps_its_purchase_after_a_correction() {
    for (changed, total) in [(false, 10_000), (true, 10_900)] {
        let (setup, second, _) = overlapping();
        setup.describe(setup.account, "First Bank", "1111");
        let card = add_closed_account(&setup.path, "Card", "First Bank", "2222");
        setup.leave_by_an_earlier_connection(card, setup.connection, "account-card");
        setup.apply(
            update(bought(FIRST_FEED, "p", &[10_000]), vec![], &[], "c1"),
            0,
        );
        setup
            .correct(setup.connection, FIRST_FEED, setup.account, Some(card))
            .unwrap();
        setup.continue_account(setup.account, second, "account-second");
        setup.continue_account(card, setup.connection, "account-repaired");
        setup
            .correct(setup.connection, FIRST_FEED, card, Some(setup.account))
            .unwrap();
        let sent = update(bought("account-second", "q", &[10_000]), vec![], &[], "d1");
        setup.send(second, "item-2", sent, 1);
        assert_eq!(setup.total(), 10_000);
        let said = changed_or_withdrawn("account-second", changed, "d2");
        setup.send(second, "item-2", said, 2);
        assert_eq!(setup.total(), total);
        setup.remove(second, 3);
        name_bank(&setup.path, second, "bank-1");
        assert_eq!(
            there_and_back(&setup, (second, "account-second"), setup.account, card),
            [total, total, total]
        );
    }
}
