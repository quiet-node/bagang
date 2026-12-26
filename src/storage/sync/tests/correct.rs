//! The owner's correction of the stored account that a bank's account belongs to (issue #329).

use super::*;
use crate::storage::rules::Setter;
use crate::storage::sync::correct::{BankAccount, Corrected};
use crate::storage::testing::{
    account_rows, add_closed_account, earlier_connection, journal_feed, name_as,
};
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
        let earlier = earlier_connection(&self.path, account, provider_account);
        self.remove(earlier, 0);
        name_as(&self.path, earlier, like);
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
        let same = "SELECT count(*) FROM journal_entries WHERE account_id IS NOT NULL AND old_value IS new_value";
        let unchanged: i64 = self.raw().query_row(same, [], |row| row.get(0)).unwrap();
        assert_eq!(unchanged, 0, "an entry of an account that changes nothing");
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

    /// Gives each counted purchase of the account one of `categories`, and corrects a second feed of the account, which reported nothing, to a new account. The purchases of the first feed keep their transactions, their categories and their total.
    fn a_second_feed_leaves_the_purchases_as_they_are(&self, categories: &[&str]) {
        let purchases = self.counted(self.account, 500);
        assert_eq!(purchases.len(), categories.len());
        for (purchase, name) in purchases.iter().zip(categories) {
            self.categorize(*purchase, add_spending_category(&self.path, name));
        }
        let before = (self.holdings(), self.total());
        self.remove(self.connection, 5);
        let second = add_connection(&self.path, "item-2", "sentinel-access-token-2");
        self.continue_account(self.account, second, AGAIN);

        self.correct(second, AGAIN, self.account, None).unwrap();

        assert_eq!(self.counted(self.account, 500), purchases);
        assert_eq!((self.holdings(), self.total()), before);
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
        assert!(reason.contains("bagang bank accounts <connection>"));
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
fn a_category_set_after_a_correction_comes_along_with_the_change_back() {
    let (setup, second) = wrong_continued();
    // The first connection reported the purchase of 4.50 too, so the correction gives it another transaction.
    let (_, new) = setup.correct(second, AGAIN, setup.account, None).unwrap();
    let category = add_spending_category(&setup.path, "Coffee");
    setup.categorize(setup.counted(new, 450)[0], category);

    setup
        .correct(second, AGAIN, new, Some(setup.account))
        .unwrap();

    assert_eq!(setup.category(setup.account, 450), Some(category));
    assert_eq!(setup.total(), 2_499_550);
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
fn a_new_account_for_a_removed_connection_is_closed_and_takes_only_a_feed_its_account_still_has() {
    let (setup, second) = wrong_continued();
    setup.remove(second, 3);
    let feed = (true, Some(second.0), Some(AGAIN.to_owned()));
    let none = (true, None, None);
    assert_eq!(setup.feeds(), std::slice::from_ref(&feed));

    let (_, new) = setup.correct(second, AGAIN, setup.account, None).unwrap();
    assert_eq!(setup.feeds(), [none.clone(), feed]);
    assert_eq!(setup.total(), 2_500_000);

    setup
        .correct(second, AGAIN, new, Some(setup.account))
        .unwrap();
    let third = add_connection(&setup.path, "item-3", "sentinel-access-token-3");
    setup.continue_account(setup.account, third, THIRD);
    setup.correct(second, AGAIN, setup.account, None).unwrap();
    let live = (false, Some(third.0), Some(THIRD.to_owned()));
    assert_eq!(setup.feeds(), [live, none.clone(), none]);
    assert_eq!(setup.total(), 2_500_000);
}

#[test]
fn a_correction_keeps_the_description_and_the_date_the_bank_last_gave_a_purchase() {
    let (setup, second) = connected_again(&[1_000]);
    setup.continue_account(setup.account, second, AGAIN);
    let sent = vec![sent_by(AGAIN, "again", 2_000)];
    setup.send(second, "item-2", update(sent, vec![], &[], "d1"), 2);
    let changed = Transaction {
        authorized_date: Some(day("2026-11-30")),
        description: BankText::new("CORNER SHOP".to_owned()),
        ..sent_by(AGAIN, "again", 2_000)
    };
    setup.send(
        second,
        "item-2",
        update(vec![], vec![changed], &[], "d2"),
        3,
    );

    let (_, new) = setup.correct(second, AGAIN, setup.account, None).unwrap();

    let rows = transactions(&setup.path);
    let row = rows.iter().find(|row| row.account == new).unwrap();
    assert_eq!(row.description, "CORNER SHOP");
    assert_eq!(row.authorized_date.as_deref(), Some("2026-11-30"));
}

#[test]
fn an_answer_that_moves_no_purchase_is_kept_for_a_removed_connection_and_a_closed_account() {
    let (setup, other) = withdrawn();
    let bank = setup.connection;
    setup.remove(bank, 2);
    let given = setup.feeds()[0].clone();

    let (batch, joined) = setup
        .correct(bank, FIRST_FEED, setup.account, Some(other))
        .unwrap();

    assert!(batch.is_some());
    assert_eq!(joined, other);
    assert_eq!(setup.row(bank, FIRST_FEED).account.id, other);
    let feeds = vec![(true, None, None), given];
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
    let of_the_removed = setup.listed(setup.connection).unwrap();
    assert_eq!(seen(&of_the_removed), seen(&listed[1..]));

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
fn two_banks_of_the_same_name_and_the_two_environments_of_one_bank_stay_apart() {
    let (setup, second, wrong) = posted_again(&[1_000]);
    let elsewhere = setup.other_bank("First Bank");
    let conn = setup.raw();
    conn.execute(
        "INSERT INTO provider_connections (environment, provider_item, access_token, created_batch_id, provider_institution)
         SELECT 'production', 'item-production', 'token-production', created_batch_id, provider_institution
         FROM provider_connections WHERE id = ?1",
        [second.0],
    )
    .unwrap();
    let production = ConnectionId(conn.last_insert_rowid());
    // One connection in each environment reported this account.
    let both = add_account(&setup.path, production, "account-production");
    setup.remove(production, 3);
    setup.leave_by_an_earlier_connection(both, second, "account-card");
    assert_eq!(setup.total_of(elsewhere), 1_000);

    let total = setup.total();
    for (other, feed) in [(elsewhere, ELSEWHERE), (both, "account-production")] {
        let listed = setup.listed(second).unwrap();
        assert!(listed.iter().all(|row| row.provider_account != feed
            && row.choices.iter().all(|choice| choice.id != other)));
        let error = setup.correct(second, AGAIN, wrong, Some(other));
        assert!(matches!(error, Err(StorageError::AccountOfAnotherBank)));
    }
    assert_eq!(setup.total(), total);
    assert_eq!(setup.total_of(elsewhere), 1_000);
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
    let elsewhere = setup.other_bank("Second Bank");
    let named = add_connection(&setup.path, "item-3", "sentinel-access-token-3");
    assert!(setup.listed(named).unwrap().is_empty());

    let listed = setup.listed(second).unwrap();
    assert_eq!(listed.len(), 1);
    assert!(listed[0].choices.is_empty());
    assert!(matches!(
        setup.correct(second, AGAIN, account, Some(other)),
        Err(StorageError::AccountOfAnotherBank)
    ));
    assert_eq!(setup.total(), 2_000);

    let (_, corrected) = setup.corrected(second, AGAIN, account, None).unwrap();
    let new = corrected.account;
    assert_eq!(ids(&corrected.unsure), [account, elsewhere]);
    assert_eq!(setup.total_of(new), 1_000);
    assert_eq!(setup.total(), 3_000);

    assert_eq!(ids(&setup.row(second, AGAIN).choices), [account]);
    assert!(matches!(
        setup.correct(second, AGAIN, new, Some(other)),
        Err(StorageError::AccountOfAnotherBank)
    ));
    setup.correct(second, AGAIN, new, Some(account)).unwrap();
    assert_eq!((setup.total(), setup.total_of(account)), (2_000, 1_000));

    // A live feed never joins an account that another live connection reports, also when it belonged there before.
    let (_, newest) = setup.correct(second, AGAIN, account, None).unwrap();
    setup.continue_account(account, named, THIRD);
    assert_eq!(ids(&setup.row(second, AGAIN).choices), [new]);
    assert!(matches!(
        setup.correct(second, AGAIN, newest, Some(account)),
        Err(StorageError::AccountReportedAlready)
    ));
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
fn the_answer_names_an_account_the_bank_moved_a_purchase_from_with_another_amount() {
    let setup = setup();
    let bank = setup.connection;
    let card = add_account(&setup.path, bank, SAVINGS);
    let sent = bought(FIRST_FEED, "one", &[500]);
    setup.apply(update(sent, vec![], &[], "c1"), 0);
    let moved = bought(SAVINGS, "one", &[600]);
    setup.apply(update(moved, vec![], &[], "c2"), 1);
    assert_eq!((setup.total(), setup.total_of(card)), (600, 600));

    let (_, corrected) = setup.corrected(bank, SAVINGS, card, None).unwrap();

    assert_eq!(ids(&corrected.unsure), [setup.account]);
    let new = corrected.account;
    assert_eq!((setup.total(), setup.total_of(new)), (600, 600));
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
fn the_answer_names_an_account_only_for_a_purchase_it_shares_with_the_earlier_or_the_later_one() {
    let (setup, second) = connected_again(&[1_000]);
    setup.continue_account(setup.account, second, AGAIN);
    let other = add_account(&setup.path, second, SAVINGS);
    add_account(&setup.path, second, THIRD);
    let waiting = Transaction {
        account_id: SAVINGS.to_owned(),
        ..pending("waiting", 1_000, "2026-12-01", "SHOP")
    };
    let sent = vec![
        sent_by(AGAIN, "again", 2_000),
        sent_by(SAVINGS, "savings", 999),
        sent_by(THIRD, "third", 999),
        waiting,
    ];
    setup.send(second, "item-2", update(sent, vec![], &[], "d1"), 2);

    // The two other accounts share a purchase only with each other, and one that is pending only.
    let (_, corrected) = setup.corrected(second, AGAIN, setup.account, None).unwrap();
    assert_eq!(corrected.unsure, []);
    setup
        .correct(second, AGAIN, corrected.account, Some(setup.account))
        .unwrap();

    // The purchase of 10.00 posts: the earlier account has an equal one from its first feed.
    let sent = bought(SAVINGS, "posted", &[1_000]);
    setup.send(
        second,
        "item-2",
        update(sent, vec![], &["waiting"], "d2"),
        3,
    );
    let (_, corrected) = setup.corrected(second, AGAIN, setup.account, None).unwrap();
    assert_eq!(ids(&corrected.unsure), [other]);
    assert_eq!(setup.total_of(corrected.account), 2_000);
    assert_eq!(setup.total(), 5_998);
}

#[test]
fn a_purchase_a_file_still_reports_keeps_its_category_through_a_change_and_the_change_back() {
    let setup = setup();
    // Each purchase as its account, whether it counts, and the batch that gave it its category.
    let stored = || -> Vec<_> {
        let rows = transactions(&setup.path).into_iter();
        rows.map(|row| {
            (
                row.account,
                row.counted,
                row.category_set_by.zip(row.category),
            )
        })
        .collect()
    };
    let old = setup.account;
    setup.import_into(old, &[100, 100]);
    assert_eq!(stored(), [(old, true, None); 2]);
    setup.import_into(old, &[100]);
    assert_eq!(stored(), [(old, true, None); 2]);
    let send = |prefix, amounts: &[i64], minute| {
        let sent = update(bought(FIRST_FEED, prefix, amounts), vec![], &[], prefix);
        setup.send(setup.connection, "item-1", sent, minute);
    };
    send("two", &[100, 100], 1);
    assert_eq!(stored(), [(old, true, None); 2]);
    send("one", &[100], 2);
    assert_eq!(stored(), [(old, true, None); 3]);

    let category = add_spending_category(&setup.path, "Coffee");
    let classified = setup.counted(old, 100)[0];
    setup.categorize(classified, category);
    let set = stored()[0].2;
    assert_eq!(set.map(|(_, category)| category), Some(category));
    let before = [(old, true, set), (old, true, None), (old, true, None)];
    assert_eq!(stored(), before);
    setup.exclude(ImportId(1));
    assert_eq!(stored(), before);
    assert_eq!(setup.total(), 300);

    // The second file still reports the classified purchase, so it counts in both accounts, with its category.
    let (_, new) = setup
        .correct(setup.connection, FIRST_FEED, old, None)
        .unwrap();
    let corrected = [
        (old, true, set),
        (old, false, None),
        (new, true, None),
        (new, true, set),
        (new, true, None),
    ];
    assert_eq!(stored(), corrected);
    assert_eq!((setup.total_of(old), setup.total_of(new)), (100, 300));

    // Each purchase is where it was, and the one the file kept counted has its bank report and its category.
    setup
        .correct(setup.connection, FIRST_FEED, new, Some(old))
        .unwrap();
    assert_eq!(stored()[..3], before);
    assert_eq!(stored()[3..], [(new, false, set), (new, false, None)]);
    assert_eq!((setup.total_of(old), setup.total_of(new)), (300, 0));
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
fn a_removal_ends_only_what_its_own_connection_still_holds_as_pending() {
    let (setup, second, other) = overlapping();
    let waiting = |id, amount| pending(id, amount, "2026-12-01", "SHOP");
    let sent = vec![waiting("old-0", 700), waiting("old-1", 300)];
    setup.apply(update(sent, vec![], &[], "c1"), 0);
    setup.apply(update(vec![], vec![], &["old-1"], "c2"), 1);
    setup.send(second, "item-2", pending_again(AGAIN, "d1"), 2);
    setup.remove(setup.connection, 3);
    name_bank(&setup.path, second, "bank-1");
    assert_eq!(accounts_with_pending(&setup), [other]);
    let ends = "SELECT count(*) FROM journal_entries WHERE transaction_link_id IS NOT NULL AND field = 'removed_at'";
    let ended: i64 = setup.raw().query_row(ends, [], |row| row.get(0)).unwrap();
    assert_eq!(ended, 2);

    // The correction says the removal again, after what the second connection said.
    setup
        .correct(second, AGAIN, other, Some(setup.account))
        .unwrap();
    assert_eq!(accounts_with_pending(&setup), [setup.account]);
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
                sent_by(AGAIN, "s", 50),
                sent_by("account-live-card", "q", 10_000),
            ],
        ),
        (3, vec![sent_by(NEW_FEED, "q", 10_000)]),
        (4, vec![sent_by("account-live-card", "s", 50)]),
        (5, vec![sent_by("account-live-card", "w", 300)]),
    ] {
        let sent = update(sent, vec![], &[], &format!("d{minute}"));
        setup.send(second, "item-2", sent, minute);
    }
    (setup, second, [other, card, new])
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
fn a_purchase_keeps_its_own_category_on_a_copy_an_earlier_correction_gave_another() {
    let setup = setup();
    setup.describe(setup.account, "First Bank", "1111");
    let other = add_closed_account(&setup.path, "Card", "First Bank", "2222");
    setup.leave_by_an_earlier_connection(other, setup.connection, "account-card");
    let (earlier, later) = (
        add_spending_category(&setup.path, "Rent"),
        add_spending_category(&setup.path, "Hobbies"),
    );
    let sent = bought(FIRST_FEED, "one", &[500]);
    setup.apply(update(sent, vec![], &[], "c1"), 0);
    setup.remove(setup.connection, 1);
    let second = add_connection(&setup.path, "item-2", "sentinel-access-token-2");
    setup.continue_account(setup.account, second, AGAIN);
    let sent = bought(AGAIN, "again", &[500]);
    setup.send(second, "item-2", update(sent, vec![], &[], "d1"), 2);
    setup.categorize(setup.counted(setup.account, 500)[0], earlier);
    // Two connections reported the purchase, so the correction gives the second one a copy.
    setup
        .correct(second, AGAIN, setup.account, Some(other))
        .unwrap();
    let copy = setup.counted(other, 500);
    assert_eq!(setup.category(other, 500), Some(earlier));
    setup
        .correct(second, AGAIN, other, Some(setup.account))
        .unwrap();
    setup.remove(second, 3);
    let third = add_connection(&setup.path, "item-3", "sentinel-access-token-3");
    setup.continue_account(setup.account, third, "account-third");
    let sent = bought("account-third", "third", &[500]);
    setup.send(third, "item-3", update(sent, vec![], &[], "e1"), 4);
    setup.categorize(setup.counted(setup.account, 500)[0], later);

    setup
        .correct(third, "account-third", setup.account, Some(other))
        .unwrap();

    assert_eq!(setup.counted(other, 500), copy);
    assert_eq!(setup.category(other, 500), Some(later));
    assert_eq!(setup.category(setup.account, 500), Some(later));
    assert_eq!(setup.total(), 1_000);
}

#[test]
fn a_purchase_changed_since_returns_to_the_transaction_it_had_in_the_account() {
    let setup = setup();
    setup.describe(setup.account, "First Bank", "1111");
    let other = add_closed_account(&setup.path, "Card", "First Bank", "2222");
    setup.leave_by_an_earlier_connection(other, setup.connection, "account-card");
    setup.import_into_any(other, &[500]);
    let category = add_spending_category(&setup.path, "Rent");
    let sent = bought(FIRST_FEED, "one", &[500]);
    setup.apply(update(sent, vec![], &[], "c1"), 0);
    let changed = bought(FIRST_FEED, "one", &[600]);
    setup.apply(update(vec![], changed, &[], "c2"), 1);
    let first = setup.counted(setup.account, 600);
    setup.categorize(first[0], category);
    // The purchase joins the file's copy in the other account and leaves it with the change, so it has a second transaction there.
    setup
        .correct(setup.connection, FIRST_FEED, setup.account, Some(other))
        .unwrap();
    assert_ne!(setup.counted(other, 600), first);
    assert_eq!((setup.total_of(other), setup.total()), (1_100, 1_100));

    setup
        .correct(setup.connection, FIRST_FEED, other, Some(setup.account))
        .unwrap();

    assert_eq!(setup.counted(setup.account, 600), first);
    assert_eq!(setup.category(setup.account, 600), Some(category));
    assert_eq!(setup.total_of(setup.account), 600);
    assert_eq!((setup.total_of(other), setup.total()), (500, 1_100));
}

/// Two equal purchases of one feed, one of which a file reports too. The bank withdraws that one, so the other joins the file's copy.
#[test]
fn two_equal_purchases_of_one_feed_never_take_one_transaction() {
    let setup = setup();
    setup.describe(setup.account, "First Bank", "1111");
    let sent = bought(FIRST_FEED, "old", &[500, 500]);
    setup.apply(update(sent, vec![], &[], "c1"), 0);
    setup.import_into(setup.account, &[500]);
    setup.apply(update(vec![], vec![], &["old-0"], "c2"), 1);

    setup.a_second_feed_leaves_the_purchases_as_they_are(&["Rent"]);
}

#[test]
fn a_transaction_two_equal_purchases_held_one_after_the_other_goes_to_one_of_them() {
    let setup = setup();
    setup.describe(setup.account, "First Bank", "1111");
    setup.import_into(setup.account, &[500]);
    let sent = bought(FIRST_FEED, "old", &[500, 500]);
    setup.apply(update(sent, vec![], &[], "c1"), 0);
    // The second purchase joins the file's copy, and a later one takes the transaction it left.
    setup.apply(update(vec![], vec![], &["old-0"], "c2"), 1);
    let sent = bought(FIRST_FEED, "new", &[500]);
    setup.apply(update(sent, vec![], &[], "c3"), 2);
    let held = setup.counted(setup.account, 500);
    assert_eq!(held.len(), 2);

    let (_, new) = setup
        .correct(setup.connection, FIRST_FEED, setup.account, None)
        .unwrap();

    assert_eq!(setup.total_of(new), 1_000);
    assert_eq!(setup.counted(setup.account, 500), held[..1]);
}

/// Two equal purchases of one feed beside a file's. The first leaves the file's copy with a change, so the second joins that copy, and then the first is as it was before.
#[test]
fn a_purchase_that_had_two_equal_transactions_keeps_the_newest() {
    let setup = setup();
    setup.describe(setup.account, "First Bank", "1111");
    setup.import_into(setup.account, &[500]);
    let sent = bought(FIRST_FEED, "old", &[500, 500]);
    setup.apply(update(sent, vec![], &[], "c1"), 0);
    let changed = vec![sent_by(FIRST_FEED, "old-0", 700)];
    setup.apply(update(vec![], changed, &[], "c2"), 1);
    let changed = vec![sent_by(FIRST_FEED, "old-0", 500)];
    setup.apply(update(vec![], changed, &[], "c3"), 2);

    setup.a_second_feed_leaves_the_purchases_as_they_are(&["Rent", "Hobbies"]);
}

#[test]
fn a_purchase_keeps_its_transaction_beside_an_equal_one_that_no_longer_counts() {
    let setup = setup();
    setup.describe(setup.account, "First Bank", "1111");
    setup.import_into(setup.account, &[900]);
    let excluded = add_spending_category(&setup.path, "Hobbies");
    setup.categorize(setup.counted(setup.account, 900)[0], excluded);
    setup.exclude(ImportId(1));
    setup.remove(setup.connection, 1);
    let second = add_connection(&setup.path, "item-2", "sentinel-access-token-2");
    let wrong = add_account(&setup.path, second, AGAIN);
    let sent = bought(AGAIN, "again", &[900]);
    setup.send(second, "item-2", update(sent, vec![], &[], "d1"), 2);
    let kept = setup.counted(wrong, 900);
    let category = add_spending_category(&setup.path, "Rent");
    setup.categorize(kept[0], category);

    setup
        .correct(second, AGAIN, wrong, Some(setup.account))
        .unwrap();

    assert_eq!(setup.counted(setup.account, 900), kept);
    assert_eq!(setup.category(setup.account, 900), Some(category));
    assert_eq!((setup.total(), setup.total_of(wrong)), (900, 0));
}

/// The bank connected again. Its old account holds a purchase of 5.00, and those of `amounts` that a file reported while the first connection was live.
fn connected_again_beside_a_file(amounts: &[i64]) -> (Setup, ConnectionId) {
    let setup = setup();
    setup.describe(setup.account, "First Bank", "1111");
    let sent = bought(FIRST_FEED, "old", &[500]);
    setup.apply(update(sent, vec![], &[], "c1"), 0);
    setup.import_into(setup.account, amounts);
    setup.remove(setup.connection, 1);
    let second = add_connection(&setup.path, "item-2", "sentinel-access-token-2");
    (setup, second)
}

/// A file's purchase of 9.00 in the right account, and a new account wrongly answered for the bank's second connection, whose own purchase of 9.00 the bank changed to 9.50.
fn changed_beside_a_file() -> (Setup, ConnectionId, AccountId) {
    let (setup, second) = connected_again_beside_a_file(&[900]);
    let wrong = add_account(&setup.path, second, AGAIN);
    let sent = vec![sent_by(AGAIN, "one", 900)];
    setup.send(second, "item-2", update(sent, vec![], &[], "d1"), 2);
    let changed = vec![sent_by(AGAIN, "one", 950)];
    setup.send(second, "item-2", update(vec![], changed, &[], "d2"), 3);
    (setup, second, wrong)
}

#[test]
fn a_category_the_owner_sets_in_place_of_a_brought_one_stays_through_the_change_back() {
    let (setup, second, wrong) = posted_again(&[900]);
    let brought = add_spending_category(&setup.path, "Rent");
    let chosen = add_spending_category(&setup.path, "Hobbies");
    setup.categorize(setup.counted(wrong, 900)[0], brought);
    setup
        .correct(second, AGAIN, wrong, Some(setup.account))
        .unwrap();
    assert_eq!(setup.category(setup.account, 900), Some(brought));
    setup.categorize(setup.counted(setup.account, 900)[0], chosen);

    setup
        .correct(second, AGAIN, setup.account, Some(wrong))
        .unwrap();

    assert_eq!(setup.category(setup.account, 900), Some(chosen));
    assert_eq!((setup.total(), setup.total_of(wrong)), (1_800, 900));
}

#[test]
fn the_older_feed_s_category_wins_on_a_purchase_that_both_feeds_join() {
    // The newer connection is live, was removed in the minute of the older one, or was made before it and removed after it.
    for (made_before, removed) in [(false, None), (false, Some(1)), (true, Some(4))] {
        let (setup, second, other) = overlapping();
        let mut feeds = [
            (setup.connection, "item-1", FIRST_FEED, setup.account),
            (second, "item-2", AGAIN, other),
        ];
        if made_before {
            feeds.reverse();
        }
        for (connection, item, feed, _) in feeds {
            let sent = update(bought(feed, "q", &[900]), vec![], &[], "a1");
            setup.send(connection, item, sent, 0);
        }
        let [(older, .., held), (newer, item, feed, wrong)] = feeds;
        let categories = ["Rent", "Hobbies"].map(|name| add_spending_category(&setup.path, name));
        setup.categorize(setup.counted(held, 900)[0], categories[0]);
        setup.remove(older, 1);
        name_bank(&setup.path, second, "bank-1");
        let changed = vec![sent_by(feed, "q-0", 950)];
        setup.send(newer, item, update(vec![], changed, &[], "a2"), 1);
        setup.categorize(setup.counted(wrong, 950)[0], categories[1]);
        if let Some(minute) = removed {
            setup.remove(newer, minute);
        }

        setup.correct(newer, feed, wrong, Some(held)).unwrap();

        assert_eq!(setup.category(held, 950), Some(categories[0]));
        assert_eq!((setup.total(), setup.total_of(wrong)), (950, 0));
    }
}

#[test]
fn a_transaction_keeps_its_own_category_when_a_purchase_comes_back_to_it() {
    let setup = setup();
    setup.describe(setup.account, "First Bank", "1111");
    let [own, later] = ["Rent", "Hobbies"].map(|name| add_spending_category(&setup.path, name));
    setup.import_into(setup.account, &[500]);
    let sent = bought(FIRST_FEED, "p", &[500]);
    setup.apply(update(sent, vec![], &[], "c1"), 0);
    setup.categorize(setup.counted(setup.account, 500)[0], own);
    let feed = (setup.connection, FIRST_FEED);
    // The file reported the purchase too, so the correction gives it another transaction.
    let (_, new) = setup.correct(feed.0, feed.1, setup.account, None).unwrap();
    setup.exclude(ImportId(1));
    setup.categorize(setup.counted(new, 500)[0], later);

    setup
        .correct(feed.0, feed.1, new, Some(setup.account))
        .unwrap();

    assert_eq!(setup.category(setup.account, 500), Some(own));
    assert_eq!(setup.total(), 500);
}

#[test]
fn a_changed_purchase_does_not_take_the_category_of_the_file_s_purchase_it_equalled() {
    let (setup, second, wrong) = changed_beside_a_file();
    let category = add_spending_category(&setup.path, "Rent");
    setup.categorize(setup.counted(setup.account, 900)[0], category);

    setup
        .correct(second, AGAIN, wrong, Some(setup.account))
        .unwrap();

    assert_eq!(setup.category(setup.account, 900), Some(category));
    assert_eq!(setup.category(setup.account, 950), None);
    assert_eq!((setup.total(), setup.total_of(wrong)), (2_350, 0));
}

#[test]
fn a_category_set_before_the_correction_of_another_feed_comes_along_with_its_purchase() {
    let (setup, second) = connected_again_beside_a_file(&[900]);
    let category = add_spending_category(&setup.path, "Rent");
    setup.continue_account(setup.account, second, AGAIN);
    let sent = vec![sent_by(AGAIN, "one", 900)];
    setup.send(second, "item-2", update(sent, vec![], &[], "d1"), 2);
    setup.categorize(setup.counted(setup.account, 900)[0], category);
    // The purchase stays where it is, on the transaction the file reports too.
    let first = setup.connection;
    setup
        .correct(first, FIRST_FEED, setup.account, None)
        .unwrap();
    assert_eq!(setup.category(setup.account, 900), Some(category));

    let (_, corrected) = setup.corrected(second, AGAIN, setup.account, None).unwrap();

    assert_eq!(setup.category(corrected.account, 900), Some(category));
    assert_eq!(setup.category(setup.account, 900), Some(category));
}

#[test]
fn a_pending_purchase_does_not_take_back_the_posted_transaction_a_file_reports() {
    let (setup, second) = connected_again(&[500]);
    let other = add_account(&setup.path, second, AGAIN);
    setup.continue_account(setup.account, second, SAVINGS);
    let waiting = Transaction {
        account_id: AGAIN.to_owned(),
        ..pending("one", 900, "2026-12-01", "SHOP")
    };
    setup.send(
        second,
        "item-2",
        update(vec![waiting], vec![], &[], "d1"),
        2,
    );
    // The bank moves the purchase to the other account it reports, where a file has it too.
    let moved = vec![sent_by(SAVINGS, "one", 900)];
    setup.send(second, "item-2", update(vec![], moved, &[], "d2"), 3);
    setup.import_into(setup.account, &[900]);
    let (_, corrected) = setup
        .corrected(second, SAVINGS, setup.account, None)
        .unwrap();
    let of_the_file = setup.counted(setup.account, 900);

    // This account's own word on the purchase was that it is pending.
    setup
        .correct(second, AGAIN, other, Some(setup.account))
        .unwrap();

    assert_eq!(setup.counted(setup.account, 900), of_the_file);
    let rows = transactions(&setup.path);
    let state = |id| rows.iter().find(|row| row.id == id).unwrap().state.clone();
    assert_eq!(state(of_the_file[0]), "posted");
    assert_eq!(setup.total_of(corrected.account), 900);
    assert_eq!(setup.total(), 2_300);
}

#[test]
fn a_removed_connection_still_reports_a_purchase_the_bank_later_called_pending() {
    let (setup, second) = connected_again(&[10_000]);
    setup.continue_account(setup.account, second, AGAIN);
    let sent = update(bought(AGAIN, "q", &[10_000]), vec![], &[], "d1");
    setup.send(second, "item-2", sent, 2);
    setup.send(second, "item-2", pending_again(AGAIN, "d2"), 3);
    let before = setup.holdings();
    assert_eq!(before.len(), 2);

    let (_, other) = setup.correct(second, AGAIN, setup.account, None).unwrap();
    let back = setup.correct(second, AGAIN, other, Some(setup.account));

    back.unwrap();
    assert_eq!(setup.holdings(), before);

    // A correction of two other accounts says the removal again, and leaves that report too.
    let card = add_account(&setup.path, second, THIRD);
    setup.correct(second, THIRD, card, Some(other)).unwrap();
    assert_eq!(setup.holdings(), before);
}
