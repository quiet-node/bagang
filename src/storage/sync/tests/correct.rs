//! The owner's correction of the stored account that a bank's account belongs to (issue #329).

use super::*;
use crate::storage::journal::Journal;
use crate::storage::rules::Setter;
use proptest::{strategy::ValueTree, test_runner::TestRunner};

use crate::storage::sync::correct::{BankAccount, Corrected, REPLACED_COMPARED, REPORTS_READ};

use crate::storage::testing::{
    account_rows, add_category, add_closed_account, earlier_connection, journal_feed, last_listed,
    name_as,
};

use crate::storage::{
    Account, AnsweredBy, CategoryChange, CategoryId, Classified, KeyId, NewAccount, Reader, RuleId,
};

use prop::sample::Index;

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
        if let Ok((Some(batch), _)) = &corrected {
            let empty = self.empty_categories(*batch);
            assert_eq!(empty, [0, 0], "a category that was there already");
        }
        corrected
    }

    /// How many entries of the correction `batch` give a transaction the category it has already, and how many name the transaction itself as the one it came from.
    ///
    /// The same category can become that of another purchase, when its batch or rule set it on another transaction too and it comes from another one than before. Any other entry with the same category changes nothing. After an undo on the transaction, no single entry tells where such a category came from, so this does not judge it.
    fn empty_categories(&self, batch: BatchId) -> [i64; 2] {
        let same = "SELECT count(*) FROM journal_entries AS entry WHERE batch_id = ?1 AND field = 'category'
             AND json_remove(new_value, '$.carried_from') IS json(old_value)
             AND (
                 json_extract(new_value, '$.carried_from') IS (
                     SELECT json_extract(earlier.new_value, '$.carried_from') FROM journal_entries AS earlier
                     WHERE earlier.field = 'category' AND earlier.transaction_id = entry.transaction_id
                         AND earlier.id < entry.id
                     ORDER BY earlier.id DESC LIMIT 1
                 )
                 AND NOT EXISTS (
                     SELECT 1 FROM journal_entries AS undone JOIN batches ON batches.id = undone.batch_id
                     WHERE undone.field = 'category' AND undone.transaction_id = entry.transaction_id
                         AND undone.id < entry.id AND operation = 'undo'
                 )
                 OR NOT EXISTS (
                     SELECT 1 FROM journal_entries AS other
                     WHERE other.field = 'category' AND other.transaction_id <> entry.transaction_id
                         AND json_extract(other.new_value, '$.set_by') = json_extract(entry.new_value, '$.set_by')
                         AND json_extract(other.new_value, '$.carried_from') IS NULL
                 )
             )";
        let own = "SELECT count(*) FROM journal_entries WHERE batch_id = ?1 AND json_extract(new_value, '$.carried_from') = transaction_id";
        let raw = self.raw();
        [same, own].map(|entries| raw.query_row(entries, [batch.0], |row| row.get(0)).unwrap())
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
        self.category_of(counted[0])
    }

    /// The category of `transaction`, counted or not.
    fn category_of(&self, transaction: TransactionId) -> Option<i64> {
        let mut rows = transactions(&self.path).into_iter();
        rows.find(|row| row.id == transaction).unwrap().category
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
    /// The bank says a feed's purchase has an amount, for the first time, again, or changed, or that it is gone. A feed whose connection is removed says nothing. When this is true, the same sync first sends a pending copy of the purchase with another amount, which counts for nothing.
    Say(usize, Option<i64>, bool),
    /// The bank sends a feed's purchase as pending, for the first time or again, also after it was posted.
    Pend(usize),
    /// One sync withdraws the purchases of both feeds of the first connection, in this order or the other one.
    Withdraw([usize; 2]),
    /// The bank moves a purchase of the first connection to the other one of its two feeds, under the same identifier.
    Move(usize),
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
    let file = (0..3_usize).prop_map(Beside::File).boxed();
    let both_live = prop::collection::vec(
        prop_oneof![9 => say.clone(), 3 => correct.clone(), 1 => file.clone()],
        5..16,
    );
    let first_gone = prop_oneof![3 => Just(0_usize), 2 => Just(1)].prop_map(Beside::Remove);
    let remove = (0..2_usize).prop_map(Beside::Remove);
    let later = prop::collection::vec(
        prop_oneof![3 => say, 6 => correct, 1 => remove, 1 => file],
        4..11,
    );
    (both_live, first_gone, later)
        .prop_map(|(before, removal, after)| [before, vec![removal], after].concat())
}

/// What the bank said of one of the three purchases: the feed that reports it now, its amount, and whether it is pending, or that it is gone. Then which of the two connections were removed by then.
type Spoken = (usize, Option<(usize, i64, bool)>, [bool; 2]);

/// A purchase that is still there: the feed that reported it last, the account it is in, its amount, and, while it is pending, the statement that said so. A pending purchase never counts, and is one with another only when that one went along with it.
type Told = (usize, AccountId, i64, Option<usize>);

/// Where the three purchases are and what their amounts are, with today's answers. A purchase goes along with an equal purchase of the same account that a statement changes, moves or withdraws when nobody spoke for its own feed any more, because its connection was removed before the statement. It knows nothing of links or of a correction.
fn told_beside(spoken: &[Spoken], answers: &[AccountId; 3]) -> [Option<Told>; 3] {
    let place = |purchase: usize| usize::from(purchase == 2);
    let mut now: [Option<Told>; 3] = [None; 3];
    for (at, &(purchase, said, removed)) in spoken.iter().enumerate() {
        let told = said
            .map(|(feed, amount, pending)| (feed, answers[feed], amount, pending.then_some(at)));
        if let Some((_, account, amount, pending)) = now[purchase] {
            for other in (0..3).filter(|other| *other != purchase) {
                let Some((feed, held, equal, waiting)) = now[other] else {
                    continue;
                };
                let silent = place(other) != place(purchase) && removed[place(other)];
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

    /// Two accounts of one connection, and one of a second connection that is live beside it and whose bank Plaid names only after the first is removed. Each reports, changes and withdraws one purchase, also as pending after it was posted, two of them also in one sync, and the bank moves a purchase between the first two, in any order with the removals, the corrections, and files that are imported, excluded and taken back. Each account counts exactly what a simple model of those statements and files says, once per amount. Two accounts of one connection never belong to one stored account, so the purchases a connection reports in an account never exceed the ones that count there, and neither do its refunds. A correction and the correction back give the same totals, and a refused one changes nothing.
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
                    if let Some(purchase) = purchase.filter(|_| !removed[place]) {
                        let identifier = format!("p-{purchase}");
                        let sent = amount.map(|amount| sent_by(name, &identifier, amount));
                        let copy = twice.then(|| waiting(sent_by(name, &identifier, 520)));
                        let gone: &[&str] = if amount.is_none() { &[&identifier] } else { &[] };
                        let (connection, item) = connections[place];
                        let changes = update(copy.into_iter().collect(), sent.into_iter().collect(), gone, &format!("c{step}"));
                        setup.send(connection, item, changes, minute);
                        reported[purchase] = amount.map(|_| feed);
                        spoken.push((purchase, amount.map(|amount| (feed, amount, false)), removed));
                    }
                }
                Beside::Pend(feed) => {
                    let (place, name) = feeds[feed];
                    let own = reported[feed].is_none().then_some(feed);
                    let purchase = reported.iter().position(|by| *by == Some(feed)).or(own);
                    if let Some(purchase) = purchase.filter(|_| !removed[place]) {
                        let told = told_beside(&spoken, &answers)[purchase];
                        let amount = told.map_or(500, |told| told.2);
                        let sent = waiting(sent_by(name, &format!("p-{purchase}"), amount));
                        let (connection, item) = connections[place];
                        setup.send(connection, item, update(vec![sent], vec![], &[], &format!("c{step}")), minute);
                        reported[purchase] = Some(feed);
                        spoken.push((purchase, Some((feed, amount, true)), removed));
                    }
                }
                Beside::Withdraw(order) => {
                    if !removed[0] && order.iter().all(|purchase| reported[*purchase].is_some()) {
                        let gone = order.map(|purchase| format!("p-{purchase}"));
                        let changes = update(vec![], vec![], &[&gone[0], &gone[1]], &format!("c{step}"));
                        setup.apply(changes, minute);
                        spoken.extend(order.map(|purchase| (purchase, None, removed)));
                        reported[..2].fill(None);
                    }
                }
                Beside::Move(purchase) => {
                    let amount = told_beside(&spoken, &answers)[purchase].map(|told| told.2);
                    if let (Some(from), Some(amount), false) = (reported[purchase], amount, removed[0]) {
                        let to = 1 - from;
                        if !reported.contains(&Some(to)) {
                            let sent = sent_by(feeds[to].1, &format!("p-{purchase}"), amount);
                            setup.apply(update(vec![sent], vec![], &[], &format!("c{step}")), minute);
                            reported[purchase] = Some(to);
                            spoken.push((purchase, Some((to, amount, false)), removed));
                        }
                    }
                }
                Beside::File(account) => files.toggle(&setup, accounts[account]),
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
                            Ok(_) if stays => answers[feed] = to,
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
            prop_assert!(answers[0] != answers[1]);
            let told = told_beside(&spoken, &answers).into_iter().flatten();
            let told: Vec<Told> = told.filter(|told| told.3.is_none()).collect();
            for (account, place) in accounts.into_iter().flat_map(|account| [(account, 0), (account, 1)]) {
                let listed = told.iter().filter(|(feed, held, ..)| *held == account && feeds[*feed].0 == place);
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
fn an_account_that_a_correction_gives_a_feed_counts_as_listed_and_one_without_a_feed_does_not() {
    let (setup, second, wrong) = wrong_new();
    let (batch, joined) = setup
        .correct(second, AGAIN, wrong, Some(setup.account))
        .unwrap();
    let corrected: i64 = setup
        .raw()
        .query_row(
            "SELECT created_at FROM batches WHERE id = ?1",
            [batch.unwrap().0],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(last_listed(&setup.path, joined), Some(corrected));
    assert_eq!(last_listed(&setup.path, wrong), None);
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
    // The new account has the bank and the last digits by which a later connection finds it.
    let rows = account_rows(&setup.path);
    let named = (rows[1].1.as_deref(), rows[1].2.as_deref());
    assert_eq!(named, (Some("First Bank"), Some("1111")));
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

/// The withdrawal also ended the report of the removed connection, so nothing reports the purchase as it was.
#[test]
fn a_purchase_that_comes_back_at_another_amount_after_a_reconnect_keeps_its_category() {
    let (setup, second) = connected_again(&[500]);
    setup.continue_account(setup.account, second, AGAIN);
    let sent = |amount| update(bought(AGAIN, "again", &[amount]), vec![], &[], "d1");
    setup.send(second, "item-2", sent(500), 2);
    let food = add_spending_category(&setup.path, "Food");
    setup.categorize(setup.counted(setup.account, 500)[0], food);
    let gone = update(vec![], vec![], &["again-0"], "d2");
    setup.send(second, "item-2", gone, 3);
    setup.send(second, "item-2", sent(600), 4);
    let counted = transactions(&setup.path)
        .into_iter()
        .filter(|row| row.counted);
    let counted: Vec<_> = counted.map(|row| (row.amount, row.category)).collect();
    assert_eq!(counted, [(600, Some(food))]);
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
fn a_second_new_answer_leaves_the_bank_account_alone_and_no_other_one_of_the_bank_may_join_it() {
    let setup = setup();
    setup.describe(setup.account, "First Bank", "1111");
    let bank = setup.connection;
    let card = add_account(&setup.path, bank, "account-card");
    setup.import_into(setup.account, &[10_000]);
    setup.apply(
        update(bought(FIRST_FEED, "p", &[10_000]), vec![], &[], "c1"),
        0,
    );
    let (_, new) = setup
        .correct(bank, FIRST_FEED, setup.account, None)
        .unwrap();
    let state = || (setup.holdings(), account_rows(&setup.path));
    let before = state();
    assert_eq!(
        [setup.account, card, new].map(|account| setup.total_of(account)),
        [10_000, 0, 10_000]
    );

    let again = setup.correct(bank, FIRST_FEED, new, None).unwrap();
    assert_eq!(again, (None, new));
    let error = setup
        .correct(bank, "account-card", card, Some(new))
        .unwrap_err();
    assert!(matches!(error, StorageError::AccountReportedAlready));
    assert_eq!(state(), before);

    setup.apply(
        update(bought(FIRST_FEED, "r", &[10_000]), vec![], &[], "c2"),
        1,
    );
    assert_eq!(
        [setup.account, card, new].map(|account| setup.total_of(account)),
        [10_000, 0, 20_000]
    );
}

#[test]
fn an_account_is_new_already_when_only_another_account_has_a_second_source() {
    let setup = setup();
    let other = add_account(&setup.path, setup.connection, SAVINGS);
    let sent = vec![
        sent_by(FIRST_FEED, "one", 500),
        sent_by(SAVINGS, "two", 700),
    ];
    setup.apply(update(sent, vec![], &[], "c1"), 0);
    setup.import_into(setup.account, &[500]);

    let answer = setup.correct(setup.connection, SAVINGS, other, None);

    assert_eq!(answer.unwrap(), (None, other));
}

#[test]
fn an_account_whose_purchase_another_connection_reported_before_is_not_new() {
    let (setup, second) = connected_again(&[500]);
    setup.continue_account(setup.account, second, AGAIN);
    let sent = bought(AGAIN, "again", &[500]);
    setup.send(second, "item-2", update(sent, vec![], &[], "d1"), 2);
    let (_, first) = setup
        .correct(setup.connection, FIRST_FEED, setup.account, None)
        .unwrap();

    let (_, new) = setup.correct(second, AGAIN, setup.account, None).unwrap();

    assert_ne!(new, setup.account);
    assert_eq!((setup.total_of(first), setup.total_of(new)), (500, 500));
    assert_eq!(setup.total(), 1_000);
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
fn the_answer_names_no_account_for_an_equal_purchase_of_another_day() {
    let (setup, second) = connected_again(&[1_000]);
    setup.continue_account(setup.account, second, AGAIN);
    add_account(&setup.path, second, SAVINGS);
    let next_day = Transaction {
        account_id: SAVINGS.to_owned(),
        ..posted("savings", 1_000, "2026-12-02", "SHOP")
    };
    let sent = vec![sent_by(AGAIN, "again", 2_000), next_day];
    setup.send(second, "item-2", update(sent, vec![], &[], "d1"), 2);

    let (_, corrected) = setup.corrected(second, AGAIN, setup.account, None).unwrap();

    assert_eq!(corrected.unsure, []);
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

    // Each purchase is where it was, and the one the file kept counted has its bank report and its category. Nothing reports the two left in the other account, so they have none.
    setup
        .correct(setup.connection, FIRST_FEED, new, Some(old))
        .unwrap();
    assert_eq!(stored()[..3], before);
    assert_eq!(stored()[3..], [(new, false, None); 2]);
    assert_eq!((setup.total_of(old), setup.total_of(new)), (300, 0));

    // The category is there again when the purchase is.
    setup
        .correct(setup.connection, FIRST_FEED, old, Some(new))
        .unwrap();
    assert_eq!(stored(), corrected);
    assert_eq!((setup.total_of(old), setup.total_of(new)), (100, 300));
}

/// A file and the bank report one purchase with a category. While a wrong answer makes them two, the owner gives the bank's another one. When they are one again, the later category shows, and each has its own again when they part.
#[test]
fn a_purchase_brings_its_later_category_to_the_row_of_a_file_and_takes_it_along_again() {
    let setup = setup();
    let [coffee, tea] = ["Coffee", "Tea"].map(|name| add_spending_category(&setup.path, name));
    let old = setup.account;
    setup.import_into(old, &[500]);
    setup.send(
        setup.connection,
        "item-1",
        update(bought(FIRST_FEED, "one", &[500]), vec![], &[], "c1"),
        1,
    );
    setup.categorize(setup.counted(old, 500)[0], coffee);
    let correct = |from, to| {
        setup
            .correct(setup.connection, FIRST_FEED, from, to)
            .unwrap()
            .1
    };
    let shown = |account| (setup.total_of(account), setup.category(account, 500));

    let new = correct(old, None);
    assert_eq!([shown(old), shown(new)], [(500, Some(coffee)); 2]);
    setup.categorize(setup.counted(new, 500)[0], tea);
    for _ in 0..2 {
        correct(new, Some(old));
        assert_eq!((setup.total(), shown(old)), (500, (500, Some(tea))));
        correct(old, Some(new));
        assert_eq!((setup.total(), shown(old)), (1_000, (500, Some(coffee))));
        assert_eq!(shown(new), (500, Some(tea)));
    }
}

/// A purchase with a category leaves two equal ones of the other connection, and comes back.
#[test]
fn a_correction_and_the_way_back_give_no_category_to_a_purchase_that_had_none() {
    let (setup, _, wrong) = posted_again(&[500, 500]);
    let food = add_spending_category(&setup.path, "Food");
    setup.categorize(setup.counted(setup.account, 500)[0], food);
    let shown = |account| -> Vec<_> {
        let rows = transactions(&setup.path).into_iter();
        let rows = rows.filter(|row| row.counted && row.account == account);
        let mut shown: Vec<_> = rows.map(|row| row.category).collect();
        shown.sort_unstable();
        shown
    };
    let before = [vec![None, Some(food)], vec![None; 2]];
    assert_eq!([shown(setup.account), shown(wrong)], before);

    for (from, to) in [(setup.account, wrong), (wrong, setup.account)] {
        setup
            .correct(setup.connection, FIRST_FEED, from, Some(to))
            .unwrap();
    }

    assert_eq!([shown(setup.account), shown(wrong)], before);
}

/// The categories of the counted transactions of `account`, in order.
fn shown(setup: &Setup, account: AccountId) -> Vec<Option<i64>> {
    let rows = transactions(&setup.path).into_iter();
    let rows = rows.filter(|row| row.counted && row.account == account);
    let mut shown: Vec<_> = rows.map(|row| row.category).collect();
    shown.sort_unstable();
    shown
}

/// What happens to the category of a purchase between a correction and the way back.
#[derive(Clone, Copy, Debug)]
enum Between {
    /// Another category is set on it, and that is undone.
    SetAndUndone,
    /// Another category is set on it.
    Set,
    /// Its category is merged into another one.
    Merged,
    /// The rule that set it gets another category.
    RuleChanged,
}

/// A purchase with a category is one with an equal one of the other connection for a while. What sets a category meanwhile sets it on both purchases, and what only changes the one that was set before does not.
#[test]
fn only_a_category_set_while_two_purchases_were_one_is_there_on_both_after_they_part() {
    for between in [
        Between::SetAndUndone,
        Between::Set,
        Between::Merged,
        Between::RuleChanged,
    ] {
        let (setup, _, wrong) = posted_again(&[500, 500]);
        let [food, rent] =
            ["Food", "Rent"].map(|name| CategoryId(add_spending_category(&setup.path, name)));
        let (_, key) = setup
            .owner(Operation::CreateKey, |journal| {
                journal.create_key("claude", KeyKind::Full, &[1; 32])
            })
            .unwrap();
        let agent = Actor::Agent(key);
        let purchase = setup.counted(setup.account, 500)[0];
        let merchant =
            matches!(between, Between::RuleChanged).then(|| BankText::new("SHOP".to_owned()));
        let (_, made) = setup
            .by(agent, Operation::Classify, move |journal| {
                journal.classify(purchase, food, merchant.as_ref())
            })
            .unwrap();
        setup
            .correct(setup.connection, FIRST_FEED, setup.account, Some(wrong))
            .unwrap();

        let holds = transactions(&setup.path)
            .into_iter()
            .find(|row| row.counted && row.category == Some(food.0))
            .unwrap()
            .id;
        let replace =
            move |journal: &mut Journal<'_>| journal.correct_transaction(holds, food, rent);
        match between {
            Between::SetAndUndone => {
                let (set, _) = setup.by(agent, Operation::Correct, replace).unwrap();
                setup
                    .by(agent, Operation::Undo, move |journal| {
                        journal.undo(set.unwrap())
                    })
                    .unwrap();
            }
            Between::Set => {
                setup.by(agent, Operation::Correct, replace).unwrap();
            }
            Between::Merged => {
                let change = CategoryChange::Merge {
                    category: food,
                    into: rent,
                };
                let (_, request) = setup
                    .by(agent, Operation::EditCategories, move |journal| {
                        journal.request_category(key, &change)
                    })
                    .unwrap();
                setup
                    .owner(Operation::ApproveCategoryRequest, move |journal| {
                        journal.approve_category_request(request, AnsweredBy::OwnerCommand)
                    })
                    .unwrap();
            }
            Between::RuleChanged => {
                let Classified::Rule { id } = made else {
                    panic!("a merchant makes a rule");
                };
                setup
                    .by(agent, Operation::Correct, move |journal| {
                        journal.correct_rule(id, food, rent)
                    })
                    .unwrap();
            }
        }
        setup
            .correct(setup.connection, FIRST_FEED, wrong, Some(setup.account))
            .unwrap();

        let (own, other) = match between {
            Between::SetAndUndone => (vec![None, Some(food.0)], vec![None; 2]),
            Between::Set => (vec![None, Some(rent.0)], vec![None, Some(rent.0)]),
            Between::Merged | Between::RuleChanged => (vec![None, Some(rent.0)], vec![None; 2]),
        };
        assert_eq!(shown(&setup, setup.account), own, "{between:?}");
        assert_eq!(shown(&setup, wrong), other, "{between:?}");
        assert_eq!(setup.total(), 2_000, "{between:?}");
    }
}

/// How both copies of a purchase, one of each connection, get a category.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Sorted {
    /// Food by one call for each.
    Apart,
    /// Food by one call.
    AtOnce,
    /// Food for the older one and Rent for the newer one, by one call.
    AtOnceInTwo,
    /// Food by one rule.
    ByRule,
    /// Food by the merge of a category that one call for each set.
    ByMerge,
}

/// Two equal purchases that the bank reports for the second time, one with Food and one with Rent. After the removed connection reported them, the bank withdrew one, replaced the identifier of the other, and sent the first again. A correction parts the two connections, and the removed one takes Rent along to the transaction where the purchase with Food was. After the way back each purchase has its own category, and an undo takes only that one. Each keeps its own when the withdrawn one comes back, and through another correction and its way back.
#[test]
fn the_way_back_of_a_correction_keeps_the_category_of_each_purchase() {
    for (food_kind, rent_kind, spending, transfers) in [
        ("spending", "spending", 1000, 0),
        ("transfer", "spending", 500, 500),
        ("spending", "transfer", 500, 500),
    ] {
        for undone in [None, Some("again-2"), Some("again-0")] {
            let (setup, second, wrong) = posted_again(&[500, 500]);
            let [food, rent] = [("Food", food_kind), ("Rent", rent_kind)].map(|(name, kind)| {
                add_category(&setup.path, name, kind);
                let id = "SELECT id FROM categories WHERE name = ?1";
                setup.raw().query_row(id, [name], |row| row.get(0)).unwrap()
            });
            let created = setup.owner(Operation::CreateKey, |journal| {
                journal.create_key("claude", KeyKind::Full, &[1; 32])
            });
            let agent = Actor::Agent(created.unwrap().1);
            let on = |identifier: &str| {
                let live = "SELECT transaction_id FROM transaction_links WHERE source_identifier = ?1 AND removed_at IS NULL";
                let id = setup.raw().query_row(live, [identifier], |row| row.get(0));
                TransactionId(id.unwrap())
            };
            let sort = |identifier: &str, category: i64| {
                let row = on(identifier);
                let sorted = setup.by(agent, Operation::Classify, move |journal| {
                    journal.classify(row, CategoryId(category), None)
                });
                sorted.unwrap().0.unwrap()
            };
            let send = |sent: &[&str], withdrawn: &[&str], minute: i64| {
                let sent = sent.iter().map(|id| sent_by(AGAIN, id, 500)).collect();
                let changes = update(sent, vec![], withdrawn, &format!("d{minute}"));
                setup.send(second, "item-2", changes, minute);
            };
            let shown = || ["again-2", "again-0"].map(|id| setup.category_of(on(id)));
            setup
                .correct(setup.connection, FIRST_FEED, setup.account, Some(wrong))
                .unwrap();
            let first = sort("again-0", food);
            send(&[], &["again-0"], 3);
            send(&["again-2"], &["again-1"], 4);
            send(&["again-0"], &[], 5);
            let later = sort("again-0", rent);
            assert_eq!((shown(), setup.total()), ([Some(food), Some(rent)], 1000));

            let (_, apart) = setup.correct(second, AGAIN, wrong, None).unwrap();
            assert_eq!((shown(), setup.total()), ([Some(food), Some(rent)], 2000));
            setup.correct(second, AGAIN, apart, Some(wrong)).unwrap();

            assert_eq!((shown(), setup.total()), ([Some(food), Some(rent)], 1000));
            assert_eq!(setup.counted(wrong, 500).len(), 2);
            let (from, to) = (day("2026-12-01"), day("2026-12-31"));
            let overview = setup.database.read(move |reader| reader.overview(from, to));
            let overview = overview.blocking_recv().unwrap().unwrap();
            let spent: i64 = overview.spending.iter().map(|one| one.total.count()).sum();
            assert_eq!(
                (spent, overview.transfers.total.count()),
                (spending, transfers)
            );
            if let Some(undone) = undone {
                let batch = if undone == "again-2" { first } else { later };
                setup
                    .by(agent, Operation::Undo, move |journal| journal.undo(batch))
                    .unwrap();
                let left = [("again-2", food), ("again-0", rent)]
                    .map(|(id, category)| (id != undone).then_some(category));
                assert_eq!(shown(), left, "undone: {undone}");
                continue;
            }

            send(&[], &["again-0"], 6);
            assert_eq!(setup.category_of(on("again-2")), Some(food));
            send(&["again-0"], &[], 7);
            assert_eq!((shown(), setup.total()), ([Some(food), Some(rent)], 1000));
            let (_, apart) = setup.correct(second, AGAIN, wrong, None).unwrap();
            assert_eq!((shown(), setup.total()), ([Some(food), Some(rent)], 2000));
            setup.correct(second, AGAIN, apart, Some(wrong)).unwrap();
            assert_eq!((shown(), setup.total()), ([Some(food), Some(rent)], 1000));
        }
    }
}

/// One purchase has Food in one account and, after a correction of the older connection, Rent in another one. It shows Rent after the way back, also when the bank gave it a new identifier and the report with Rent ends: for one purchase the category set last counts. [`a_transaction_shows_the_category_set_last_when_a_purchase_with_another_one_comes_back`] is the same from the other side.
#[test]
fn a_purchase_shows_the_category_set_last_when_the_report_it_was_set_on_comes_back() {
    for renamed in [false, true] {
        let (setup, second) = connected_again(&[500]);
        setup.continue_account(setup.account, second, AGAIN);
        let send = |sent: &str, withdrawn: &[&str], minute: i64| {
            let sent = vec![sent_by(AGAIN, sent, 500)];
            let changes = update(sent, vec![], withdrawn, &format!("d{minute}"));
            setup.send(second, "item-2", changes, minute);
        };
        send("again-0", &[], 2);
        let [food, rent] = ["Food", "Rent"].map(|name| add_spending_category(&setup.path, name));
        let shown = |account| setup.category_of(setup.counted(account, 500)[0]);
        setup.categorize(setup.counted(setup.account, 500)[0], food);
        let (_, apart) = setup
            .correct(setup.connection, FIRST_FEED, setup.account, None)
            .unwrap();
        setup.categorize(setup.counted(apart, 500)[0], rent);
        if renamed {
            send("again-1", &["again-0"], 3);
        }
        assert_eq!(
            [shown(setup.account), shown(apart)],
            [Some(food), Some(rent)]
        );

        setup
            .correct(setup.connection, FIRST_FEED, apart, Some(setup.account))
            .unwrap();

        assert_eq!(setup.total(), 500);
        assert_eq!(shown(setup.account), Some(rent), "renamed: {renamed}");
    }
}

/// Three purchases are one: two withdrawn ones with Food and Rent, and a live one without a category. The transaction shows Rent, and keeps it when a correction moves the one with Food away and back.
#[test]
fn a_live_purchase_without_a_category_keeps_the_one_it_shows_when_a_withdrawn_one_comes_back() {
    let setup = setup();
    let [food, rent] = ["Food", "Rent"].map(|name| add_spending_category(&setup.path, name));
    // The provider names the bank of the later connections late, so all three can be live together until then.
    let [second, third] = ["item-2", "item-3"]
        .map(|item| crate::storage::testing::add_connection(&setup.path, item, item));
    let feeds = [
        (setup.connection, "item-1", FIRST_FEED, setup.account),
        (
            second,
            "item-2",
            AGAIN,
            add_account(&setup.path, second, AGAIN),
        ),
        (
            third,
            "item-3",
            THIRD,
            add_account(&setup.path, third, THIRD),
        ),
    ];
    let [with_food, with_rent, without] = feeds;
    for (at, (connection, item, feed, _)) in (1..).zip([with_rent, with_food, without]) {
        let sent = update(bought(feed, item, &[2_000]), vec![], &[], &format!("s{at}"));
        setup.send(connection, item, sent, at);
    }
    let joined = without.3;
    for (at, ((connection, item, _, account), category)) in
        (4..).zip([(with_food, food), (with_rent, rent)])
    {
        setup.categorize(setup.counted(account, 2_000)[0], category);
        let gone = update(vec![], vec![], &[&format!("{item}-0")], &format!("w{at}"));
        setup.send(connection, item, gone, at);
        name_bank(&setup.path, connection, "bank-1");
        setup.remove(connection, at + 2);
    }
    name_bank(&setup.path, third, "bank-1");
    for (connection, _, feed, account) in [with_rent, with_food] {
        setup
            .correct(connection, feed, account, Some(joined))
            .unwrap();
    }
    let shows = || (setup.total(), setup.category(joined, 2_000));
    assert_eq!(shows(), (2_000, Some(rent)));

    let (connection, _, feed, _) = with_food;
    let (_, apart) = setup.correct(connection, feed, joined, None).unwrap();
    assert_eq!(shows(), (2_000, Some(rent)));
    setup
        .correct(connection, feed, apart, Some(joined))
        .unwrap();

    assert_eq!(shows(), (2_000, Some(rent)));
}

/// The history of [`the_way_back_of_a_correction_keeps_the_category_of_each_purchase`], checked by what the random histories check.
#[test]
fn a_random_history_finds_a_category_that_the_way_back_replaces() {
    let [first, second] = [0, 1].map(|place| pick(place, 2));
    let steps = [
        StoryStep::Move(1, Some(0)),
        StoryStep::Classify(first, 0),
        StoryStep::WithdrawOrSendAgain(first),
        StoryStep::Rename(second),
        StoryStep::WithdrawOrSendAgain(first),
        StoryStep::Classify(second, 1),
        StoryStep::Move(1, None),
        StoryStep::CorrectBack,
    ];

    Story::new(2, false).play(&steps).unwrap();
}

/// What was set on a withdrawn purchase and on a live one of the same transaction, which shows a category of the withdrawn one, in one case of [`the_check_of_a_moved_purchase_finds_the_category_of_a_withdrawn_one`].
#[derive(Clone, Copy, Debug, PartialEq)]
enum LiveAndWithdrawn {
    /// Each has its own.
    EachItsOwn,
    /// The same, and a second live purchase there has none.
    AnotherHasNone,
    /// The withdrawn one had the category that shows, and got that of the live one after it.
    EarlierOfBoth,
    /// The withdrawn one had a category that the live one had too, but the live one got another one since.
    ReplacedOnLive,
    /// The withdrawn one had the category of the live one, and got the one that shows after it.
    LaterOfBoth,
    /// The live one has none.
    LiveHasNone,
    /// One call set the category on several purchases.
    OneCall,
    /// No correction moved a purchase to the transaction or from it.
    NotMoved,
    /// The category that shows was set on none of them.
    SetOnNone,
    /// It was set on the live one too, which has another one since and was there before the correction.
    SetOnLiveToo,
    /// The withdrawn one is that of an excluded file.
    OfAnExcludedFile,
    /// The same, and the file has another category since.
    ReplacedOnAnExcludedFile,
    /// The withdrawn one is beside an excluded file with another category, and a file of another transaction has the one that shows.
    BesideAnExcludedFile,
}

/// After a correction a transaction shows the category of a withdrawn purchase there, and the check of the random tests refuses it when a live one has its own. It accepts it when both were one purchase as far as one can tell, and the category that shows was set last.
#[test]
fn the_check_of_a_moved_purchase_finds_the_category_of_a_withdrawn_one() {
    for (case, accepted) in [
        (LiveAndWithdrawn::EachItsOwn, false),
        (LiveAndWithdrawn::AnotherHasNone, false),
        (LiveAndWithdrawn::EarlierOfBoth, false),
        (LiveAndWithdrawn::ReplacedOnLive, false),
        (LiveAndWithdrawn::LaterOfBoth, true),
        (LiveAndWithdrawn::LiveHasNone, true),
        (LiveAndWithdrawn::OneCall, true),
        (LiveAndWithdrawn::NotMoved, true),
        (LiveAndWithdrawn::SetOnNone, true),
        (LiveAndWithdrawn::SetOnLiveToo, true),
        (LiveAndWithdrawn::OfAnExcludedFile, true),
        (LiveAndWithdrawn::ReplacedOnAnExcludedFile, false),
        (LiveAndWithdrawn::BesideAnExcludedFile, false),
    ] {
        let mut story = Story::new(2, false);
        story.play(&[StoryStep::Move(0, Some(1))]).unwrap();
        let connection = story.feeds[1].0.0;
        let excluded = matches!(
            case,
            LiveAndWithdrawn::OfAnExcludedFile
                | LiveAndWithdrawn::ReplacedOnAnExcludedFile
                | LiveAndWithdrawn::BesideAnExcludedFile
        );
        if excluded {
            let account = story.feeds[1].2;
            story.setup.import_into_any(account, &[500, 500]);
            story.setup.exclude(ImportId(1));
        }
        let [live, withdrawn] = ["again-0", "ended"].map(|name| (connection, name.to_owned()));
        let sources = story.sources();
        let on = sources[&live].0;
        let mut there = sources
            .keys()
            .filter(|source| source.0 != 0 && sources[*source].0 == on);
        let another = there.find(|source| **source != live).unwrap().clone();
        let elsewhere = sources.values().find(|(id, _)| *id != on).unwrap().0;
        let [first, other, shows] = story.categories.map(|category| {
            story.setup.categorize(TransactionId(on), category.0);
            story.showing(on).unwrap()
        });
        let end = "INSERT INTO transaction_links
                 (transaction_id, provider_connection_id, provider_account, source_identifier, removed_at)
             SELECT transaction_id, provider_connection_id, provider_account, 'ended', 9
             FROM transaction_links WHERE source_identifier = 'again-0' AND removed_at IS NULL";
        assert_eq!(story.setup.raw().execute(end, []).unwrap(), 1);
        let (ended, lives) = match case {
            LiveAndWithdrawn::EarlierOfBoth => (vec![shows, first], vec![first]),
            LiveAndWithdrawn::ReplacedOnLive => (vec![first, shows], vec![first, other]),
            LiveAndWithdrawn::LaterOfBoth => (vec![first, shows], vec![first]),
            LiveAndWithdrawn::LiveHasNone => (vec![shows], vec![]),
            LiveAndWithdrawn::SetOnNone => (vec![other], vec![first]),
            LiveAndWithdrawn::SetOnLiveToo => (vec![shows], vec![shows, first]),
            _ => (vec![shows], vec![first]),
        };
        let files: Vec<_> = sources.iter().filter(|(source, _)| source.0 == 0).collect();
        assert_eq!(files.len(), if excluded { 2 } else { 0 });
        for (file, at) in files {
            let here = at.0 == on;
            let of_file = match case {
                LiveAndWithdrawn::ReplacedOnAnExcludedFile if here => vec![shows, other],
                LiveAndWithdrawn::OfAnExcludedFile if here => vec![shows],
                LiveAndWithdrawn::BesideAnExcludedFile if !here => vec![shows],
                _ => vec![other],
            };
            story.set.insert(file.clone(), of_file);
        }
        if case != LiveAndWithdrawn::OfAnExcludedFile {
            story.set.insert(withdrawn, ended);
        }
        story.set.insert(live.clone(), lives);
        if case == LiveAndWithdrawn::AnotherHasNone {
            story.set.insert(another.clone(), vec![]);
        }
        if case == LiveAndWithdrawn::OneCall {
            story.shared.insert(shows.0);
        }
        let moved = if case == LiveAndWithdrawn::SetOnLiveToo {
            &another
        } else {
            &live
        };
        let mut before = story.sources();
        if case != LiveAndWithdrawn::NotMoved {
            before.get_mut(moved).unwrap().0 = elsewhere;
        }

        let checked = story.keeps(&Shown::new(), &before);

        assert_eq!(checked.is_ok(), accepted, "{case:?}: {checked:?}");
    }
}

/// Three equal purchases. The second gets Food and is withdrawn, and the third gets a new identifier and takes its place. A correction makes the first one a transaction with the withdrawn one, so it shows Food, which nobody set on it (the limit of ADR-0006 decision 14). Another correction and its way back end that, and the third keeps Food.
#[test]
fn a_category_that_a_purchase_only_borrowed_ends_with_a_later_correction() {
    let mut story = Story::new(3, true);
    let shown = |story: &Story| {
        let connection = story.feeds[1].0.0;
        let shown = story.shown();
        let shown = [0, 2].map(|place| {
            let source = (connection, story.sent[place].identifier.clone());
            shown[&source].1.is_some()
        });
        (shown, story.setup.total())
    };
    let steps = [
        StoryStep::Move(0, None),
        StoryStep::WithdrawOrSendAgain(pick(0, 3)),
        StoryStep::Classify(pick(0, 5), 0),
        StoryStep::WithdrawOrSendAgain(pick(1, 3)),
        StoryStep::Rename(pick(2, 3)),
        StoryStep::WithdrawOrSendAgain(pick(0, 3)),
    ];
    story.play(&steps).unwrap();
    assert_eq!(shown(&story), ([false, true], 2_500));

    story.play(&[StoryStep::Move(1, None)]).unwrap();
    assert_eq!(shown(&story), ([true, true], 2_500));

    let there_and_back = StoryStep::Correct(pick(0, 2), pick(1, 3), true);
    story.play(&[there_and_back]).unwrap();
    assert_eq!(shown(&story), ([false, true], 2_500));
}

/// Whose category ends on a purchase in one case of [`the_check_of_the_way_back_accepts_only_the_end_of_a_borrowed_category`].
#[derive(Clone, Copy, Debug, PartialEq)]
enum Ended {
    /// That of another purchase, which was one transaction with it and still shows it.
    Borrowed,
    /// The same, and the other purchase was withdrawn.
    BorrowedFromWithdrawn,
    /// Its own, and another purchase has the same.
    Own,
    /// One that nobody set.
    Nobodys,
    /// That of another purchase, which shows it no longer either.
    LostByBoth,
    /// That of another purchase, which was never one transaction with it.
    NeverTogether,
    /// That of a withdrawn purchase, which is still one transaction with it.
    StillTogether,
    /// The same, and another report of that purchase still shows it on another transaction.
    StillTogetherAndElsewhere,
    /// One that the other purchase had before it got another one.
    AnEarlierOne,
    /// That of another purchase, and it shows another category instead of none.
    Replaced,
    /// That of a withdrawn purchase, and an equal one is reported in its place, which shows none. The history has a file.
    Swapped,
}

/// The way back leaves a purchase without the category it showed. The check accepts that only when the purchase had borrowed it, and the one it was set on is on another transaction and still shows it or was withdrawn.
#[test]
fn the_check_of_the_way_back_accepts_only_the_end_of_a_borrowed_category() {
    for ended in [
        Ended::Borrowed,
        Ended::BorrowedFromWithdrawn,
        Ended::Own,
        Ended::Nobodys,
        Ended::LostByBoth,
        Ended::NeverTogether,
        Ended::StillTogether,
        Ended::StillTogetherAndElsewhere,
        Ended::AnEarlierOne,
        Ended::Replaced,
        Ended::Swapped,
    ] {
        let mut story = Story::new(3, false);
        let connection = story.feeds[1].0.0;
        let still_together = matches!(
            ended,
            Ended::StillTogether | Ended::StillTogetherAndElsewhere
        );
        let [mut here, mut other] =
            ["again-0", "again-1"].map(|name| (connection, name.to_owned()));
        if still_together {
            story.play(&[StoryStep::Move(0, Some(1))]).unwrap();
            other = (story.feeds[0].0.0, "old-0".to_owned());
            let sources = story.sources();
            let mut there = sources.iter().filter(|(_, at)| **at == sources[&other]);
            here = there
                .find(|(source, _)| **source != other)
                .unwrap()
                .0
                .clone();
        }
        let [food, rent, _] = story.categories.map(|category| category.0);
        let conn = story.setup.raw();
        if ended != Ended::Nobodys {
            let on = story.sources()[&other].0;
            story.setup.categorize(TransactionId(on), food);
            let set = story.showing(on).unwrap();
            story.set.entry(other.clone()).or_default().push(set);
            if ended == Ended::AnEarlierOne {
                story.setup.categorize(TransactionId(on), rent);
                let later = story.showing(on).unwrap();
                story.set.get_mut(&other).unwrap().push(later);
            }
            if ended != Ended::NeverTogether {
                let sets = story.set[&other].clone();
                story.near.entry(here.clone()).or_default().extend(sets);
            }
            if ended == Ended::Own {
                story.set.entry(here.clone()).or_default().push(set);
            }
            if ended == Ended::LostByBoth || still_together {
                let lost = "UPDATE transactions SET category_id = NULL, category_set_by_batch_id = NULL WHERE id = ?1";
                conn.execute(lost, [on]).unwrap();
            }
        }
        if matches!(ended, Ended::BorrowedFromWithdrawn | Ended::Swapped) || still_together {
            let end = "UPDATE transaction_links SET removed_at = 9 WHERE source_identifier = ?1";
            conn.execute(end, [&other.1]).unwrap();
        }
        if ended == Ended::StillTogetherAndElsewhere {
            let mut sources = story.sources().into_iter();
            let elsewhere = sources.find(|(_, at)| at.1 && at.0 != story.sources()[&here].0);
            let (source, (on, _)) = elsewhere.unwrap();
            let set = story.set[&other][0];
            let shows = "UPDATE transactions SET category_id = ?2, category_set_by_batch_id = ?3 WHERE id = ?1";
            conn.execute(shows, [on, set.1.0, set.0.0]).unwrap();
            story.set.insert(source, vec![set]);
        }
        if ended == Ended::Replaced {
            let replaced = "UPDATE transactions SET category_id = ?2,
                 category_set_by_batch_id = (SELECT max(id) FROM batches) WHERE id = ?1";
            conn.execute(replaced, [story.sources()[&here].0, rent])
                .unwrap();
        }
        let equal = (connection, "again-2".to_owned());
        let mut shown = story.shown();
        if ended == Ended::Swapped {
            story.files.push(false);
            story.sync(vec![], vec![], &["again-0"]);
            shown.remove(&equal);
        }
        let mut before = story.sources();
        if ended == Ended::Swapped {
            let [was, is] = [before[&here], before[&equal]];
            before.insert(here.clone(), is);
            before.insert(equal, was);
        }
        shown.get_mut(&here).unwrap().1 = Some(food);

        let checked = story.comes_back(&before, &shown, &Shown::new());

        let borrowed = matches!(ended, Ended::Borrowed | Ended::BorrowedFromWithdrawn);
        assert_eq!(checked.is_ok(), borrowed, "{ended:?}: {checked:?}");
    }
}

/// A removed bank had two purchases of 5.00, and the new connection reports one that leaves the amount twice. Under its identifier it comes back to the same transaction, so it takes only one of the two along. Under a new identifier it can come to the other transaction and takes that purchase along too. Both are the open fault #573, and this is how much the random tests accept for it.
#[test]
fn a_purchase_takes_a_second_one_along_only_under_a_new_identifier() {
    let named = |name: &str, amount| sent_by(AGAIN, name, amount);
    let came = |name: &str| update(vec![named(name, 500)], vec![], &[], "d1");
    let changed = |amount| update(vec![], vec![named("again-0", amount)], &[], "d2");
    let gone = |name: &str| update(vec![], vec![], &[name], "d2");
    let renamed = update(vec![named("again-1", 500)], vec![], &["again-0"], "d2");
    let ways = [
        (
            vec![came("again-0"), changed(600), changed(500), changed(600)],
            [2, 1, 2, 1],
        ),
        (
            vec![
                came("again-0"),
                gone("again-0"),
                came("again-0"),
                gone("again-0"),
            ],
            [2, 1, 2, 1],
        ),
        (
            vec![
                came("again-0"),
                gone("again-0"),
                came("again-1"),
                gone("again-1"),
            ],
            [2, 1, 1, 0],
        ),
        (
            vec![came("again-0"), renamed, gone("again-1")],
            [2, 1, 0, 0],
        ),
    ];
    for (updates, least) in ways {
        let (setup, second) = connected_again(&[500; 2]);
        setup.continue_account(setup.account, second, AGAIN);
        for ((at, update), least) in (2..).zip(updates).zip(least) {
            setup.send(second, "item-2", update, at);
            let held = setup.counted(setup.account, 500).len();
            assert!((least..=2).contains(&held), "{held} of at least {least}");
        }
    }
}

/// A removed bank had two purchases of 5.00. The new connection reports one while it is pending, and posts it under another identifier, as banks do. Both stay counted.
#[test]
fn a_pending_purchase_posted_under_another_identifier_takes_no_old_one_along() {
    for withdrawn in [&["again-0"][..], &[]] {
        let (setup, second) = connected_again(&[500; 2]);
        setup.continue_account(setup.account, second, AGAIN);
        let pending = Transaction {
            pending: true,
            ..sent_by(AGAIN, "again-0", 500)
        };
        let posted = Transaction {
            pending_transaction_id: Some("again-0".to_owned()),
            ..sent_by(AGAIN, "again-1", 500)
        };
        let updates = [
            update(vec![pending], vec![], &[], "d1"),
            update(vec![posted], vec![], withdrawn, "d2"),
        ];
        for (at, update) in (2..).zip(updates) {
            setup.send(second, "item-2", update, at);
            assert_eq!(setup.counted(setup.account, 500).len(), 2);
        }
    }
}

/// Where the category comes from that appears on a purchase in one case of [`the_check_of_the_way_back_accepts_a_new_category_only_from_a_withdrawn_report`].
#[derive(Clone, Copy, Debug, PartialEq)]
enum Appears {
    /// The withdrawn report of another connection brings it.
    WithTheReport,
    /// The same, and the purchase showed another one before.
    InsteadOfAnother,
    /// The same, and the purchase had one of its own.
    BesideItsOwn,
    /// Nobody set it.
    FromNobody,
    /// The report had it before it got another one.
    FromAnEarlierChoice,
    /// The report is of the same connection.
    OfTheSameConnection,
    /// The report was live before the correction, and an equal purchase is reported in its place.
    WithdrawnByTheCorrection,
    /// The report is that of an excluded file.
    OfAnExcludedFile,
    /// The report was with the purchase before, and both came here.
    WithItBefore,
    /// The report was here before, and the purchase came to it.
    HereBefore,
    /// The report is on another transaction.
    FromElsewhere,
    /// Another purchase of the transaction was given one later.
    WithALaterOne,
}

/// The way back gives a purchase a category that it did not show before. The check accepts that only for the open fault #584.
#[test]
fn the_check_of_the_way_back_accepts_a_new_category_only_from_a_withdrawn_report() {
    for case in [
        Appears::WithTheReport,
        Appears::InsteadOfAnother,
        Appears::BesideItsOwn,
        Appears::FromNobody,
        Appears::FromAnEarlierChoice,
        Appears::OfTheSameConnection,
        Appears::WithdrawnByTheCorrection,
        Appears::OfAnExcludedFile,
        Appears::WithItBefore,
        Appears::HereBefore,
        Appears::FromElsewhere,
        Appears::WithALaterOne,
    ] {
        let mut story = Story::new(2, true);
        let [older, newer] = [0, 1].map(|place| story.feeds[place].0.0);
        if case == Appears::OfAnExcludedFile {
            let account = story.feeds[1].2;
            story.setup.import_into_any(account, &[500, 500]);
            story.setup.exclude(ImportId(1));
        }
        let sources = story.sources();
        let here = (newer, "again-0".to_owned());
        let (on, _) = sources[&here];
        let report = if case == Appears::OfTheSameConnection {
            (newer, "again-1".to_owned())
        } else {
            let of = if case == Appears::OfAnExcludedFile {
                0
            } else {
                older
            };
            let mut there = sources.iter().filter(|(_, at)| at.0 == on);
            there.find(|(source, _)| source.0 == of).unwrap().0.clone()
        };
        let mut others = sources
            .keys()
            .filter(|source| source.0 != 0 && **source != here && **source != report);
        let another = others.next().unwrap().clone();
        let elsewhere = sources.values().find(|at| at.0 != on).unwrap().0;
        let [food, rent, _] = story.categories.map(|category| category.0);
        story.setup.categorize(TransactionId(on), rent);
        let earlier = story.showing(on).unwrap();
        story.setup.categorize(TransactionId(on), food);
        let set = story.showing(on).unwrap();
        let later = (BatchId(set.0.0 + 1), earlier.1);
        // The program never moves a link. Here the case is planted.
        let free = "DROP TRIGGER transaction_links_keep_their_facts";
        story.setup.raw().execute(free, []).unwrap();
        let put = |source: &Source, at: i64, live: bool| {
            let removed = "UPDATE transaction_links SET transaction_id = ?3, removed_at = CASE WHEN ?4 THEN NULL ELSE ifnull(removed_at, ?5) END
                 WHERE provider_connection_id = ?1 AND source_identifier = ?2";
            let values = rusqlite::params![source.0, source.1, at, live, 1];
            assert_eq!(story.setup.raw().execute(removed, values).unwrap(), 1);
        };
        for other in others {
            put(other, elsewhere, false);
        }
        let swapped = case == Appears::WithdrawnByTheCorrection;
        let there = if case == Appears::WithALaterOne {
            on
        } else {
            elsewhere
        };
        put(&another, there, swapped);
        let is = if case == Appears::FromElsewhere {
            elsewhere
        } else {
            on
        };
        if case != Appears::OfAnExcludedFile {
            put(&report, is, false);
        }
        let of_report = match case {
            Appears::FromNobody => vec![],
            Appears::FromAnEarlierChoice => vec![set, (set.0, earlier.1)],
            _ => vec![earlier, set],
        };
        story.set.insert(report.clone(), of_report);
        if case == Appears::BesideItsOwn {
            story.set.insert(here.clone(), vec![earlier]);
        }
        if case == Appears::WithALaterOne {
            story.set.insert(another.clone(), vec![later]);
        }
        let mut before = story.sources();
        let mut shown = story.shown();
        if swapped {
            let equal = shown.remove(&another).unwrap();
            shown.insert(report.clone(), equal);
            before.insert(another, (elsewhere, false));
        }
        if matches!(case, Appears::WithItBefore | Appears::HereBefore) {
            before.insert(here.clone(), (elsewhere, true));
        }
        let was = if case == Appears::HereBefore {
            on
        } else {
            elsewhere
        };
        before.insert(report, (was, swapped));
        shown.get_mut(&here).unwrap().1 = (case == Appears::InsteadOfAnother).then_some(rent);

        let checked = story.comes_back(&before, &shown, &Shown::new());

        assert_eq!(
            checked.is_ok(),
            case == Appears::WithTheReport,
            "{case:?}: {checked:?}"
        );
    }
}

/// The history that needs the exception for the open fault #584. The purchase shows no category before the last correction, and the one of its withdrawn report after it.
#[test]
fn a_category_missing_after_a_correction_appears_on_the_next_way_back() {
    let pick = |place: usize| self::pick(place, 2);
    let mut story = Story::new(1, true);
    let shown = |story: &Story| -> Vec<_> {
        let rows = transactions(&story.setup.path).into_iter();
        let counted = rows.filter(|row| row.counted);
        counted
            .map(|row| (row.account == story.setup.account, row.amount, row.category))
            .collect()
    };
    let food = story.categories[0].0;
    let before = [
        StoryStep::Correct(pick(1), pick(0), true),
        StoryStep::Change(pick(0)),
        StoryStep::Correct(pick(1), pick(0), false),
        StoryStep::Rename(pick(0)),
        StoryStep::Classify(pick(0), 0),
    ];
    story.play(&before).unwrap();
    assert_eq!(shown(&story), [(true, 500, Some(food)), (false, 512, None)]);
    story
        .play(&[StoryStep::Correct(pick(1), pick(0), false)])
        .unwrap();
    assert_eq!(shown(&story), [(true, 512, None)]);
    story
        .play(&[StoryStep::Correct(pick(0), pick(0), true)])
        .unwrap();
    assert_eq!(shown(&story), [(true, 512, Some(food))]);
}

/// Two copies of a purchase that are two transactions, as the bank connected again with its account wrongly answered as a new one, and what sorts them.
struct Copies {
    setup: Setup,
    second: ConnectionId,
    wrong: AccountId,
    agent: KeyId,
    food: CategoryId,
    rent: CategoryId,
    gifts: CategoryId,
    fuel: CategoryId,
    /// The calls that sorted them.
    calls: Vec<BatchId>,
}

impl Copies {
    const SORTED: [Sorted; 5] = [
        Sorted::Apart,
        Sorted::AtOnce,
        Sorted::AtOnceInTwo,
        Sorted::ByRule,
        Sorted::ByMerge,
    ];

    fn new() -> Self {
        let (setup, second, wrong) = posted_again(&[500]);
        let [food, rent, gifts, fuel] = ["Food", "Rent", "Gifts", "Fuel"]
            .map(|name| CategoryId(add_spending_category(&setup.path, name)));
        let (_, agent) = setup
            .owner(Operation::CreateKey, |journal| {
                journal.create_key("claude", KeyKind::Full, &[1; 32])
            })
            .unwrap();
        Self {
            setup,
            second,
            wrong,
            agent,
            food,
            rent,
            gifts,
            fuel,
            calls: Vec::new(),
        }
    }

    /// Copies that `sorted` gave their categories.
    fn sorted(sorted: Sorted) -> Self {
        let mut copies = Self::new();
        let (food, rent, gifts) = (copies.food, copies.rent, copies.gifts);
        let accounts = [copies.setup.account, copies.wrong];
        let [older, newer] = accounts.map(|account| copies.setup.counted(account, 500)[0]);
        let calls = match sorted {
            Sorted::Apart => vec![vec![(older, food)], vec![(newer, food)]],
            Sorted::AtOnce | Sorted::ByRule => vec![vec![(older, food), (newer, food)]],
            Sorted::AtOnceInTwo => vec![vec![(older, food), (newer, rent)]],
            Sorted::ByMerge => vec![vec![(older, gifts)], vec![(newer, gifts)]],
        };
        for call in calls {
            copies.classify(call, sorted == Sorted::ByRule);
        }
        if sorted == Sorted::ByMerge {
            copies.merge(gifts, food);
        }
        copies
    }

    /// Sorts transactions into categories by one call, which makes one rule for them if asked.
    fn classify(&mut self, call: Vec<(TransactionId, CategoryId)>, by_rule: bool) {
        let agent = Actor::Agent(self.agent);
        let (batch, ()) = self
            .setup
            .by(agent, Operation::Classify, move |journal| {
                let merchant = by_rule.then(|| BankText::new("SHOP".to_owned()));
                for (transaction, category) in call {
                    journal.classify(transaction, category, merchant.as_ref())?;
                }
                Ok(())
            })
            .unwrap();
        self.calls.extend(batch);
    }

    /// Merges `category` into `into`. Returns the batch.
    fn merge(&self, category: CategoryId, into: CategoryId) -> BatchId {
        let (agent, change) = (self.agent, CategoryChange::Merge { category, into });
        let request = move |journal: &mut Journal<'_>| journal.request_category(agent, &change);
        let (_, request) = self
            .setup
            .by(Actor::Agent(agent), Operation::EditCategories, request)
            .unwrap();
        let merge = self
            .setup
            .owner(Operation::ApproveCategoryRequest, move |journal| {
                journal.approve_category_request(request, AnsweredBy::OwnerCommand)
            })
            .unwrap();
        merge.0.unwrap()
    }

    /// Gives the one purchase of `account` the category `new`, also in place of another one. Returns the batch, if that changes anything.
    fn set(&self, account: AccountId, new: CategoryId) -> Option<BatchId> {
        let transaction = self.setup.counted(account, 500)[0];
        let old = self.setup.category_of(transaction).map(CategoryId);
        let agent = Actor::Agent(self.agent);
        let operation = old.map_or(Operation::Classify, |_| Operation::Correct);
        let set = self.setup.by(agent, operation, move |journal| {
            if let Some(old) = old {
                journal
                    .correct_transaction(transaction, old, new)
                    .map(|_| ())
            } else {
                journal.classify(transaction, new, None).map(|_| ())
            }
        });
        set.unwrap().0
    }

    /// Gives both copies, which are two transactions with the category `old`, the category `new` by one call. Returns the batch.
    fn set_both(&self, old: CategoryId, new: CategoryId) -> BatchId {
        let accounts = [self.setup.account, self.wrong];
        let both = accounts.map(|account| self.setup.counted(account, 500)[0]);
        let agent = Actor::Agent(self.agent);
        let set = self.setup.by(agent, Operation::Correct, move |journal| {
            for transaction in both {
                journal.correct_transaction(transaction, old, new)?;
            }
            Ok(())
        });
        set.unwrap().0.unwrap()
    }

    /// Undoes `batch`, and returns the batch that did it.
    fn undo(&self, batch: BatchId) -> BatchId {
        let agent = Actor::Agent(self.agent);
        let undo = self
            .setup
            .by(agent, Operation::Undo, move |journal| journal.undo(batch));
        undo.unwrap().0.unwrap()
    }

    /// Makes the two copies one transaction of the older account.
    fn join(&self) {
        let account = Some(self.setup.account);
        self.setup
            .correct(self.second, AGAIN, self.wrong, account)
            .unwrap();
    }

    /// Makes them two transactions again.
    fn part(&self) {
        let account = self.setup.account;
        self.setup
            .correct(self.second, AGAIN, account, Some(self.wrong))
            .unwrap();
    }

    /// Moves the purchase of the older connection from `account` to `to`, or to a new account. Returns where it is.
    fn older(&self, account: AccountId, to: Option<AccountId>) -> AccountId {
        let connection = self.setup.connection;
        let moved = self.setup.correct(connection, FIRST_FEED, account, to);
        moved.unwrap().1
    }

    /// Moves the purchase of the newer connection from `account` to `to`, or to a new account. Returns where it is.
    fn newer(&self, account: AccountId, to: Option<AccountId>) -> AccountId {
        let moved = self.setup.correct(self.second, AGAIN, account, to);
        moved.unwrap().1
    }

    /// The copies join in the account of the newer one, part and join there again, and get Rent. Then the newer one moves to a new account. Returns the batch of Rent and that account. Both copies show Rent, and the older one is in the account that the newer one left.
    fn parted_with_rent(&self) -> (BatchId, AccountId) {
        let (account, wrong) = (self.setup.account, self.wrong);
        assert_eq!(self.state([account, wrong]), (["Food"; 2], 1_000));
        self.older(account, Some(wrong));
        assert_eq!(self.names(wrong), ["Food"]);
        assert_eq!(self.setup.total(), 500);
        let apart = self.older(wrong, None);
        assert_eq!(self.state([apart, wrong]), (["Food"; 2], 1_000));
        self.older(apart, Some(wrong));
        assert_eq!(self.names(wrong), ["Food"]);
        assert_eq!(self.setup.total(), 500);
        let rent = self.set(wrong, self.rent).unwrap();
        assert_eq!(self.names(wrong), ["Rent"]);
        assert_eq!(self.setup.total(), 500);
        let new = self.newer(wrong, None);
        assert_eq!(self.state([wrong, new]), (["Rent"; 2], 1_000));
        (rent, new)
    }

    /// The category that the one purchase of each account shows, and the total of all accounts.
    fn state(&self, accounts: [AccountId; 2]) -> ([&'static str; 2], i64) {
        let shows = accounts.map(|account| {
            let names = self.names(account);
            assert_eq!(names.len(), 1, "{names:?}");
            names[0]
        });
        (shows, self.setup.total())
    }

    /// Moves the older copy from `from` to the newer one in `to`, away to a new account, and back. Checks that the one purchase shows `one` and the parted ones show `apart`, the older one first.
    fn joins_as(&self, [from, to]: [AccountId; 2], one: &str, apart: [&str; 2], case: &str) {
        self.older(from, Some(to));
        assert_eq!(self.names(to), [one], "{case}");
        assert_eq!(self.setup.total(), 500, "{case}");
        let away = self.older(to, None);
        assert_eq!(self.state([away, to]), (apart, 1_000), "{case}");
        self.older(away, Some(to));
        assert_eq!(self.names(to), [one], "{case}");
        assert_eq!(self.setup.total(), 500, "{case}");
    }

    /// Removes the newer connection and connects the bank a third time, with its account answered as `account`, or as a new one. Returns both. The bank reports nothing there yet.
    fn connect_third(&self, account: Option<AccountId>) -> (ConnectionId, AccountId) {
        let setup = &self.setup;
        setup.remove(self.second, 60);
        let third = add_connection(&setup.path, "item-3", "sentinel-access-token-3");
        let account = if let Some(account) = account {
            setup.continue_account(account, third, THIRD);
            account
        } else {
            add_account(&setup.path, third, THIRD)
        };
        (third, account)
    }

    /// The same as [`Self::connect_third`], and the bank reports the purchase there again.
    fn third(&self, account: Option<AccountId>) -> (ConnectionId, AccountId) {
        let (third, account) = self.connect_third(account);
        let sent = update(bought(THIRD, "third", &[500]), vec![], &[], "e1");
        self.setup.send(third, "item-3", sent, 61);
        (third, account)
    }

    /// The account of a third connection, where only a file reports the purchase.
    fn row(&self) -> AccountId {
        let (_, row) = self.connect_third(None);
        self.setup.import_into_any(row, &[500]);
        row
    }

    /// The names of the categories that the purchases of `account` show.
    fn names(&self, account: AccountId) -> Vec<&'static str> {
        let name = |category: Option<i64>| match category.map(CategoryId) {
            None => "none",
            Some(category) if category == self.food => "Food",
            Some(category) if category == self.rent => "Rent",
            Some(category) if category == self.gifts => "Gifts",
            Some(_) => "Fuel",
        };
        shown(&self.setup, account).into_iter().map(name).collect()
    }

    /// The names of the categories that the purchases of both accounts show.
    fn shown(&self) -> [Vec<&'static str>; 2] {
        [self.setup.account, self.wrong].map(|account| self.names(account))
    }
}

/// The ways that give both copies Food.
const FOOD_ON_BOTH: [Sorted; 4] = [
    Sorted::Apart,
    Sorted::AtOnce,
    Sorted::ByRule,
    Sorted::ByMerge,
];

/// Both copies of a purchase have a category, and the newer one gets another one later. While a correction makes them one, they show that of the older one, and each has its own again after the way back. It is the same whether one call for each set the first ones, or one call, one rule or one merge set both (issue #329).
#[test]
fn copies_sorted_at_once_each_keep_their_own_category() {
    for sorted in Copies::SORTED {
        let copies = Copies::sorted(sorted);
        copies.set(copies.wrong, copies.rent);
        let apart = [vec!["Food"], vec!["Rent"]];
        assert_eq!(copies.shown(), apart, "{sorted:?}");

        copies.join();
        assert_eq!(copies.shown(), [vec!["Food"], vec![]], "{sorted:?}");
        assert_eq!(copies.setup.total(), 500, "{sorted:?}");
        copies.part();

        assert_eq!(copies.shown(), apart, "{sorted:?}");
        assert_eq!(copies.setup.total(), 1_000, "{sorted:?}");
    }
}

/// While the copies are one, the category they show is merged into another one. Only the copy that has it follows.
#[test]
fn a_merge_does_not_reach_a_copy_that_was_sorted_at_once_and_has_another_category() {
    for sorted in Copies::SORTED {
        let copies = Copies::sorted(sorted);
        copies.set(copies.wrong, copies.rent);
        copies.join();

        copies.merge(copies.food, copies.fuel);
        assert_eq!(copies.shown(), [vec!["Fuel"], vec![]], "{sorted:?}");
        copies.part();

        assert_eq!(copies.shown(), [["Fuel"], ["Rent"]], "{sorted:?}");
    }
}

/// The older copy leaves the transaction, which shows the category of the newer one from then on. A third report of the purchase that arrives there has that one, also where it goes later.
#[test]
fn a_purchase_that_arrives_has_the_category_its_transaction_shows_and_not_the_one_set_with_it() {
    for sorted in Copies::SORTED {
        let copies = Copies::sorted(sorted);
        copies.set(copies.wrong, copies.rent);
        copies.join();
        let (setup, account) = (&copies.setup, copies.setup.account);
        let first = setup.connection;
        setup.correct(first, FIRST_FEED, account, None).unwrap();
        assert_eq!(copies.shown(), [vec!["Rent"], vec![]], "{sorted:?}");

        setup.remove(copies.second, 60);
        let third = add_connection(&setup.path, "item-3", "sentinel-access-token-3");
        setup.continue_account(account, third, THIRD);
        let sent = bought(THIRD, "third", &[500]);
        setup.send(third, "item-3", update(sent, vec![], &[], "e1"), 61);
        assert_eq!(copies.shown(), [vec!["Rent"], vec![]], "{sorted:?}");
        let (_, new) = setup.correct(third, THIRD, account, None).unwrap();

        let rent = Some(copies.rent.0);
        assert_eq!(shown(setup, new), [rent], "{sorted:?}");
        assert_eq!(shown(setup, account), [rent], "{sorted:?}");
    }
}

/// The older copy leaves the transaction and gets another category. It comes back to the transaction, which shows that of the newer one and keeps it, also when that one was replaced for a while.
#[test]
fn a_copy_that_comes_back_does_not_take_the_category_of_the_other_for_its_own() {
    for sorted in [Sorted::Apart, Sorted::AtOnceInTwo] {
        for replaced in [false, true] {
            let copies = Copies::sorted(sorted);
            copies.join();
            let (setup, account) = (&copies.setup, copies.setup.account);
            let first = setup.connection;
            let (_, new) = setup.correct(first, FIRST_FEED, account, None).unwrap();
            let shows = copies.shown();
            if replaced {
                let set = copies.set(account, copies.gifts).unwrap();
                copies.undo(set);
            }
            copies.set(new, copies.gifts);

            setup
                .correct(first, FIRST_FEED, new, Some(account))
                .unwrap();

            let case = format!("{sorted:?}, replaced: {replaced}");
            assert_eq!(copies.shown(), shows, "{case}");
            assert_eq!(setup.total(), 500, "{case}");
        }
    }
}

/// While the copies are one, every call that sorted them is undone, and then each of these undos. That gives each copy its own category again, and sets nothing on the other.
#[test]
fn an_undo_that_is_undone_gives_each_copy_only_its_own_category() {
    for sorted in [Sorted::Apart, Sorted::AtOnceInTwo] {
        let copies = Copies::sorted(sorted);
        let apart = copies.shown();
        copies.join();

        let calls = copies.calls.iter().rev();
        let undos: Vec<BatchId> = calls.map(|call| copies.undo(*call)).collect();
        assert_eq!(copies.shown(), [vec!["none"], vec![]], "{sorted:?}");
        for undo in undos.into_iter().rev() {
            copies.undo(undo);
        }
        assert_eq!(copies.shown(), [vec!["Food"], vec![]], "{sorted:?}");
        copies.part();

        assert_eq!(copies.shown(), apart, "{sorted:?}");
    }
}

/// A correction parts a purchase with Food from the row of a file, which keeps Food. Food is merged into Gifts, and the purchase gets Rent. When it comes back to the row, Rent counts, because it was set later, also when the purchase did not show Food at the merge.
#[test]
fn a_later_category_counts_also_after_a_merge_of_the_one_the_purchase_left() {
    for hidden in [false, true] {
        let copies = Copies::new();
        copies.setup.import_into_any(copies.wrong, &[500]);
        copies.set(copies.wrong, copies.food);
        if hidden {
            copies.set(copies.setup.account, copies.gifts);
        }
        copies.join();
        let shows = if hidden { "Gifts" } else { "Food" };
        assert_eq!(copies.shown(), [[shows], ["Food"]], "hidden: {hidden}");

        copies.merge(copies.food, copies.gifts);
        assert_eq!(copies.shown(), [["Gifts"]; 2], "hidden: {hidden}");
        copies.set(copies.setup.account, copies.rent);
        copies.part();

        assert_eq!(copies.shown(), [["Rent"]; 2], "hidden: {hidden}");
    }
}

/// The row of a file has Rent and the newer copy has Food when a correction makes them one. In one sync the bank gives that copy another amount and sends a new purchase of the first amount, which has the category of the transaction it arrives on.
#[test]
fn a_purchase_sent_together_with_a_change_of_another_one_has_the_category_it_arrived_on() {
    let copies = Copies::new();
    let (setup, account) = (&copies.setup, copies.setup.account);
    setup.import_into_any(account, &[500]);
    copies.set(account, copies.rent);
    copies.set(copies.wrong, copies.food);
    copies.join();
    let sent = vec![sent_by(AGAIN, "new", 500)];
    let changed = vec![sent_by(AGAIN, "again-0", 700)];
    setup.send(copies.second, "item-2", update(sent, changed, &[], "d2"), 3);

    copies.part();

    assert_eq!(setup.category(copies.wrong, 500), Some(copies.rent.0));
}

/// In one sync the bank withdraws a purchase with Rent and changes another one to the same amount. The changed one has its own category, also when that is none.
#[test]
fn a_purchase_the_bank_changed_keeps_its_own_category_beside_one_the_bank_withdrew() {
    for own in [false, true] {
        let (setup, second, wrong) = posted_again(&[500, 700]);
        let [food, rent] = ["Food", "Rent"].map(|name| add_spending_category(&setup.path, name));
        setup.import_into_any(wrong, &[500, 700]);
        setup.categorize(setup.counted(wrong, 700)[0], rent);
        if own {
            setup.categorize(setup.counted(wrong, 500)[0], food);
        }
        let changed = vec![sent_by(AGAIN, "again-0", 700)];
        let changed = update(vec![], changed, &["again-1"], "d2");
        setup.send(second, "item-2", changed, 3);

        let (_, new) = setup.correct(second, AGAIN, wrong, None).unwrap();

        assert_eq!(shown(&setup, new), [own.then_some(food)], "own: {own}");
    }
}

/// In one sync the bank withdraws a purchase with Rent and sends one of another amount. Both rows of a file stay as they were, and the new purchase has no category when a correction parts it from them.
#[test]
fn a_purchase_sent_in_the_sync_that_withdraws_another_one_has_none_of_its_category() {
    let copies = Copies::new();
    let (setup, wrong) = (&copies.setup, copies.wrong);
    copies.set(wrong, copies.rent);
    setup.import_into_any(wrong, &[500, 700]);
    let sent = vec![sent_by(AGAIN, "new", 700)];
    let sent = update(sent, vec![], &["again-0"], "d2");
    setup.send(copies.second, "item-2", sent, 3);

    let new = copies.newer(wrong, None);

    assert_eq!(setup.category(new, 700), None);
    assert_eq!(setup.category(wrong, 700), None);
    assert_eq!(setup.category(wrong, 500), Some(copies.rent.0));
}

/// The first sync of a bank brings its whole history as one batch. The journal reads the reports of a batch a fixed number of times, however many the batch has, also when a sync withdraws as many purchases as it sends.
#[test]
fn the_journal_is_read_in_proportion_to_the_reports_of_a_batch() {
    let read = [20, 200].map(|count: i64| {
        let setup = setup();
        let amounts: Vec<_> = (1..=count).collect();
        let sent = bought(FIRST_FEED, "first", &amounts);
        setup.apply(update(sent, vec![], &[], "c1"), 0);
        let withdrawn: Vec<_> = (0..count).map(|place| format!("first-{place}")).collect();
        let withdrawn: Vec<_> = withdrawn.iter().map(String::as_str).collect();
        let sent = bought(FIRST_FEED, "second", &amounts);
        setup.apply(update(sent, vec![], &withdrawn, "c2"), 1);
        let conn = setup.raw();
        REPORTS_READ.set(0);
        let accounts = Reader { conn: &conn }.bank_accounts(setup.connection);
        assert_eq!(accounts.unwrap().len(), 1);
        REPORTS_READ.get()
    });
    assert!(read[0] > 0);
    assert!(read[1] <= 10 * read[0], "reports read: {read:?}");
}

/// Purchases of one bank account, which an agent sorts into two categories.
struct Sorting {
    setup: Setup,
    agent: KeyId,
    all: Vec<TransactionId>,
    food: CategoryId,
    rent: CategoryId,
}

impl Sorting {
    fn new(count: i64) -> Self {
        let setup = setup();
        let amounts: Vec<_> = (1..=count).collect();
        let sent = bought(FIRST_FEED, "first", &amounts);
        setup.apply(update(sent, vec![], &[], "c1"), 0);
        let rows = transactions(&setup.path).into_iter();
        let all = rows.map(|row| row.id).collect();
        let [food, rent] =
            ["Food", "Rent"].map(|name| CategoryId(add_spending_category(&setup.path, name)));
        let (_, agent) = setup
            .owner(Operation::CreateKey, |journal| {
                journal.create_key("claude", KeyKind::Full, &[1; 32])
            })
            .unwrap();
        Self {
            setup,
            agent,
            all,
            food,
            rent,
        }
    }

    /// Gives `transactions`, which have the category `old` or none, the category `new` by one call. Returns the batch.
    fn set(
        &self,
        transactions: &[TransactionId],
        old: Option<CategoryId>,
        new: CategoryId,
    ) -> BatchId {
        let transactions = transactions.to_vec();
        let agent = Actor::Agent(self.agent);
        let operation = old.map_or(Operation::Classify, |_| Operation::Correct);
        let set = self.setup.by(agent, operation, move |journal| {
            for transaction in transactions {
                if let Some(old) = old {
                    journal.correct_transaction(transaction, old, new)?;
                } else {
                    journal.classify(transaction, new, None)?;
                }
            }
            Ok(())
        });
        set.unwrap().0.unwrap()
    }

    /// Undoes `batch`. Returns the batch that did it.
    fn undo(&self, batch: BatchId) -> BatchId {
        let agent = Actor::Agent(self.agent);
        let undo = self
            .setup
            .by(agent, Operation::Undo, move |journal| journal.undo(batch));
        undo.unwrap().0.unwrap()
    }
}

/// Checks that `bank_accounts` compares replaced categories less than 25 times as often for 500 purchases as for 50, after `change`. Lookups alone stay well below that, and one search through the batch for each purchase goes well above it.
fn assert_replaced_read_in_proportion(change: impl Fn(&Sorting)) {
    let read = [50, 500].map(|count| {
        let sorting = Sorting::new(count);
        change(&sorting);
        let conn = sorting.setup.raw();
        REPLACED_COMPARED.set(0);
        let accounts = Reader { conn: &conn }.bank_accounts(sorting.setup.connection);
        assert_eq!(accounts.unwrap().len(), 1);
        REPLACED_COMPARED.get()
    });
    assert!(read[0] > 0);
    assert!(read[1] < 25 * read[0], "categories compared: {read:?}");
}

/// One call gives every purchase a category, it is undone, and the undo is undone.
#[test]
fn the_undo_of_an_undo_is_read_in_proportion_to_its_batch() {
    assert_replaced_read_in_proportion(|sorting| {
        let set = sorting.set(&sorting.all, None, sorting.food);
        sorting.undo(sorting.undo(set));
    });
}

/// One call gives every purchase a category, another call gives them another one, and that call is undone.
#[test]
fn the_undo_of_a_second_category_is_read_in_proportion_to_its_batch() {
    assert_replaced_read_in_proportion(|sorting| {
        sorting.set(&sorting.all, None, sorting.food);
        sorting.undo(sorting.set(&sorting.all, Some(sorting.food), sorting.rent));
    });
}

/// Two calls give every purchase a category, and a third one gives another one to all but one. The second call is undone, and then the third, which gives back the category from before the second.
#[test]
fn the_undo_of_a_category_after_that_of_the_one_before_is_read_in_proportion_to_its_batch() {
    assert_replaced_read_in_proportion(|sorting| {
        sorting.set(&sorting.all, None, sorting.food);
        let second = sorting.set(&sorting.all, Some(sorting.food), sorting.rent);
        let third = sorting.set(&sorting.all[1..], Some(sorting.rent), sorting.food);
        sorting.undo(second);
        sorting.undo(third);
    });
}

/// Two purchases with different categories are one transaction, and one sync withdraws both and sends a new one, which takes their place. It has the category of the one that the newer feed reported.
#[test]
fn a_purchase_that_takes_the_place_of_two_has_the_category_of_the_newer_report() {
    let copies = Copies::sorted(Sorted::AtOnceInTwo);
    let account = copies.setup.account;
    copies.join();
    let sent = vec![sent_by(AGAIN, "next", 500)];
    let sent = update(sent, vec![], &["again-0"], "d2");
    copies.setup.send(copies.second, "item-2", sent, 3);
    let live = copies.setup.holdings();
    assert_eq!(live.len(), 1, "{live:?}");

    let apart = copies.newer(account, None);

    assert_eq!(copies.setup.category(apart, 500), Some(copies.rent.0));
}

/// A purchase with Food was one with the older copy for a while. One that the bank sends after the two parted has no category.
#[test]
fn a_purchase_that_arrives_has_no_category_that_left_the_transaction_before() {
    let copies = Copies::new();
    let account = copies.setup.account;
    copies.set(copies.wrong, copies.food);
    copies.join();
    copies.part();
    assert_eq!(copies.shown(), [["none"], ["Food"]]);
    let (third, _) = copies.third(Some(account));

    let (_, new) = copies.setup.correct(third, THIRD, account, None).unwrap();

    assert_eq!(copies.names(new), ["none"]);
}

/// Both copies have Food by one call. The newer one gets Gifts, and Fuel after it was one with a purchase of a third connection for a while. The last one counts when the copies are one again.
#[test]
fn a_later_category_counts_also_when_it_replaced_one_that_was_later_too() {
    let copies = Copies::new();
    let (account, wrong) = (copies.setup.account, copies.wrong);
    copies.join();
    copies.set(account, copies.food);
    copies.part();
    let (third, other) = copies.third(None);
    let moved = |from, to| {
        copies.setup.correct(third, THIRD, from, Some(to)).unwrap();
    };
    moved(other, wrong);
    copies.set(wrong, copies.gifts);
    moved(wrong, other);
    copies.set(other, copies.fuel);
    assert_eq!(
        [account, wrong, other].map(|at| copies.names(at)),
        [["Food"], ["Gifts"], ["Fuel"]]
    );
    moved(other, account);
    assert_eq!(copies.names(account), ["Food"]);

    copies.join();

    assert_eq!(copies.names(account), ["Fuel"]);
    assert_eq!(copies.setup.total(), 500);
}

/// Both copies got Food while they were one, and the newer one got Gifts later. They join a purchase that shows its own Fuel. When that one leaves with Fuel, Gifts counts for the two that stay.
#[test]
fn a_later_category_counts_when_the_purchase_that_showed_its_own_leaves() {
    for file in [false, true] {
        let copies = Copies::new();
        let (account, wrong) = (copies.setup.account, copies.wrong);
        copies.join();
        copies.set(account, copies.food);
        copies.part();
        copies.set(wrong, copies.gifts);
        let (third, other) = copies.third(None);
        copies.set(other, copies.fuel);
        if file {
            copies.setup.import_into_any(other, &[500]);
        }
        copies.older(account, Some(other));
        copies.newer(wrong, Some(other));
        assert_eq!(copies.names(other), ["Fuel"]);

        let (_, new) = copies.setup.correct(third, THIRD, other, None).unwrap();

        assert_eq!(copies.names(new), ["Fuel"], "file: {file}");
        if !file {
            assert_eq!(copies.names(other), ["Gifts"]);
        }
    }
}

/// The older copy joins the row of a file whose own category is undone after that, so the row shows none. The later category of the newer copy counts when that one joins too.
#[test]
fn a_later_category_counts_where_the_transaction_shows_none() {
    let copies = Copies::new();
    let (account, wrong) = (copies.setup.account, copies.wrong);
    let row = copies.row();
    copies.join();
    copies.set(account, copies.food);
    copies.part();
    copies.set(wrong, copies.gifts);
    let set = copies.set(row, copies.rent).unwrap();
    copies.older(account, Some(row));
    copies.undo(set);
    assert_eq!(copies.names(row), ["none"]);

    copies.newer(wrong, Some(row));

    assert_eq!(copies.names(row), ["Gifts"]);
}

/// The copies have Food and change accounts. The newer one gets Rent and comes back to the older one, which keeps its own Food. It is the same whether one call for each set Food, or one call, one rule or one merge set both.
#[test]
fn a_copy_that_comes_back_leaves_the_category_of_the_other_one() {
    for sorted in [
        Sorted::Apart,
        Sorted::AtOnce,
        Sorted::ByRule,
        Sorted::ByMerge,
    ] {
        let copies = Copies::sorted(sorted);
        let (account, wrong) = (copies.setup.account, copies.wrong);
        copies.older(account, Some(wrong));
        copies.newer(wrong, Some(account));
        copies.set(account, copies.rent);

        copies.newer(account, Some(wrong));

        assert_eq!(copies.names(wrong), ["Food"], "{sorted:?}");
    }
}

/// Both copies have Food, and got Rent while they were one. Rent is undone after they parted, so both show Food again. The older one gets Rent once more, which counts when the two are one, because it was set last. It is the same whether one call for each set Food, or one call, one rule or one merge set both, and when Rent is undone by the third of three undos in a row, or after a later category (issue #574).
#[test]
fn a_category_set_after_an_undo_counts_when_the_copies_are_one_again() {
    #[derive(Clone, Copy, Debug)]
    enum Undone {
        Once,
        ThreeTimes,
        AfterALaterOne,
    }
    for sorted in FOOD_ON_BOTH {
        for undone in [Undone::Once, Undone::ThreeTimes, Undone::AfterALaterOne] {
            let case = format!("{sorted:?}, {undone:?}");
            let copies = Copies::sorted(sorted);
            let (rent, new) = copies.parted_with_rent();
            let accounts = [copies.wrong, new];
            if matches!(undone, Undone::AfterALaterOne) {
                let fuel = copies.set(copies.wrong, copies.fuel).unwrap();
                assert_eq!(copies.state(accounts), (["Fuel", "Rent"], 1_000), "{case}");
                copies.undo(fuel);
                assert_eq!(copies.state(accounts), (["Rent"; 2], 1_000), "{case}");
            }
            let undo = copies.undo(rent);
            assert_eq!(copies.state(accounts), (["Food"; 2], 1_000), "{case}");
            if matches!(undone, Undone::ThreeTimes) {
                let again = copies.undo(undo);
                assert_eq!(copies.state(accounts), (["Rent"; 2], 1_000), "{case}");
                copies.undo(again);
                assert_eq!(copies.state(accounts), (["Food"; 2], 1_000), "{case}");
            }

            copies.set(copies.wrong, copies.rent);
            assert_eq!(copies.state(accounts), (["Rent", "Food"], 1_000), "{case}");

            copies.joins_as(accounts, "Rent", ["Rent", "Food"], &case);
        }
    }
}

/// Rent is undone, and so is the one call that gave both copies Food. When that last undo is undone, both show Food again, and Rent that the older one gets then counts, because it was set last (issue #574).
#[test]
fn a_category_set_after_the_undone_undo_of_the_first_call_counts_too() {
    let copies = Copies::sorted(Sorted::AtOnce);
    let (rent, new) = copies.parted_with_rent();
    let accounts = [copies.wrong, new];
    copies.undo(rent);
    assert_eq!(copies.state(accounts), (["Food"; 2], 1_000));
    let undo = copies.undo(copies.calls[0]);
    assert_eq!(copies.state(accounts), (["none"; 2], 1_000));
    copies.undo(undo);
    assert_eq!(copies.state(accounts), (["Food"; 2], 1_000));
    copies.set(copies.wrong, copies.rent);
    assert_eq!(copies.state(accounts), (["Rent", "Food"], 1_000));

    copies.joins_as(accounts, "Rent", ["Rent", "Food"], "one call");
}

/// The undo of Rent is undone, so both copies have Rent again, and the newer one gets Fuel. When a correction makes them one and another one parts them, the older one shows Rent (issue #574).
#[test]
fn a_category_whose_undo_is_undone_stays_with_each_copy_when_they_part() {
    for sorted in FOOD_ON_BOTH {
        let case = format!("{sorted:?}");
        let copies = Copies::sorted(sorted);
        let (rent, new) = copies.parted_with_rent();
        let accounts = [copies.wrong, new];
        let undo = copies.undo(rent);
        assert_eq!(copies.state(accounts), (["Food"; 2], 1_000), "{case}");
        copies.undo(undo);
        assert_eq!(copies.state(accounts), (["Rent"; 2], 1_000), "{case}");
        copies.set(new, copies.fuel);
        assert_eq!(copies.state(accounts), (["Rent", "Fuel"], 1_000), "{case}");

        copies.joins_as(accounts, "Fuel", ["Rent", "Fuel"], &case);
    }
}

/// The newer copy got Fuel before Rent is undone. The undo gives the older one Food again and not Fuel, also when a correction makes them one and another one parts them (issue #574).
#[test]
fn an_undo_gives_a_copy_no_later_category_of_the_other_one() {
    for sorted in FOOD_ON_BOTH {
        let case = format!("{sorted:?}");
        let copies = Copies::sorted(sorted);
        let (rent, new) = copies.parted_with_rent();
        let accounts = [copies.wrong, new];
        copies.set(new, copies.fuel);
        assert_eq!(copies.state(accounts), (["Rent", "Fuel"], 1_000), "{case}");
        copies.undo(rent);
        assert_eq!(copies.state(accounts), (["Food", "Fuel"], 1_000), "{case}");

        copies.joins_as(accounts, "Fuel", ["Food", "Fuel"], &case);
    }
}

/// A row can show a category that no purchase on it has. A file reports the older copy too, and the two copies are one there with Rent, which was set on the newer one. The bank changes the amount of the newer one, so both reports go to another transaction, and the row of the file stays. It shows the same as the newer copy after the undo of Rent, after the undo of that undo, and after a correction of the older copy and its way back. Rent was not set on the row, and neither is the category that the undo gives back: a third report there takes the one or the other along to another account and back, as it does without an undo (issue #574).
#[test]
fn an_undo_gives_a_row_the_category_of_a_purchase_that_left_but_does_not_set_it_there() {
    for (undos, shows) in [(0, "Rent"), (1, "Food"), (2, "Rent")] {
        let copies = Copies::new();
        let account = copies.setup.account;
        copies.setup.import_into_any(account, &[500]);
        copies.set(copies.wrong, copies.food);
        let mut last = copies.set(copies.wrong, copies.rent).unwrap();
        copies.join();
        assert_eq!(copies.names(account), ["Rent"]);
        assert_eq!(copies.setup.total(), 500);
        let changed = vec![sent_by(AGAIN, "again-0", 700)];
        let changes = update(vec![], changed, &[], "d2");
        copies.setup.send(copies.second, "item-2", changes, 3);
        assert_eq!(copies.names(account), ["Rent"; 2]);
        assert_eq!(copies.setup.total(), 1_200);

        for _ in 0..undos {
            last = copies.undo(last);
        }
        assert_eq!(copies.names(account), [shows; 2], "{undos}");
        assert_eq!(copies.setup.total(), 1_200, "{undos}");

        let away = copies.older(account, None);
        assert_eq!(copies.names(account), [shows; 2], "{undos}");
        assert_eq!(copies.setup.total(), 1_700, "{undos}");
        copies.older(away, Some(account));
        assert_eq!(copies.names(account), [shows; 2], "{undos}");
        assert_eq!(copies.setup.total(), 1_200, "{undos}");

        let (third, _) = copies.third(Some(account));
        assert_eq!(copies.names(account), [shows; 2], "{undos}");
        let away = copies.setup.correct(third, THIRD, account, None);
        let away = away.unwrap().1;
        assert_eq!(copies.names(account), ["none", shows], "{undos}");
        assert_eq!(copies.names(away), [shows], "{undos}");
        assert_eq!(copies.setup.total(), 1_700, "{undos}");
        let back = copies.setup.correct(third, THIRD, away, Some(account));
        back.unwrap();
        assert_eq!(copies.names(account), [shows; 2], "{undos}");
        assert_eq!(copies.setup.total(), 1_200, "{undos}");
    }
}

/// A merge that is undone, and another category for a rule that is undone, leave the same as if neither had been: they change the category of a choice, and not whose it is. The older copy gets Rent after that, and the newer one keeps its own Food when the two are one again.
#[test]
fn the_undo_of_a_merge_or_of_a_rules_other_category_changes_no_choice() {
    for (sorted, merges) in [
        (Sorted::Apart, true),
        (Sorted::AtOnce, true),
        (Sorted::ByRule, true),
        (Sorted::ByRule, false),
    ] {
        for changed in [false, true] {
            let case = format!("{sorted:?}, merges: {merges}, changed: {changed}");
            let copies = Copies::sorted(sorted);
            let (food, gifts) = (copies.food, copies.gifts);
            copies.older(copies.setup.account, Some(copies.wrong));
            let new = copies.newer(copies.wrong, None);
            let accounts = [copies.wrong, new];
            if changed {
                let change = if merges {
                    copies.merge(food, gifts)
                } else {
                    let rule = copies.setup.raw();
                    let rule = rule.query_row("SELECT id FROM rules", [], |row| row.get(0));
                    let rule = RuleId(rule.unwrap());
                    let correct = move |journal: &mut Journal<'_>| {
                        journal.correct_rule(rule, food, gifts).map(|_| ())
                    };
                    let agent = Actor::Agent(copies.agent);
                    let change = copies.setup.by(agent, Operation::Correct, correct);
                    change.unwrap().0.unwrap()
                };
                assert_eq!(copies.state(accounts), (["Gifts"; 2], 1_000), "{case}");
                if merges {
                    copies
                        .setup
                        .owner(Operation::Undo, move |journal| journal.owner_undo(change))
                        .unwrap();
                } else {
                    copies.undo(change);
                }
            }
            assert_eq!(copies.state(accounts), (["Food"; 2], 1_000), "{case}");
            copies.set(copies.wrong, copies.rent);

            copies.joins_as(accounts, "Food", ["Rent", "Food"], &case);
        }
    }
}

/// The older copy got Food while it was one with the newer one, and Rent after they parted. The newer one got Gifts, which stays when the older one joins it elsewhere.
#[test]
fn a_category_that_moves_is_not_the_one_it_replaced() {
    let copies = Copies::new();
    let (account, wrong) = (copies.setup.account, copies.wrong);
    copies.older(account, Some(wrong));
    copies.set(wrong, copies.food);
    copies.older(wrong, Some(account));
    copies.set(account, copies.rent);
    copies.set(wrong, copies.gifts);
    let other = copies.newer(wrong, None);

    copies.older(account, Some(other));

    assert_eq!(copies.names(other), ["Gifts"]);
}

/// The older copy has Food and moves where another purchase shows its own category. The newer copy comes to the transaction the older one left, and shows its Food there. When the older copy moves on, a later category of the newer one does not count for it. It is the same whether one call for each set Food, or one call set both.
#[test]
fn a_category_that_moves_is_not_that_of_the_copy_that_took_its_place() {
    for sorted in [Sorted::Apart, Sorted::AtOnce] {
        let copies = Copies::sorted(sorted);
        let (account, wrong) = (copies.setup.account, copies.wrong);
        let (third, other) = copies.third(None);
        copies.set(other, copies.gifts);
        let moved = |from, to| copies.setup.correct(third, THIRD, from, to).unwrap().1;
        moved(other, Some(account));
        copies.setup.import_into_any(other, &[500]);
        copies.set(other, copies.fuel);
        copies.older(account, Some(other));
        copies.newer(wrong, Some(account));
        moved(account, None);
        copies.older(other, Some(wrong));
        copies.set(account, copies.rent);
        assert_eq!(copies.shown(), [["Rent"], ["Food"]], "{sorted:?}");

        copies.newer(account, Some(wrong));

        assert_eq!(copies.names(wrong), ["Food"], "{sorted:?}");
    }
}

/// The newer copy joins the older one, which then leaves with its Food, so the Food that stays is the newer one's own. A later category of the older copy does not count for it when that one comes back. It is the same whether one call for each set Food, or one call or one rule set both.
#[test]
fn a_category_that_stays_is_that_of_the_purchase_that_stays() {
    for sorted in [Sorted::Apart, Sorted::AtOnce, Sorted::ByRule] {
        let copies = Copies::sorted(sorted);
        let (account, wrong) = (copies.setup.account, copies.wrong);
        copies.newer(wrong, Some(account));
        copies.older(account, Some(wrong));
        copies.set(wrong, copies.rent);

        copies.older(wrong, Some(account));

        assert_eq!(copies.names(account), ["Food"], "{sorted:?}");
    }
}

/// The row of a file showed the Food of the older copy, which leaves for the newer one. The Food there is the newer one's own, so the row keeps the one it showed. It is the same whether one call for each set Food, or one call or one rule set both.
#[test]
fn a_row_keeps_a_category_when_an_equal_one_of_another_purchase_shows_where_its_own_went() {
    for sorted in [Sorted::Apart, Sorted::AtOnce, Sorted::ByRule] {
        let copies = Copies::sorted(sorted);
        let (account, wrong) = (copies.setup.account, copies.wrong);
        copies.setup.import_into_any(account, &[500]);
        let (third, other) = copies.third(None);
        copies.set(other, copies.gifts);
        let joined = copies.setup.correct(third, THIRD, other, Some(account));
        joined.unwrap();

        copies.older(account, Some(wrong));

        assert_eq!(copies.names(account), ["Food"], "{sorted:?}");
    }
}

/// The older copy moves with its Food, and the newer copy shows its own Food on the transaction the older one left. The older one gets another category, and the undo gives Food back. A later category of the newer copy still does not count for it. It is the same whether one call for each set Food, or one call or one rule set both.
#[test]
fn an_undo_gives_back_the_category_of_the_purchase_that_is_there() {
    for sorted in [Sorted::Apart, Sorted::AtOnce, Sorted::ByRule] {
        let copies = Copies::sorted(sorted);
        let (account, wrong) = (copies.setup.account, copies.wrong);
        let (third, other) = copies.third(None);
        copies.set(other, copies.gifts);
        let moved = |from, to| copies.setup.correct(third, THIRD, from, to).unwrap().1;
        moved(other, Some(account));
        let new = copies.older(account, None);
        copies.newer(wrong, Some(account));
        moved(account, None);
        let set = copies.set(new, copies.fuel).unwrap();
        copies.undo(set);
        copies.set(account, copies.rent);
        assert_eq!(
            [account, new].map(|at| copies.names(at)),
            [["Rent"], ["Food"]],
            "{sorted:?}"
        );

        copies.newer(account, Some(new));

        assert_eq!(copies.names(new), ["Food"], "{sorted:?}");
    }
}

/// A file holds each row, so a correction moves only the purchase. A row showed the Food of the newer copy, then none, then the Gifts of the older one. The undo of Gifts gives it Food, and that is the one of the older copy: a later category of the newer one does not count. It is the same whether one call for each set Food, or one call or one rule set both.
#[test]
fn an_undo_reaches_the_row_where_a_correction_carried_the_category() {
    for sorted in [Sorted::Apart, Sorted::AtOnce, Sorted::ByRule] {
        let copies = Copies::sorted(sorted);
        let (account, wrong) = (copies.setup.account, copies.wrong);
        copies.setup.import_into_any(account, &[500]);
        copies.setup.import_into_any(wrong, &[500]);
        let new = copies.newer(wrong, None);
        copies.setup.import_into_any(new, &[500]);
        copies.newer(new, Some(wrong));
        assert_eq!(copies.names(new), ["none"], "{sorted:?}");
        let set = copies.set(account, copies.gifts).unwrap();
        copies.older(account, Some(new));
        assert_eq!(copies.names(new), ["Gifts"], "{sorted:?}");
        copies.undo(set);
        copies.set(wrong, copies.rent);

        copies.newer(wrong, Some(new));

        assert_eq!(copies.names(new), ["Food"], "{sorted:?}");
    }
}

/// The older copy gets another category and moves with it, and the newer copy shows its own Food on the transaction the older one left. The undo gives the older copy its Food back where it never showed it, also when it goes back over two changes. A later category of the newer copy does not count for it. It is the same whether one call for each set Food, or one call or one rule set both.
#[test]
fn an_undo_gives_a_purchase_that_moved_its_own_category_back() {
    for sorted in [Sorted::Apart, Sorted::AtOnce, Sorted::ByRule] {
        for twice in [false, true] {
            let copies = Copies::sorted(sorted);
            let (account, wrong) = (copies.setup.account, copies.wrong);
            let (third, other) = copies.third(None);
            let moved = |from, to| copies.setup.correct(third, THIRD, from, to).unwrap().1;
            moved(other, Some(account));
            let mut set = copies.set(account, copies.gifts).unwrap();
            if twice {
                moved(account, None);
                copies.setup.import_into_any(account, &[500]);
                let first = set;
                set = copies.set(account, copies.fuel).unwrap();
                copies.undo(first);
            }
            let new = copies.older(account, None);
            copies.newer(wrong, Some(account));
            if !twice {
                moved(account, None);
            }
            copies.undo(set);
            copies.set(account, copies.rent);
            let case = format!("{sorted:?}, twice: {twice}");
            let names = [account, new].map(|at| copies.names(at));
            assert_eq!(names, [["Rent"], ["Food"]], "{case}");

            copies.newer(account, Some(new));

            assert_eq!(copies.names(new), ["Food"], "{case}");
        }
    }
}

/// One call gave both copies Food and another one gave both Gifts, and they change accounts. The undo of Gifts gives each its own Food back: a later category of the older copy does not count for the newer one. It is the same when one call for each set Food.
#[test]
fn an_undo_of_one_call_for_both_copies_gives_each_its_own_category_back() {
    for sorted in [Sorted::Apart, Sorted::AtOnce, Sorted::ByRule] {
        let copies = Copies::sorted(sorted);
        let (account, wrong) = (copies.setup.account, copies.wrong);
        let set = copies.set_both(copies.food, copies.gifts);
        copies.older(account, Some(wrong));
        copies.newer(wrong, Some(account));
        copies.undo(set);
        copies.set(wrong, copies.rent);
        assert_eq!(copies.shown(), [["Food"], ["Rent"]], "{sorted:?}");

        copies.older(wrong, Some(account));

        assert_eq!(copies.names(account), ["Food"], "{sorted:?}");
    }
}

/// One call gave both copies Food, and one gives both and the row of a file Rent. The copies change accounts, so the newer one is now that row, and the undo gives each its Food back. Gifts, set on that row later, stays with the file when the newer copy leaves for the older one, which keeps its Food. It is the same when one call for each set its Food and its Rent.
#[test]
fn an_undo_of_one_call_gives_a_purchase_its_own_category_back_on_another_row() {
    for at_once in [false, true] {
        let copies = Copies::sorted(if at_once {
            Sorted::AtOnce
        } else {
            Sorted::Apart
        });
        let (setup, food, rent) = (&copies.setup, copies.food, copies.rent);
        let (account, wrong) = (setup.account, copies.wrong);
        setup.import_into_any(account, &[500]);
        let rows = [setup.counted(account, 500), setup.counted(wrong, 500)].concat();
        let size = if at_once { rows.len() } else { 1 };
        let sets: Vec<_> = rows
            .chunks(size)
            .map(|rows| {
                let rows: Vec<_> = rows
                    .iter()
                    .map(|row| (*row, setup.category_of(*row).is_some()))
                    .collect();
                let agent = Actor::Agent(copies.agent);
                let set = setup.by(agent, Operation::Correct, move |journal| {
                    for (row, has_food) in rows {
                        if has_food {
                            journal.correct_transaction(row, food, rent)?;
                        } else {
                            journal.classify(row, rent, None)?;
                        }
                    }
                    Ok(())
                });
                set.unwrap().0.unwrap()
            })
            .collect();
        copies.older(account, Some(wrong));
        copies.newer(wrong, Some(account));
        for set in sets {
            let agent = Actor::Agent(copies.agent);
            // An undo that finds nothing to restore saves no batch.
            setup
                .by(agent, Operation::Undo, move |journal| journal.undo(set))
                .unwrap();
        }
        assert_eq!(copies.shown(), [["Food"], ["Food"]], "at once: {at_once}");
        copies.set(account, copies.gifts);

        copies.newer(account, Some(wrong));

        assert_eq!(copies.shown(), [["Gifts"], ["Food"]], "at once: {at_once}");
    }
}

/// Both copies got Food while they were one, and one call gave both Gifts after they parted. That is undone, and the undo is undone, so each has its own Gifts again, also where it moved in between. A later category of the older copy does not count for the newer one.
#[test]
fn an_undone_undo_gives_each_copy_its_own_category_back() {
    for moves in [false, true] {
        let copies = Copies::new();
        let (account, wrong) = (copies.setup.account, copies.wrong);
        copies.join();
        copies.set(account, copies.food);
        copies.part();
        let set = copies.set_both(copies.food, copies.gifts);
        let undo = copies.undo(set);
        let there = if moves {
            copies.newer(wrong, None)
        } else {
            wrong
        };
        copies.undo(undo);
        copies.set(account, copies.rent);
        let names = [account, there].map(|at| copies.names(at));
        assert_eq!(names, [["Rent"], ["Gifts"]], "moves: {moves}");

        copies.older(account, Some(there));

        assert_eq!(copies.names(there), ["Gifts"], "moves: {moves}");
    }
}

/// Both copies share one Food, one call gives each its own Gifts, and that is undone. The older copy moves to a new account before the undo is undone, so no entry of the undo names its new row, which gets the Gifts that the undo took first, that of the older copy. This Gifts leaves the row with the copy.
#[test]
fn an_undone_undo_gives_a_moved_copy_the_category_that_the_undo_took_first() {
    let copies = Copies::new();
    let (account, wrong) = (copies.setup.account, copies.wrong);
    copies.join();
    copies.set(account, copies.food);
    copies.part();
    let undo = copies.undo(copies.set_both(copies.food, copies.gifts));
    let moved = copies.older(account, None);
    let row = copies.setup.counted(moved, 500)[0];
    copies.undo(undo);
    assert_eq!(copies.setup.category_of(row), Some(copies.gifts.0));

    copies.older(moved, Some(wrong));

    assert_eq!(copies.names(wrong), ["Gifts"]);
    assert_eq!(copies.setup.category_of(row), None);
}

/// The row of a file showed the Food of the older copy for a while. The bank then changes the newer copy to the purchase of that row, which gets its Food. A later category of the older copy does not count for it. It is the same whether one call for each set Food, or one call or one rule set both.
#[test]
fn a_category_that_a_sync_carries_is_that_of_the_purchase_it_comes_with() {
    for sorted in [Sorted::Apart, Sorted::AtOnce, Sorted::ByRule] {
        let copies = Copies::sorted(sorted);
        let (setup, account) = (&copies.setup, copies.setup.account);
        setup.import_into_any(account, &[500]);
        let new = copies.older(account, None);
        setup.import_into_any(new, &[500]);
        copies.older(new, Some(account));
        assert_eq!(copies.names(new), ["none"], "{sorted:?}");
        let send = |amount, cursor, minute| {
            let changed = vec![sent_by(AGAIN, "again-0", amount)];
            let sent = update(vec![], changed, &[], cursor);
            setup.send(copies.second, "item-2", sent, minute);
        };
        send(700, "s1", 50);
        copies.newer(copies.wrong, Some(new));
        send(500, "s2", 51);
        assert_eq!(copies.names(new), ["Food"], "{sorted:?}");
        copies.set(account, copies.rent);

        copies.older(account, Some(new));

        assert_eq!(copies.names(new), ["Food"], "{sorted:?}");
    }
}

/// The bank withdraws a purchase and sends it again with another amount, and a sync gives it the Food it had. It joins the row of a file, where Gifts is undone that was set before, and set and undone once more, so the row shows none again. The Food is still that of the purchase when it leaves.
#[test]
fn an_undo_of_another_category_leaves_the_one_that_a_sync_carried() {
    let copies = Copies::new();
    let (setup, account, wrong) = (&copies.setup, copies.setup.account, copies.wrong);
    setup.import_into_any(wrong, &[500]);
    setup.import_into_any(account, &[700]);
    copies.set(wrong, copies.food);
    let gone = update(vec![], vec![], &["again-0"], "s1");
    setup.send(copies.second, "item-2", gone, 50);
    let again = vec![sent_by(AGAIN, "again-0", 700)];
    setup.send(
        copies.second,
        "item-2",
        update(again, vec![], &[], "s2"),
        51,
    );
    let (row, gifts) = (setup.counted(account, 700)[0], copies.gifts);
    let set = || {
        let agent = Actor::Agent(copies.agent);
        let set = setup.by(agent, Operation::Classify, move |journal| {
            journal.classify(row, gifts, None)
        });
        set.unwrap().0.unwrap()
    };
    let before = set();
    copies.newer(wrong, Some(account));
    copies.undo(before);
    copies.undo(set());
    assert_eq!(copies.names(account), ["none"]);

    copies.newer(account, Some(wrong));

    assert_eq!(copies.names(wrong), ["Food", "Food"]);
    assert_eq!(copies.names(account), ["none", "none"]);
}

/// A rule gives the older copy Food. That one leaves for the account of the newer copy, whose purchase the bank withdraws and sends again, so the rule gives Food on the same transaction once more. A later category of the newer copy does not count for the older one.
#[test]
fn a_rule_that_sets_a_transaction_again_makes_another_choice() {
    let mut copies = Copies::new();
    let (account, wrong) = (copies.setup.account, copies.wrong);
    let older = copies.setup.counted(account, 500)[0];
    copies.classify(vec![(older, copies.food)], true);
    copies.newer(wrong, Some(account));
    copies.older(account, Some(wrong));
    let gone = update(vec![], vec![], &["again-0"], "s1");
    copies.setup.send(copies.second, "item-2", gone, 50);
    let again = update(vec![sent_by(AGAIN, "again-0", 500)], vec![], &[], "s2");
    copies.setup.send(copies.second, "item-2", again, 51);
    copies.set(account, copies.rent);
    assert_eq!(copies.shown(), [["Rent"], ["Food"]]);

    copies.newer(account, Some(wrong));

    assert_eq!(copies.names(wrong), ["Food"]);
}

/// Two copies got Food while they were one. A sync carries the Food of the live one to a new transaction. It is still the Food of both, so a later category of the older one counts when they join again.
#[test]
fn a_category_that_a_sync_carries_stays_that_of_both_copies() {
    let copies = Copies::new();
    let (setup, account) = (&copies.setup, copies.setup.account);
    let (third, other) = copies.third(None);
    let moved = |from, to| setup.correct(third, THIRD, from, to).unwrap().1;
    moved(other, Some(account));
    copies.set(account, copies.food);
    let new = moved(account, None);
    let send = |amount, cursor, minute| {
        let changed = vec![sent_by(THIRD, "third-0", amount)];
        let sent = update(vec![], changed, &[], cursor);
        setup.send(third, "item-3", sent, minute);
    };
    send(700, "s1", 70);
    setup.import_into_any(new, &[700]);
    send(500, "s2", 71);
    assert_eq!(copies.names(new), ["Food", "Food"]);
    copies.set(account, copies.rent);

    copies.older(account, Some(new));

    assert_eq!(copies.names(new), ["Food", "Rent"]);
}

/// Both copies got Food while they were one. The older one gets Gifts and then Fuel, and both are undone, the earlier one first. That gives back the Food of both, so a later category of the newer copy counts when they join again.
#[test]
fn an_undo_goes_back_over_an_undone_change_to_the_category_of_both() {
    let copies = Copies::new();
    let (account, wrong) = (copies.setup.account, copies.wrong);
    let (third, other) = copies.third(None);
    let moved = |from, to| copies.setup.correct(third, THIRD, from, to).unwrap().1;
    copies.join();
    copies.set(account, copies.food);
    copies.part();
    moved(other, Some(account));
    let first = copies.set(account, copies.gifts).unwrap();
    moved(account, None);
    let second = copies.set(account, copies.fuel).unwrap();
    copies.undo(first);
    copies.undo(second);
    assert_eq!(copies.names(account), ["Food"]);
    copies.set(wrong, copies.rent);

    copies.join();

    assert_eq!(copies.names(account), ["Rent"]);
}

/// Both copies got Food while they were one, and the older one got Gifts and moved with it, and then Fuel. The undo of Gifts and of Fuel gives it Food back, on a transaction that never showed Food. A later category of the newer copy counts for both.
#[test]
fn a_later_category_counts_also_after_undos_gave_back_the_one_both_had() {
    let copies = Copies::new();
    let (account, wrong) = (copies.setup.account, copies.wrong);
    copies.setup.import_into_any(account, &[900]);
    copies.join();
    copies.set(account, copies.food);
    copies.part();
    let first = copies.set(account, copies.gifts).unwrap();
    let new = copies.older(account, None);
    let second = copies.set(new, copies.fuel).unwrap();
    copies.undo(first);
    copies.undo(second);
    assert_eq!(copies.names(new), ["Food"]);
    copies.set(wrong, copies.rent);

    copies.newer(wrong, Some(new));

    assert_eq!(copies.names(new), ["Rent"]);
}

/// The bank changes a purchase, which carries the Food of a row of a file along, and it gets Gifts later. Both are undone, and it is one with the older copy until that one leaves. The undo of the first undo gives the purchase its Food back.
#[test]
fn a_carried_category_comes_back_after_a_correction_when_its_undo_is_undone() {
    let copies = Copies::new();
    let (setup, account, wrong) = (&copies.setup, copies.setup.account, copies.wrong);
    setup.import_into_any(wrong, &[700]);
    let row = setup.counted(wrong, 700)[0];
    let (agent, food) = (Actor::Agent(copies.agent), copies.food);
    let sort = move |journal: &mut Journal<'_>| journal.classify(row, food, None).map(|_| ());
    let set = setup.by(agent, Operation::Classify, sort).unwrap().0;
    for (amount, cursor, minute) in [(700, "d2", 3), (500, "d3", 4)] {
        let changed = vec![sent_by(AGAIN, "again-0", amount)];
        let changed = update(vec![], changed, &[], cursor);
        setup.send(copies.second, "item-2", changed, minute);
    }
    assert_eq!(copies.names(wrong), ["Food", "Food"]);
    let later = copies.set(wrong, copies.gifts).unwrap();
    let undone = copies.undo(set.unwrap());
    copies.set(account, copies.rent);
    copies.newer(wrong, Some(account));
    copies.undo(later);
    copies.older(account, None);
    assert_eq!(copies.shown(), [["none"], ["none"]]);

    copies.undo(undone);
    copies.newer(account, Some(wrong));

    assert_eq!(copies.names(wrong), ["Food", "Food"]);
}

/// Both copies got one category while they were one, it was merged into Food, and the newer one got Fuel later. Fuel counts when they are one again, also after the older one moved in between.
#[test]
fn a_later_category_counts_also_after_a_merge_and_a_correction() {
    let copies = Copies::new();
    let (account, wrong) = (copies.setup.account, copies.wrong);
    copies.join();
    copies.set(account, copies.gifts);
    copies.part();
    copies.merge(copies.gifts, copies.food);
    copies.set(wrong, copies.fuel);
    let other = copies.older(account, None);
    assert_eq!(copies.names(other), ["Food"]);

    copies.newer(wrong, Some(other));

    assert_eq!(copies.names(other), ["Fuel"]);
}

/// Both copies got Food while they were one. The bank changes the newer one to another amount and back, which carries Food along. The later Rent of the older one counts when they are one again.
#[test]
fn a_later_category_counts_also_after_the_bank_changed_the_other_purchase() {
    for by_rule in [false, true] {
        let mut copies = Copies::new();
        let (account, wrong) = (copies.setup.account, copies.wrong);
        copies.join();
        let sorted = vec![(copies.setup.counted(account, 500)[0], copies.food)];
        copies.classify(sorted, by_rule);
        copies.part();
        copies.setup.import_into_any(wrong, &[500]);
        for (amount, cursor, minute) in [(700, "d2", 3), (500, "d3", 4)] {
            let changed = vec![sent_by(AGAIN, "again-0", amount)];
            let changed = update(vec![], changed, &[], cursor);
            copies.setup.send(copies.second, "item-2", changed, minute);
        }
        copies.set(account, copies.rent);
        let other = copies.newer(wrong, None);
        assert_eq!(copies.names(other), ["Food"]);

        copies.older(account, Some(other));

        assert_eq!(copies.names(other), ["Rent"], "by rule: {by_rule}");
    }
}

/// A purchase leaves the row of a file, which shows its own Rent, for a transaction that shows the category the purchase has. Nothing changes there, so the correction writes no category.
#[test]
fn a_correction_leaves_what_set_a_category_when_another_purchase_has_the_same_one() {
    let copies = Copies::new();
    let account = copies.setup.account;
    let row = copies.row();
    copies.set(row, copies.rent);
    copies.join();
    copies.set(account, copies.food);
    copies.newer(account, Some(row));
    assert_eq!(
        [account, row].map(|at| copies.names(at)),
        [["Food"], ["Rent"]]
    );
    copies.merge(copies.food, copies.fuel);
    let entries = || -> i64 {
        let count = "SELECT count(*) FROM journal_entries WHERE field = 'category'";
        let conn = copies.setup.raw();
        conn.query_row(count, [], |row| row.get(0)).unwrap()
    };
    let before = entries();

    copies.newer(row, Some(account));

    assert_eq!(
        [account, row].map(|at| copies.names(at)),
        [["Fuel"], ["Rent"]]
    );
    assert_eq!(entries(), before);
}

/// The bank withdraws a purchase that joined another one with a category, and sends it again under a new identifier in a later sync. Nothing tells that the new one is the withdrawn one, so it has the category of the transaction it arrives on, and keeps it when a correction parts the two (ADR-0006 decision 14).
#[test]
fn a_purchase_sent_again_later_under_a_new_identifier_has_the_category_it_arrived_on() {
    let (setup, second, wrong) = posted_again(&[500]);
    let food = add_spending_category(&setup.path, "Food");
    setup.categorize(setup.counted(setup.account, 500)[0], food);
    setup
        .correct(setup.connection, FIRST_FEED, setup.account, Some(wrong))
        .unwrap();
    let withdrawn = update(vec![], vec![], &["again-0"], "d2");
    setup.send(second, "item-2", withdrawn, 3);
    let sent = bought(AGAIN, "renamed", &[500]);
    setup.send(second, "item-2", update(sent, vec![], &[], "d3"), 4);
    assert_eq!(shown(&setup, wrong), [Some(food)]);

    setup
        .correct(setup.connection, FIRST_FEED, wrong, Some(setup.account))
        .unwrap();

    assert_eq!(shown(&setup, setup.account), [Some(food)]);
    assert_eq!(shown(&setup, wrong), [Some(food)]);
    assert_eq!(setup.total(), 1_000);
}

/// A purchase whose category was replaced comes along to another transaction, and the replacement is undone there or while it is still alone. The category before it is there again, also after the way back.
#[test]
fn a_category_that_was_replaced_comes_back_with_its_purchase_when_the_replacement_is_undone() {
    let (setup, second, wrong) = posted_again(&[500]);
    let [food, rent] =
        ["Food", "Rent"].map(|name| CategoryId(add_spending_category(&setup.path, name)));
    let (_, key) = setup
        .owner(Operation::CreateKey, |journal| {
            journal.create_key("claude", KeyKind::Full, &[1; 32])
        })
        .unwrap();
    let agent = Actor::Agent(key);
    let purchase = setup.counted(wrong, 500)[0];
    setup
        .by(agent, Operation::Classify, move |journal| {
            journal.classify(purchase, food, None)
        })
        .unwrap();
    let (replaced, _) = setup
        .by(agent, Operation::Correct, move |journal| {
            journal.correct_transaction(purchase, food, rent)
        })
        .unwrap();
    setup
        .correct(second, AGAIN, wrong, Some(setup.account))
        .unwrap();
    assert_eq!(shown(&setup, setup.account), [Some(rent.0)]);
    setup
        .by(agent, Operation::Undo, move |journal| {
            journal.undo(replaced.unwrap())
        })
        .unwrap();
    assert_eq!(shown(&setup, setup.account), [Some(food.0)]);

    setup
        .correct(second, AGAIN, setup.account, Some(wrong))
        .unwrap();

    assert_eq!(shown(&setup, wrong), [Some(food.0)]);
    assert_eq!(shown(&setup, setup.account), [None]);
}

/// The bank gives its purchase a new identifier, and a file reports the equal one of the first connection too. Each has another category when a correction makes them one.
#[test]
fn a_transaction_keeps_its_category_when_a_renamed_purchase_with_another_one_joins_it() {
    let (setup, second, wrong) = posted_again(&[500]);
    let [food, rent] = ["Food", "Rent"].map(|name| add_spending_category(&setup.path, name));
    setup.categorize(setup.counted(setup.account, 500)[0], rent);
    let sent = vec![sent_by(AGAIN, "renamed", 500)];
    let renamed = update(sent, vec![], &["again-0"], "d2");
    setup.send(second, "item-2", renamed, 3);
    setup.import_into_any(setup.account, &[500]);
    setup.categorize(setup.counted(wrong, 500)[0], food);

    setup
        .correct(second, AGAIN, wrong, Some(setup.account))
        .unwrap();
    assert_eq!((setup.total(), setup.total_of(wrong)), (500, 0));
    assert_eq!(setup.category(setup.account, 500), Some(rent));

    setup
        .correct(second, AGAIN, setup.account, Some(wrong))
        .unwrap();
    assert_eq!((setup.total(), setup.total_of(wrong)), (1_000, 500));
    assert_eq!(setup.category(setup.account, 500), Some(rent));
    assert_eq!(setup.category(wrong, 500), Some(food));
}

/// A correction moves a purchase to another transaction. The one it left keeps the category too, because it was set there. An undo of what set it takes it from both, and no later correction brings it back.
#[test]
fn an_undo_takes_a_category_from_a_moved_purchase_and_from_the_transaction_it_left() {
    for by_rule in [false, true] {
        let (setup, second, wrong) = posted_again(&[2_000]);
        let food = CategoryId(add_spending_category(&setup.path, "Food"));
        let (_, key) = setup
            .owner(Operation::CreateKey, |journal| {
                journal.create_key("claude", KeyKind::Full, &[1; 32])
            })
            .unwrap();
        let left = setup.counted(wrong, 2_000)[0];
        let merchant = by_rule.then(|| BankText::new("SHOP".to_owned()));
        let (set, _) = setup
            .by(Actor::Agent(key), Operation::Classify, move |journal| {
                journal.classify(left, food, merchant.as_ref())
            })
            .unwrap();
        let moved = setup.counted(setup.account, 2_000)[0];
        let shown = || {
            let rows = transactions(&setup.path);
            [moved, left].map(|id| rows.iter().find(|row| row.id == id).unwrap().category)
        };
        assert_eq!(shown(), [None, Some(food.0)], "by a rule: {by_rule}");
        setup
            .correct(second, AGAIN, wrong, Some(setup.account))
            .unwrap();
        assert_eq!(shown(), [Some(food.0); 2], "by a rule: {by_rule}");

        setup
            .by(Actor::Agent(key), Operation::Undo, move |journal| {
                journal.undo(set.unwrap())
            })
            .unwrap();
        assert_eq!(shown(), [None; 2], "by a rule: {by_rule}");
        for (from, to) in [(setup.account, wrong), (wrong, setup.account)] {
            setup.correct(second, AGAIN, from, Some(to)).unwrap();
            assert_eq!(shown(), [None; 2], "by a rule: {by_rule}");
            let rows = transactions(&setup.path);
            assert!(
                rows.iter().all(|row| row.category.is_none()),
                "by a rule: {by_rule}"
            );
        }
        assert_eq!(setup.total(), 2_000, "by a rule: {by_rule}");
    }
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

/// The identifiers under which a connection reports its purchases. Each has amounts of its own, so an amount names one purchase.
const PURCHASES: [(&str, [i64; 2]); 2] = [("n-0", [500, 510]), ("n-1", [600, 610])];

/// One step of the property of three connections.
#[derive(Clone, Copy, Debug)]
enum Statement {
    /// The live connection reports a purchase with one of its amounts, for the first time, again, or changed.
    Report(usize, usize),
    Withdraw(usize),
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
        2 => Just(Statement::Reconnect),
        6 => (0..3_usize, any::<bool>()).prop_map(|(which, stays)| Statement::Correct(which, stays)),
        1 => (0..2_usize, prop::sample::select(vec![500_i64, 510, 600, 610]))
            .prop_map(|(account, amount)| Statement::Import(account, amount)),
    ];
    prop::collection::vec(step, 4..24)
}

/// One of the bank's identifiers for the account: the place of its connection, the identifier, and the stored account the owner's answers give it.
type Answered = (usize, String, AccountId);

/// Everything each connection, the oldest first, said of each purchase, in order: its amount, or that it is gone.
type Said = BTreeMap<(usize, usize), Vec<Option<i64>>>;

/// An account and the amount of a purchase in it.
type Counted = (i64, i64);

/// The accounts and amounts that count, with today's answers: what a file reported, and what was said last of a purchase under each identifier, unless the same was said under a later one and then something else. A withdrawal by another feed than the one that reported the purchase last ends only the report under that identifier: an earlier identifier under which the same was said keeps the purchase as it was changed last (ADR-0006 decision 11). It knows nothing of links or transactions.
fn expected(feeds: &[Answered], said: &Said, imports: &[(AccountId, i64)]) -> BTreeSet<Counted> {
    let mut told: BTreeMap<(usize, usize), Vec<Option<Counted>>> = BTreeMap::new();
    for (&(connection, purchase), words) in said {
        let account = feeds[connection].2.0;
        let words = words
            .iter()
            .map(|word| word.map(|amount| (account, amount)));
        told.insert((connection, purchase), words.collect());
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

    /// Three connections of one bank, connected one after the other, and two stored accounts. Whatever the connections report, change and withdraw, whatever files the owner imports, and however often the owner corrects the account of any feed, each account counts exactly what a simple model of those statements says. A correction and the correction back give the same totals, and every live link is there again. The bank's other account, which every sync reports too, is never touched.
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
        let mut said = Said::new();
        let mut imports = Vec::new();
        for (step, taken) in steps.into_iter().enumerate() {
            let minute = i64::try_from(step).unwrap();
            let last = connections.len() - 1;
            let mut sent = vec![sent_by(SAVINGS, &format!("s-{step}"), 500)];
            let mut withdrawn = Vec::new();
            match taken {
                Statement::Report(purchase, amount) => {
                    let amount = PURCHASES[purchase].1[amount];
                    said.entry((last, purchase)).or_default().push(Some(amount));
                    sent.push(sent_by(&feeds[last].1, PURCHASES[purchase].0, amount));
                }
                Statement::Withdraw(purchase) => {
                    said.entry((last, purchase)).or_default().push(None);
                    withdrawn.push(PURCHASES[purchase].0);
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
                    let which = which.min(last);
                    if (0..2).any(|purchase| said.get(&(which, purchase)).is_some_and(|words| words.iter().any(Option::is_some))) {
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

/// The bank changes a purchase to equal one whose category a correction brought, and the second one leaves again. The changed one has what it had before, also when that was none.
#[test]
fn a_purchase_the_bank_changed_to_equal_a_brought_one_keeps_what_it_had() {
    for had in [true, false] {
        let (setup, second, wrong) = posted_again(&[500]);
        let category = add_spending_category(&setup.path, "Food");
        setup.remove(second, 3);
        let third = add_connection(&setup.path, "item-3", "sentinel-access-token-3");
        let joined = add_account(&setup.path, third, THIRD);
        let sent = vec![sent_by(THIRD, "third", 900)];
        setup.send(third, "item-3", update(sent, vec![], &[], "e1"), 4);
        setup.categorize(setup.counted(wrong, 500)[0], category);
        if had {
            setup.categorize(setup.counted(joined, 900)[0], category);
        }
        setup.correct(second, AGAIN, wrong, Some(joined)).unwrap();
        let changed = vec![sent_by(THIRD, "third", 500)];
        setup.send(third, "item-3", update(vec![], changed, &[], "e2"), 5);
        assert_eq!(setup.total_of(joined), 500);
        assert_eq!(setup.category(joined, 500), Some(category));

        setup.correct(second, AGAIN, joined, Some(wrong)).unwrap();

        assert_eq!((setup.total_of(joined), setup.total_of(wrong)), (500, 500));
        assert_eq!(setup.category(wrong, 500), Some(category));
        assert_eq!(setup.category(joined, 500), had.then_some(category));
    }
}

/// The bank withdraws a purchase and sends another one, which takes the place of the first and gets a category. Then the bank sends the first one again, which has a transaction of its own now. The category belongs to the other one alone, also after a correction and the way back.
#[test]
fn a_purchase_sent_again_beside_the_one_that_took_its_place_gets_no_category_from_it() {
    let (setup, second, wrong) = posted_again(&[500]);
    let category = add_spending_category(&setup.path, "Food");
    let withdrawn = update(vec![], vec![], &["again-0"], "d2");
    setup.send(second, "item-2", withdrawn, 3);
    let sent = bought(AGAIN, "other", &[500]);
    setup.send(second, "item-2", update(sent, vec![], &[], "d3"), 4);
    setup.categorize(setup.counted(wrong, 500)[0], category);
    let sent = bought(AGAIN, "again", &[500]);
    setup.send(second, "item-2", update(sent, vec![], &[], "d4"), 5);
    assert_eq!(shown(&setup, wrong), [None, Some(category)]);

    setup
        .correct(second, AGAIN, wrong, Some(setup.account))
        .unwrap();

    assert_eq!(shown(&setup, setup.account), [None, Some(category)]);
    setup
        .correct(second, AGAIN, setup.account, Some(wrong))
        .unwrap();
    assert_eq!(shown(&setup, wrong), [None, Some(category)]);
    assert_eq!(shown(&setup, setup.account), [None]);
    assert_eq!(setup.total(), 1_500);
}

/// The bank withdraws the purchase of the newer connection and sends it again, while it is one with the older connection's.
#[test]
fn a_purchase_sent_again_beside_an_older_one_keeps_its_own_category() {
    for older in [None, Some("Food")] {
        let (setup, second, wrong) = posted_again(&[500]);
        let own = add_spending_category(&setup.path, "Gifts");
        let older = older.map(|name| add_spending_category(&setup.path, name));
        setup.categorize(setup.counted(wrong, 500)[0], own);
        if let Some(older) = older {
            setup.categorize(setup.counted(setup.account, 500)[0], older);
        }
        setup
            .correct(second, AGAIN, wrong, Some(setup.account))
            .unwrap();
        let shown = older.or(Some(own));
        assert_eq!(setup.category(setup.account, 500), shown);
        let withdrawn = update(vec![], vec![], &["again-0"], "d2");
        setup.send(second, "item-2", withdrawn, 3);
        let sent = bought(AGAIN, "again", &[500]);
        setup.send(second, "item-2", update(sent, vec![], &[], "d3"), 4);
        assert_eq!(setup.category(setup.account, 500), shown);

        let (_, new) = setup.correct(second, AGAIN, setup.account, None).unwrap();

        assert_eq!((setup.total(), setup.total_of(new)), (1_000, 500));
        assert_eq!(setup.category(new, 500), Some(own), "older: {older:?}");
        assert_eq!(setup.category(setup.account, 500), older);
    }
}

/// Two purchases with different categories are one transaction, and the bank gives the one whose category is not shown a new identifier.
#[test]
fn a_renamed_purchase_has_its_own_category_when_the_transaction_showed_another_one() {
    let (setup, second, wrong) = posted_again(&[500]);
    let [shows, hidden] = ["Food", "Rent"].map(|name| add_spending_category(&setup.path, name));
    let account = setup.account;
    setup.categorize(setup.counted(account, 500)[0], shows);
    setup.categorize(setup.counted(wrong, 500)[0], hidden);
    setup.correct(second, AGAIN, wrong, Some(account)).unwrap();
    let renamed = bought(AGAIN, "renamed", &[500]);
    let renamed = update(renamed, vec![], &["again-0"], "d2");
    setup.send(second, "item-2", renamed, 3);
    assert_eq!(
        (setup.total(), shown(&setup, account)),
        (500, vec![Some(shows)])
    );

    setup.correct(second, AGAIN, account, Some(wrong)).unwrap();

    assert_eq!(shown(&setup, account), [Some(shows)]);
    assert_eq!(shown(&setup, wrong), [Some(hidden)]);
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

/// Both connections report the first of two equal purchases, and the bank withdraws it from each in a sync of its own.
#[test]
fn a_purchase_sent_again_does_not_bring_back_a_report_that_ended_in_another_sync() {
    let (setup, second, other) = overlapping();
    let sent = update(bought(FIRST_FEED, "p", &[500, 500]), vec![], &[], "c1");
    setup.apply(sent, 0);
    let sent = |cursor| update(bought(AGAIN, "q", &[500]), vec![], &[], cursor);
    setup.send(second, "item-2", sent("d1"), 1);
    let withdrawn = update(vec![], vec![], &["q-0"], "d2");
    setup.send(second, "item-2", withdrawn, 2);
    setup.apply(update(vec![], vec![], &["p-0"], "c2"), 3);
    setup.remove(setup.connection, 4);
    name_bank(&setup.path, second, "bank-1");
    setup
        .correct(second, AGAIN, other, Some(setup.account))
        .unwrap();
    assert_eq!(setup.total(), 500);

    setup.send(second, "item-2", sent("d3"), 5);

    assert_eq!((setup.total(), setup.total_of(other)), (500, 0));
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
        sent_by("account-card-two", "w", 10_000),
    ];
    setup.apply(update(sent, vec![], &[], "c3"), 2);
    let category = add_spending_category(&setup.path, "Rent");
    setup.categorize(setup.counted(card, 10_000)[1], category);
    let totals = || [setup.account, card, new].map(|held| setup.total_of(held));

    let (there, _) = setup
        .correct(bank, FIRST_FEED, setup.account, Some(new))
        .unwrap();
    assert_eq!(totals(), [0, 20_000, 10_000]);
    let moved = vec![sent_by(FIRST_FEED, "q", 10_000)];
    setup.apply(update(moved, vec![], &[], "c4"), 3);
    assert_eq!(totals(), [0, 10_000, 20_000]);
    let (back, _) = setup
        .correct(bank, FIRST_FEED, new, Some(setup.account))
        .unwrap();

    assert_eq!(totals(), [20_000, 10_000, 0]);
    assert_eq!(setup.category(card, 10_000), Some(category));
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
fn a_purchase_the_first_connection_withdrew_counts_once_through_a_change_and_the_change_back() {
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
    setup.categorize(setup.counted(setup.account, 500)[0], earlier);
    for (from, to) in [(setup.account, other), (other, setup.account)] {
        setup
            .correct(setup.connection, FIRST_FEED, from, Some(to))
            .unwrap();
    }
    setup.apply(update(vec![], vec![], &["one-0"], "c2"), 1);
    assert_eq!(setup.total(), 0);
    setup.remove(setup.connection, 2);
    let second = add_connection(&setup.path, "item-2", "sentinel-access-token-2");
    setup.continue_account(setup.account, second, AGAIN);
    let sent = bought(AGAIN, "again", &[500]);
    setup.send(second, "item-2", update(sent, vec![], &[], "d1"), 3);
    setup.categorize(setup.counted(setup.account, 500)[0], later);

    // Only the second connection still reports the purchase, so it counts in the account of that connection alone (ADR-0023 decision 29).
    for (from, to) in [(setup.account, other), (other, setup.account)] {
        let (batch, _) = setup.correct(second, AGAIN, from, Some(to)).unwrap();
        assert_eq!(setup.counted(to, 500).len(), 1);
        assert_eq!(setup.counted(from, 500).len(), 0);
        assert_eq!((setup.total_of(to), setup.total_of(from)), (500, 0));
        assert_eq!(setup.total(), 500);
        assert_eq!(setup.category(to, 500), Some(later));
        setup.refuses_to_undo(batch.unwrap());
    }
}

#[test]
fn a_purchase_one_connection_reported_keeps_its_transaction_and_the_category_set_last() {
    let setup = setup();
    setup.describe(setup.account, "First Bank", "1111");
    let other = add_closed_account(&setup.path, "Card", "First Bank", "2222");
    setup.leave_by_an_earlier_connection(other, setup.connection, "account-card");
    let (first, last) = (
        add_spending_category(&setup.path, "Rent"),
        add_spending_category(&setup.path, "Hobbies"),
    );
    let sent = bought(FIRST_FEED, "one", &[500]);
    setup.apply(update(sent, vec![], &[], "c1"), 0);
    let purchase = setup.counted(setup.account, 500);
    setup.categorize(purchase[0], first);
    setup
        .correct(setup.connection, FIRST_FEED, setup.account, Some(other))
        .unwrap();
    assert_eq!(setup.counted(other, 500), purchase);
    assert_eq!(setup.category(other, 500), Some(first));
    let changed = bought(FIRST_FEED, "one", &[600]);
    setup.apply(update(vec![], changed, &[], "c2"), 1);
    setup.categorize(purchase[0], last);

    setup
        .correct(setup.connection, FIRST_FEED, other, Some(setup.account))
        .unwrap();

    assert_eq!(setup.counted(setup.account, 600), purchase);
    assert_eq!(setup.category(setup.account, 600), Some(last));
    assert_eq!(setup.total(), 600);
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
/// A repair gives the purchase's feed another identifier. Then the transaction the purchase had first, which a file reports too, changes under a later feed.
#[test]
fn a_change_of_a_transaction_a_purchase_left_says_nothing_of_that_purchase() {
    let setup = setup();
    setup.describe(setup.account, "First Bank", "1111");
    let other = add_closed_account(&setup.path, "Card", "First Bank", "2222");
    setup.leave_by_an_earlier_connection(other, setup.connection, "account-card");
    let bank = setup.connection;
    let sent = vec![sent_by(FIRST_FEED, "one", 500)];
    setup.apply(update(sent, vec![], &[], "c1"), 0);
    setup.import_into(setup.account, &[500]);
    setup
        .correct(bank, FIRST_FEED, setup.account, Some(other))
        .unwrap();
    setup.continue_account(other, bank, NEW_FEED);
    let sent = vec![sent_by(NEW_FEED, "one", 500)];
    setup.apply(update(sent, vec![], &[], "c2"), 1);
    setup.continue_account(setup.account, bank, THIRD);
    let sent = vec![sent_by(THIRD, "two", 500)];
    setup.apply(update(sent, vec![], &[], "c3"), 2);
    let changed = Transaction {
        description: BankText::new("CORNER SHOP".to_owned()),
        ..sent_by(THIRD, "two", 500)
    };
    setup.apply(update(vec![], vec![changed], &[], "c4"), 3);

    let (_, new) = setup.correct(bank, NEW_FEED, other, None).unwrap();

    assert_eq!((setup.total_of(new), setup.total_of(other)), (500, 0));
}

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
    assert_eq!(setup.category(wrong, 900), Some(chosen));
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
        // The newer one speaks first, so the order of the purchases does not say which one is older.
        for (connection, item, feed, _) in feeds.into_iter().rev() {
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
fn two_feeds_moved_one_after_the_other_both_keep_the_category_when_one_goes_back() {
    let (setup, second) = connected_again(&[2_000]);
    let category = add_spending_category(&setup.path, "Food");
    setup.continue_account(setup.account, second, AGAIN);
    let sent = bought(AGAIN, "again", &[2_000]);
    setup.send(second, "item-2", update(sent, vec![], &[], "d1"), 2);
    setup.categorize(setup.counted(setup.account, 2_000)[0], category);
    let (_, other) = setup.correct(second, AGAIN, setup.account, None).unwrap();
    setup
        .correct(setup.connection, FIRST_FEED, setup.account, Some(other))
        .unwrap();

    setup
        .correct(second, AGAIN, other, Some(setup.account))
        .unwrap();

    assert_eq!((setup.total(), setup.total_of(other)), (4_000, 2_000));
    assert_eq!(setup.category(setup.account, 2_000), Some(category));
    assert_eq!(setup.category(other, 2_000), Some(category));

    setup
        .correct(second, AGAIN, setup.account, Some(other))
        .unwrap();

    assert_eq!((setup.total(), setup.total_of(other)), (2_000, 2_000));
    assert_eq!(setup.category(other, 2_000), Some(category));
}

/// Two purchases that a correction makes one show one category: the one of the older connection's purchase, or the other one's when it has none. When they part again, each has the category it had, or none, as after the undo of an exclusion (ADR-0006 decision 17). A category set while they were one stays on both.
#[test]
fn two_purchases_that_part_again_have_the_categories_they_had_or_the_one_set_meanwhile() {
    let cases = [
        (None, None),
        (Some("Food"), None),
        (Some("Rent"), None),
        (None, Some("Gifts")),
        (Some("Rent"), Some("Gifts")),
    ];
    for (own, meanwhile) in cases {
        for older_leaves in [false, true] {
            let (setup, second, wrong) = posted_again(&[2_000]);
            let categories: BTreeMap<&str, i64> = ["Food", "Rent", "Gifts"]
                .map(|name| (name, add_spending_category(&setup.path, name)))
                .into();
            setup.categorize(setup.counted(wrong, 2_000)[0], categories["Food"]);
            if let Some(own) = own {
                setup.categorize(setup.counted(setup.account, 2_000)[0], categories[own]);
            }
            let (_, joined) = setup.correct(second, AGAIN, wrong, None).unwrap();
            setup
                .correct(setup.connection, FIRST_FEED, setup.account, Some(joined))
                .unwrap();
            let shown = Some(categories[own.unwrap_or("Food")]);
            assert_eq!(
                (setup.total(), setup.category(joined, 2_000)),
                (2_000, shown)
            );
            if let Some(meanwhile) = meanwhile {
                setup.categorize(setup.counted(joined, 2_000)[0], categories[meanwhile]);
            }

            let (older, newer) = if older_leaves {
                let older = setup.correct(setup.connection, FIRST_FEED, joined, None);
                (older.unwrap().1, joined)
            } else {
                let newer = setup.correct(second, AGAIN, joined, None);
                (joined, newer.unwrap().1)
            };

            let case = format!("{own:?}, then {meanwhile:?}, the older leaves: {older_leaves}");
            assert_eq!(setup.total(), 4_000, "{case}");
            let kept = |name: Option<&str>| meanwhile.or(name).map(|name| categories[name]);
            assert_eq!(setup.category(older, 2_000), kept(own), "{case}");
            assert_eq!(setup.category(newer, 2_000), kept(Some("Food")), "{case}");
        }
    }
}

/// A purchase joins one that has a category of its own, leaves for a new account, and has there the category it had before, or none. While they are one, they show the older connection's category, or the other one when it has none. The way there passes a purchase with no category, which loses the one that was brought.
#[test]
fn a_purchase_that_joined_one_with_a_category_has_its_own_again_in_a_new_account() {
    for had in [false, true] {
        let (setup, second, wrong) = posted_again(&[2_000]);
        let [food, rent] = ["Food", "Rent"].map(|name| add_spending_category(&setup.path, name));
        setup.remove(second, 3);
        let third = add_connection(&setup.path, "item-3", "sentinel-access-token-3");
        let joined = add_account(&setup.path, third, THIRD);
        let sent = vec![sent_by(THIRD, "third", 2_000)];
        setup.send(third, "item-3", update(sent, vec![], &[], "e1"), 4);
        setup.categorize(setup.counted(joined, 2_000)[0], rent);
        if had {
            setup.categorize(setup.counted(wrong, 2_000)[0], food);
        }
        let brought = had.then_some(food);
        setup
            .correct(second, AGAIN, wrong, Some(setup.account))
            .unwrap();
        assert_eq!(setup.category(setup.account, 2_000), brought, "had: {had}");

        setup
            .correct(second, AGAIN, setup.account, Some(joined))
            .unwrap();

        assert_eq!((setup.total(), setup.total_of(joined)), (4_000, 2_000));
        assert_eq!(setup.category(setup.account, 2_000), None, "had: {had}");
        let shown = brought.or(Some(rent));
        assert_eq!(setup.category(joined, 2_000), shown, "had: {had}");

        let (_, alone) = setup.correct(second, AGAIN, joined, None).unwrap();

        assert_eq!((setup.total(), setup.total_of(alone)), (6_000, 2_000));
        assert_eq!(setup.category(joined, 2_000), Some(rent), "had: {had}");
        assert_eq!(setup.category(alone, 2_000), brought, "had: {had}");
    }
}

#[test]
fn a_correction_of_a_purchase_with_no_category_journals_no_category() {
    let setup = setup();
    setup.describe(setup.account, "First Bank", "1111");
    let sent = bought(FIRST_FEED, "one", &[500]);
    setup.apply(update(sent, vec![], &[], "c1"), 0);
    let first = setup.counted(setup.account, 500);
    setup.apply(update(vec![], vec![], &["one-0"], "c2"), 1);
    setup.remove(setup.connection, 2);
    let second = add_connection(&setup.path, "item-2", "sentinel-access-token-2");
    setup.continue_account(setup.account, second, AGAIN);
    let sent = bought(AGAIN, "again", &[500]);
    setup.send(second, "item-2", update(sent, vec![], &[], "d1"), 3);
    assert_eq!(setup.counted(setup.account, 500), first);

    let (batch, new) = setup.correct(second, AGAIN, setup.account, None).unwrap();

    // The purchase has another transaction now, and the one it left counts no longer.
    assert_eq!(setup.counted(new, 500).len(), 1);
    assert_ne!(setup.counted(new, 500), first);
    assert_eq!(
        (setup.total_of(new), setup.total_of(setup.account)),
        (500, 0)
    );
    assert_eq!(setup.category(new, 500), None);
    let entries: i64 = setup
        .raw()
        .query_row(
            "SELECT count(*) FROM journal_entries WHERE batch_id = ?1 AND field = 'category'",
            [batch.unwrap().0],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(entries, 0);
}

/// The owner gives a transaction a category, and only then another connection reports the same purchase. That purchase has the category from its arrival, so it takes it along, and the transaction keeps it.
#[test]
fn a_category_the_account_had_before_the_feed_joined_goes_along_with_its_purchase() {
    let (setup, second) = connected_again(&[1_999_550, 450]);
    let category = add_spending_category(&setup.path, "Coffee");
    setup.categorize(setup.counted(setup.account, 450)[0], category);
    setup.continue_account(setup.account, second, AGAIN);
    let sent = bought(AGAIN, "again", &[499_550, 450]);
    setup.send(second, "item-2", update(sent, vec![], &[], "d1"), 2);

    let (_, new) = setup.correct(second, AGAIN, setup.account, None).unwrap();

    assert_eq!(setup.category(setup.account, 450), Some(category));
    assert_eq!(setup.category(new, 450), Some(category));
}

#[test]
fn a_purchase_brings_the_category_set_last_back_to_the_transaction_it_had() {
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

    assert_eq!(setup.category(setup.account, 500), Some(later));
    assert_eq!(setup.total(), 500);
}

#[test]
fn a_purchase_with_no_category_leaves_the_one_another_brought() {
    let (setup, second, wrong) = posted_again(&[500]);
    let category = add_spending_category(&setup.path, "Food");
    setup.categorize(setup.counted(wrong, 500)[0], category);
    setup
        .correct(second, AGAIN, wrong, Some(setup.account))
        .unwrap();
    assert_eq!(setup.category(setup.account, 500), Some(category));

    let (_, new) = setup
        .correct(setup.connection, FIRST_FEED, setup.account, None)
        .unwrap();

    assert_eq!((setup.total(), setup.total_of(new)), (1_000, 500));
    assert_eq!(setup.category(new, 500), None);
    assert_eq!(setup.category(setup.account, 500), Some(category));
}

/// The bank gives a purchase another identifier while it is one with a purchase that has no category.
#[test]
fn a_purchase_with_a_new_identifier_takes_its_category_along() {
    let (setup, second, wrong) = posted_again(&[500]);
    let category = add_spending_category(&setup.path, "Food");
    setup.categorize(setup.counted(wrong, 500)[0], category);
    setup
        .correct(second, AGAIN, wrong, Some(setup.account))
        .unwrap();
    let sent = vec![sent_by(AGAIN, "renamed", 500)];
    let changes = update(sent, vec![], &["again-0"], "d2");
    setup.send(second, "item-2", changes, 3);
    assert_eq!(setup.category(setup.account, 500), Some(category));

    let (_, new) = setup.correct(second, AGAIN, setup.account, None).unwrap();

    assert_eq!((setup.total(), setup.total_of(new)), (1_000, 500));
    assert_eq!(setup.category(new, 500), Some(category));
    assert_eq!(setup.category(setup.account, 500), None);
}

/// The bank sends the withdrawn purchase later under another identifier. It has the category it arrived on, and takes it along. The purchase of the file never had one.
#[test]
fn a_category_leaves_the_transaction_of_a_file_with_the_purchase_sent_again() {
    let (setup, second, category) = withdrawn_from_the_transaction_of_a_file();
    let sent = vec![sent_by(AGAIN, "later", 500)];
    setup.send(second, "item-2", update(sent, vec![], &[], "d3"), 4);

    let (_, new) = setup.correct(second, AGAIN, setup.account, None).unwrap();

    assert_eq!((setup.total(), setup.total_of(new)), (1_000, 500));
    assert_eq!(setup.category(setup.account, 500), None);
    assert_eq!(setup.category(new, 500), Some(category));
}

/// A correction moves another purchase, one with no category, away from the transaction of the file and of the withdrawn purchase.
#[test]
fn a_category_stays_with_a_withdrawn_purchase_when_another_one_leaves() {
    let (setup, _, category) = withdrawn_from_the_transaction_of_a_file();

    let (_, new) = setup
        .correct(setup.connection, FIRST_FEED, setup.account, None)
        .unwrap();

    assert_eq!((setup.total(), setup.total_of(new)), (1_000, 500));
    assert_eq!(setup.category(setup.account, 500), Some(category));
    assert_eq!(setup.category(new, 500), None);
}

/// The first purchase, which has a category, was one with the second for a while. The transaction it was set on belongs to the second purchase from then on.
#[test]
fn a_transaction_that_a_purchase_left_gives_its_old_category_to_no_other_purchase() {
    let (setup, second, wrong) = posted_again(&[500]);
    let category = add_spending_category(&setup.path, "Food");
    setup.categorize(setup.counted(setup.account, 500)[0], category);
    let first = (setup.connection, FIRST_FEED);

    for (feed, from, to) in [
        (first, setup.account, wrong),
        (first, wrong, setup.account),
        ((second, AGAIN), wrong, setup.account),
        ((second, AGAIN), setup.account, wrong),
    ] {
        setup.correct(feed.0, feed.1, from, Some(to)).unwrap();
    }

    assert_eq!((setup.total(), setup.total_of(wrong)), (1_000, 500));
    assert_eq!(setup.category(setup.account, 500), Some(category));
    assert_eq!(setup.category(wrong, 500), None);
}

/// Two purchases change places. The one with no category takes the transaction that the other one left with its category.
#[test]
fn a_purchase_takes_no_category_from_a_transaction_that_another_one_left() {
    let (setup, second, wrong) = posted_again(&[500]);
    let category = add_spending_category(&setup.path, "Food");
    setup.categorize(setup.counted(wrong, 500)[0], category);
    setup
        .correct(second, AGAIN, wrong, Some(setup.account))
        .unwrap();

    setup
        .correct(setup.connection, FIRST_FEED, setup.account, Some(wrong))
        .unwrap();

    assert_eq!((setup.total(), setup.total_of(wrong)), (1_000, 500));
    assert_eq!(setup.category(setup.account, 500), Some(category));
    assert_eq!(setup.category(wrong, 500), None);
}

/// A purchase leaves the transaction it shares with another one, which then gets Food and leaves too. No purchase is on that transaction any more, so it keeps Food. The first purchase comes back to it and shows the category set on it meanwhile, or none.
#[test]
fn a_purchase_that_comes_back_shows_no_category_that_another_one_left_on_its_transaction() {
    for named in [true, false] {
        let (setup, second, wrong) = posted_again(&[500]);
        let [food, rent] = ["Food", "Rent"].map(|name| add_spending_category(&setup.path, name));
        let (first, account) = (setup.connection, setup.account);
        let shared = setup.counted(account, 500)[0];
        setup.correct(second, AGAIN, wrong, Some(account)).unwrap();
        setup
            .correct(first, FIRST_FEED, account, Some(wrong))
            .unwrap();
        assert_eq!(setup.counted(account, 500), [shared]);
        setup.categorize(shared, food);
        let own = named.then_some(rent);
        if let Some(rent) = own {
            setup.categorize(setup.counted(wrong, 500)[0], rent);
        }
        let (_, new) = setup.correct(second, AGAIN, account, None).unwrap();
        assert_eq!(setup.category_of(shared), Some(food));

        setup
            .correct(first, FIRST_FEED, wrong, Some(account))
            .unwrap();

        assert_eq!(setup.counted(account, 500), [shared]);
        assert_eq!(setup.category_of(shared), own);
        assert_eq!(setup.category(new, 500), Some(food));
        assert_eq!(setup.total(), 1_000);
    }
}

/// Two equal purchases have a category each. The bank withdraws both and sends one of them again. A correction makes both one with the row of a file, which has none, and the category of the one the bank still reports shows.
#[test]
fn the_category_of_a_reported_purchase_shows_before_that_of_a_withdrawn_one() {
    let (setup, second, wrong) = posted_again(&[500]);
    let [food, rent] = ["Food", "Rent"].map(|name| add_spending_category(&setup.path, name));
    let first = setup.counted(wrong, 500)[0];
    setup.categorize(first, food);
    let sent = bought(AGAIN, "other", &[500]);
    setup.send(second, "item-2", update(sent, vec![], &[], "d2"), 3);
    let mut rows = setup.counted(wrong, 500).into_iter();
    setup.categorize(rows.find(|row| *row != first).unwrap(), rent);
    for (gone, cursor) in [("again-0", "d3"), ("other-0", "d4")] {
        setup.send(second, "item-2", update(vec![], vec![], &[gone], cursor), 4);
    }
    let sent = bought(AGAIN, "other", &[500]);
    setup.send(second, "item-2", update(sent, vec![], &[], "d5"), 5);
    setup.import_into_any(setup.account, &[500]);

    setup
        .correct(second, AGAIN, wrong, Some(setup.account))
        .unwrap();

    assert_eq!(setup.total(), 500);
    assert_eq!(shown(&setup, setup.account), [Some(rent)]);
}

/// A purchase with no category of its own joined one that has a category, and keeps that category when the other one leaves. From the next correction on it is its own.
#[test]
fn a_category_kept_when_two_purchases_part_goes_along_in_later_corrections() {
    let (setup, second) = connected_again(&[2_000]);
    let category = add_spending_category(&setup.path, "Food");
    setup.categorize(setup.counted(setup.account, 2_000)[0], category);
    setup.continue_account(setup.account, second, AGAIN);
    let sent = bought(AGAIN, "again", &[2_000]);
    setup.send(second, "item-2", update(sent, vec![], &[], "d1"), 2);
    let (_, other) = setup
        .correct(setup.connection, FIRST_FEED, setup.account, None)
        .unwrap();
    assert_eq!(setup.category(other, 2_000), Some(category));
    assert_eq!(setup.category(setup.account, 2_000), Some(category));
    setup.remove(second, 3);
    let third = add_connection(&setup.path, "item-3", "sentinel-access-token-3");
    let joined = add_account(&setup.path, third, THIRD);
    let sent = vec![sent_by(THIRD, "third", 2_000)];
    setup.send(third, "item-3", update(sent, vec![], &[], "e1"), 4);

    setup
        .correct(second, AGAIN, setup.account, Some(joined))
        .unwrap();

    assert_eq!((setup.total(), setup.total_of(joined)), (4_000, 2_000));
    assert_eq!(setup.category(joined, 2_000), Some(category));

    let (_, alone) = setup.correct(second, AGAIN, joined, None).unwrap();

    assert_eq!((setup.total(), setup.total_of(alone)), (6_000, 2_000));
    assert_eq!(setup.category(alone, 2_000), Some(category));
    assert_eq!(setup.category(joined, 2_000), None);
}

/// The older purchase becomes one with a purchase that the bank withdrew, so neither counts until the bank sends that one again. Both then show the older one's category or, when it has none, the other one's.
#[test]
fn a_purchase_joins_a_withdrawn_one_and_each_has_its_own_category_when_they_part() {
    for older in [None, Some("Food")] {
        let (setup, second, wrong) = posted_again(&[500]);
        let own = add_spending_category(&setup.path, "Gifts");
        let older = older.map(|name| add_spending_category(&setup.path, name));
        setup.categorize(setup.counted(wrong, 500)[0], own);
        if let Some(older) = older {
            setup.categorize(setup.counted(setup.account, 500)[0], older);
        }
        let withdrawn = update(vec![], vec![], &["again-0"], "d2");
        setup.send(second, "item-2", withdrawn, 3);
        let first = (setup.connection, FIRST_FEED);
        setup
            .correct(first.0, first.1, setup.account, Some(wrong))
            .unwrap();
        assert_eq!(setup.total(), 0);
        let sent = bought(AGAIN, "again", &[500]);
        setup.send(second, "item-2", update(sent, vec![], &[], "d3"), 4);
        assert_eq!((setup.total(), setup.total_of(wrong)), (500, 500));
        assert_eq!(setup.category(wrong, 500), older.or(Some(own)));

        let (_, new) = setup.correct(first.0, first.1, wrong, None).unwrap();

        assert_eq!((setup.total(), setup.total_of(new)), (1_000, 500));
        assert_eq!(setup.category(new, 500), older);
        assert_eq!(setup.category(wrong, 500), Some(own), "older: {older:?}");
    }
}

/// The bank connected three times, each time with its account wrongly answered as a new one. Each connection reports the purchase of 20.00, and only the last one is live. Returns each connection with its feed and account, the oldest first.
fn connected_three_times() -> (Setup, [(ConnectionId, &'static str, AccountId); 3]) {
    let (setup, second, wrong) = posted_again(&[2_000]);
    setup.remove(second, 3);
    let third = add_connection(&setup.path, "item-3", "sentinel-access-token-3");
    let newest = add_account(&setup.path, third, THIRD);
    let sent = vec![sent_by(THIRD, "third", 2_000)];
    setup.send(third, "item-3", update(sent, vec![], &[], "e1"), 4);
    let feeds = [
        (setup.connection, FIRST_FEED, setup.account),
        (second, AGAIN, wrong),
        (third, THIRD, newest),
    ];
    (setup, feeds)
}

#[test]
fn the_older_of_two_remaining_purchases_shows_its_category_when_the_oldest_leaves() {
    let (setup, [first, second, third]) = connected_three_times();
    let joined = first.2;
    let categories = ["Food", "Rent", "Gifts"].map(|name| add_spending_category(&setup.path, name));
    for ((.., account), category) in [first, second, third].into_iter().zip(categories) {
        setup.categorize(setup.counted(account, 2_000)[0], category);
    }
    for (connection, feed, from) in [second, third] {
        setup.correct(connection, feed, from, Some(joined)).unwrap();
    }
    assert_eq!(setup.total(), 2_000);
    assert_eq!(setup.category(joined, 2_000), Some(categories[0]));

    let (_, oldest) = setup.correct(first.0, first.1, joined, None).unwrap();

    assert_eq!((setup.total(), setup.total_of(oldest)), (4_000, 2_000));
    assert_eq!(setup.category(oldest, 2_000), Some(categories[0]));
    assert_eq!(setup.category(joined, 2_000), Some(categories[1]));

    let (_, newest) = setup.correct(third.0, third.1, joined, None).unwrap();

    assert_eq!(setup.category(newest, 2_000), Some(categories[2]));
    assert_eq!(setup.category(joined, 2_000), Some(categories[1]));
}

/// The owner sets a category on the purchase of a file, and excludes the file while two sources report that purchase too. A correction takes away the one that has the category, and the owner undoes the exclusion: the purchase of the file still has it.
#[test]
fn a_purchase_of_an_excluded_file_keeps_its_category_when_the_other_source_leaves() {
    let (setup, second, wrong) = posted_again(&[2_000]);
    let food = add_spending_category(&setup.path, "Food");
    setup.import_into_any(setup.account, &[2_000]);
    setup.categorize(setup.counted(setup.account, 2_000)[0], food);
    let account = setup.account;
    setup.correct(second, AGAIN, wrong, Some(account)).unwrap();
    let excluded = setup.exclude(ImportId(1));

    let first = setup.connection;
    let (_, left) = setup.correct(first, FIRST_FEED, account, None).unwrap();

    assert_eq!(shown(&setup, left), [Some(food)]);
    setup
        .owner(Operation::Undo, move |journal| journal.owner_undo(excluded))
        .unwrap();
    assert_eq!(setup.total(), 4_000);
    assert_eq!(shown(&setup, account), [Some(food)]);
}

/// A purchase leaves the row of a file, which then gets Food. The owner excludes the file, so the row counts no more. The purchase comes back to it and shows the category set on it meanwhile, also after the undo of the exclusion.
#[test]
fn a_purchase_that_comes_back_to_the_row_of_an_excluded_file_shows_its_own_category() {
    let (setup, _, wrong) = posted_again(&[500]);
    let [food, rent] = ["Food", "Rent"].map(|name| add_spending_category(&setup.path, name));
    let (first, account) = (setup.connection, setup.account);
    setup.import_into_any(account, &[500]);
    let row = setup.counted(account, 500)[0];
    setup
        .correct(first, FIRST_FEED, account, Some(wrong))
        .unwrap();
    setup.categorize(row, food);
    setup.categorize(setup.counted(wrong, 500)[0], rent);
    let excluded = setup.exclude(ImportId(1));

    setup
        .correct(first, FIRST_FEED, wrong, Some(account))
        .unwrap();

    assert_eq!(setup.counted(account, 500), [row]);
    assert_eq!(setup.category_of(row), Some(rent));
    setup
        .owner(Operation::Undo, move |journal| journal.owner_undo(excluded))
        .unwrap();
    assert_eq!(setup.total(), 1_000);
    assert_eq!(shown(&setup, account), [Some(rent)]);
}

/// The owner sets one category on two purchases that are one. A file reports them too, so they keep it when the oldest purchase joins them with another category, and also when one of the two leaves.
#[test]
fn a_category_set_on_two_purchases_stays_with_the_one_that_does_not_leave() {
    let (setup, [first, second, third]) = connected_three_times();
    let joined = second.2;
    let [older, shared] = ["Food", "Rent"].map(|name| add_spending_category(&setup.path, name));
    setup.import_into_any(joined, &[2_000]);
    setup
        .correct(third.0, third.1, third.2, Some(joined))
        .unwrap();
    setup.categorize(setup.counted(joined, 2_000)[0], shared);
    setup.categorize(setup.counted(first.2, 2_000)[0], older);
    setup
        .correct(first.0, first.1, first.2, Some(joined))
        .unwrap();
    assert_eq!(setup.total(), 2_000);
    assert_eq!(setup.category(joined, 2_000), Some(shared));

    let (_, left) = setup.correct(second.0, second.1, joined, None).unwrap();

    assert_eq!((setup.total(), setup.total_of(left)), (4_000, 2_000));
    assert_eq!(setup.category(left, 2_000), Some(shared));
    assert_eq!(setup.category(joined, 2_000), Some(shared));

    let (_, oldest) = setup.correct(first.0, first.1, joined, None).unwrap();

    assert_eq!(setup.category(oldest, 2_000), Some(older));
    assert_eq!(setup.category(joined, 2_000), Some(shared));
}

/// The bank gives a purchase another identifier and then the first one again. The category set in between is the newest.
#[test]
fn a_purchase_with_its_first_identifier_again_has_the_category_set_last() {
    let (setup, second, wrong) = posted_again(&[500]);
    let [before, later] = ["Food", "Gifts"].map(|name| add_spending_category(&setup.path, name));
    setup.categorize(setup.counted(wrong, 500)[0], before);
    setup
        .correct(second, AGAIN, wrong, Some(setup.account))
        .unwrap();
    let renamed = vec![sent_by(AGAIN, "renamed", 500)];
    let changes = update(renamed, vec![], &["again-0"], "d2");
    setup.send(second, "item-2", changes, 3);
    setup.categorize(setup.counted(setup.account, 500)[0], later);
    let sent = bought(AGAIN, "again", &[500]);
    let changes = update(sent, vec![], &["renamed"], "d3");
    setup.send(second, "item-2", changes, 4);
    assert_eq!(setup.category(setup.account, 500), Some(later));

    let (_, new) = setup.correct(second, AGAIN, setup.account, None).unwrap();

    assert_eq!((setup.total(), setup.total_of(new)), (1_000, 500));
    assert_eq!(setup.category(new, 500), Some(later));
    assert_eq!(setup.category(setup.account, 500), Some(later));
}

/// The bank withdraws a purchase that a file reports too, and sends it again after its category changed.
#[test]
fn a_purchase_sent_again_takes_the_category_set_while_it_was_withdrawn() {
    let (setup, second, wrong) = posted_again(&[500]);
    let [before, meanwhile] =
        ["Food", "Gifts"].map(|name| add_spending_category(&setup.path, name));
    setup.import_into(wrong, &[500]);
    setup.categorize(setup.counted(wrong, 500)[0], before);
    setup.send(
        second,
        "item-2",
        update(vec![], vec![], &["again-0"], "d2"),
        3,
    );
    setup.categorize(setup.counted(wrong, 500)[0], meanwhile);
    let sent = bought(AGAIN, "again", &[500]);
    setup.send(second, "item-2", update(sent, vec![], &[], "d3"), 4);

    let (_, new) = setup.correct(second, AGAIN, wrong, None).unwrap();

    assert_eq!((setup.total_of(wrong), setup.total_of(new)), (500, 500));
    assert_eq!(setup.category(new, 500), Some(meanwhile));
    assert_eq!(setup.category(wrong, 500), Some(meanwhile));
}

/// Two purchases of different categories are one, so one category is not shown. Meanwhile that one is merged into another, the rule that set it gets another category, or what set it is undone.
#[test]
fn a_category_not_shown_follows_a_merge_a_changed_rule_and_an_undo() {
    for (by_rule, undone) in [(false, false), (true, false), (false, true), (true, true)] {
        for back in [false, true] {
            let (setup, second, wrong) = posted_again(&[2_000]);
            let [food, rent, later] = ["Food", "Rent", "Gifts"]
                .map(|name| CategoryId(add_spending_category(&setup.path, name)));
            let (_, key) = setup
                .owner(Operation::CreateKey, |journal| {
                    journal.create_key("claude", KeyKind::Full, &[1; 32])
                })
                .unwrap();
            setup.categorize(setup.counted(setup.account, 2_000)[0], rent.0);
            let purchase = setup.counted(wrong, 2_000)[0];
            let merchant = by_rule.then(|| BankText::new("SHOP".to_owned()));
            let (set, made) = setup
                .by(Actor::Agent(key), Operation::Classify, move |journal| {
                    journal.classify(purchase, food, merchant.as_ref())
                })
                .unwrap();
            setup
                .correct(second, AGAIN, wrong, Some(setup.account))
                .unwrap();
            assert_eq!(setup.category(setup.account, 2_000), Some(rent.0));

            if undone {
                setup
                    .by(Actor::Agent(key), Operation::Undo, move |journal| {
                        journal.undo(set.unwrap())
                    })
                    .unwrap();
            } else if let Classified::Rule { id } = made {
                setup
                    .by(Actor::Agent(key), Operation::Correct, move |journal| {
                        journal.correct_rule(id, food, later)
                    })
                    .unwrap();
            } else {
                let change = CategoryChange::Merge {
                    category: food,
                    into: later,
                };
                let (_, request) = setup
                    .by(
                        Actor::Agent(key),
                        Operation::EditCategories,
                        move |journal| journal.request_category(key, &change),
                    )
                    .unwrap();
                setup
                    .owner(Operation::ApproveCategoryRequest, move |journal| {
                        journal.approve_category_request(request, AnsweredBy::OwnerCommand)
                    })
                    .unwrap();
            }
            let (_, alone) = setup
                .correct(second, AGAIN, setup.account, back.then_some(wrong))
                .unwrap();

            let case = format!("by a rule: {by_rule}, undone: {undone}, back: {back}");
            let kept = (!undone).then_some(later.0);
            assert_eq!(setup.category(alone, 2_000), kept, "{case}");
            assert_eq!(setup.category(setup.account, 2_000), Some(rent.0), "{case}");
            assert_eq!(setup.total(), 4_000, "{case}");
        }
    }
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

/// One sync changes a purchase to an amount the first connection reported too, and reports a second purchase of that amount.
#[test]
fn a_purchase_the_bank_still_reports_joins_an_equal_one_before_a_new_purchase_does() {
    let (setup, second) = connected_again_beside_a_file(&[900]);
    let wrong = add_account(&setup.path, second, AGAIN);
    let category = add_spending_category(&setup.path, "Rent");
    setup.categorize(setup.counted(setup.account, 500)[0], category);
    let sent = vec![sent_by(AGAIN, "one", 900)];
    setup.send(second, "item-2", update(sent, vec![], &[], "d1"), 2);
    let sent = vec![sent_by(AGAIN, "another", 500)];
    let changed = vec![sent_by(AGAIN, "one", 500)];
    setup.send(second, "item-2", update(sent, changed, &[], "d2"), 3);

    setup
        .correct(second, AGAIN, wrong, Some(setup.account))
        .unwrap();
    assert_eq!((setup.total(), setup.total_of(wrong)), (1_900, 0));

    // The purchase that is left is the one that joined.
    let withdrawn = update(vec![], vec![], &["another"], "d3");
    setup.send(second, "item-2", withdrawn, 4);
    assert_eq!(setup.total(), 1_400);
    assert_eq!(setup.category(setup.account, 500), Some(category));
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

/// The live feed withdrew the purchase together with the older report of it, so nothing reported it. The correction parts the two, and the older report is there again.
#[test]
fn a_report_that_is_live_again_after_the_correction_has_its_category() {
    let (setup, second) = connected_again(&[500]);
    setup.continue_account(setup.account, second, AGAIN);
    let sent = bought(AGAIN, "again", &[500]);
    setup.send(second, "item-2", update(sent, vec![], &[], "d1"), 2);
    let own = add_spending_category(&setup.path, "Gifts");
    setup.categorize(setup.counted(setup.account, 500)[0], own);
    let renamed = update(bought(AGAIN, "renamed", &[500]), vec![], &["again-0"], "d2");
    setup.send(second, "item-2", renamed, 3);

    let first = (setup.connection, FIRST_FEED);
    let (_, new) = setup
        .correct(first.0, first.1, setup.account, None)
        .unwrap();

    assert_eq!((setup.total(), setup.total_of(new)), (1_000, 500));
    assert_eq!(setup.category(new, 500), Some(own));
    assert_eq!(setup.category(setup.account, 500), Some(own));
}

/// A category set on a purchase that the bank then withdrew follows the correction of its feed, or the correction of the feed that joins it, and shows when the bank sends the purchase again.
#[test]
fn a_withdrawn_purchase_keeps_its_category_through_a_correction() {
    for moves_withdrawn in [true, false] {
        let (setup, second, wrong) = posted_again(&[500]);
        let own = add_spending_category(&setup.path, "Gifts");
        let (first, again) = ((setup.connection, FIRST_FEED), (second, AGAIN));
        let (moved, from, to) = if moves_withdrawn {
            (again, wrong, setup.account)
        } else {
            (first, setup.account, wrong)
        };
        setup.categorize(setup.counted(from, 500)[0], own);
        let withdrawn = update(vec![], vec![], &["again-0"], "d2");
        setup.send(second, "item-2", withdrawn, 3);

        setup.correct(moved.0, moved.1, from, Some(to)).unwrap();

        assert_eq!(setup.total(), 0);
        let sent = bought(AGAIN, "again", &[500]);
        setup.send(second, "item-2", update(sent, vec![], &[], "d3"), 4);
        assert_eq!((setup.total(), setup.total_of(to)), (500, 500));
        assert_eq!(setup.category(to, 500), Some(own), "{moves_withdrawn}");
    }
}

/// Two purchases with different categories are one transaction, and the category it shows is taken back. The transaction has none then, as before that category was set, and the other purchase still has its own when the two part (ADR-0006 decision 14).
#[test]
fn the_undo_of_a_shown_category_leaves_the_other_purchase_its_own() {
    let (setup, _, wrong) = posted_again(&[500]);
    let [food, rent] =
        ["Food", "Rent"].map(|name| CategoryId(add_spending_category(&setup.path, name)));
    let (_, key) = setup
        .owner(Operation::CreateKey, |journal| {
            journal.create_key("claude", KeyKind::Full, &[1; 32])
        })
        .unwrap();
    let account = setup.account;
    let first = setup.connection;
    let shows = setup.counted(wrong, 500)[0];
    let (set, _) = setup
        .by(Actor::Agent(key), Operation::Classify, move |journal| {
            journal.classify(shows, food, None)
        })
        .unwrap();
    setup.categorize(setup.counted(account, 500)[0], rent.0);
    setup
        .correct(first, FIRST_FEED, account, Some(wrong))
        .unwrap();
    setup
        .correct(first, FIRST_FEED, wrong, Some(account))
        .unwrap();
    setup
        .correct(first, FIRST_FEED, account, Some(wrong))
        .unwrap();
    assert_eq!(shown(&setup, wrong), [Some(food.0)]);

    setup
        .by(Actor::Agent(key), Operation::Undo, move |journal| {
            journal.undo(set.unwrap())
        })
        .unwrap();
    assert_eq!(shown(&setup, wrong), [None]);
    setup
        .correct(first, FIRST_FEED, wrong, Some(account))
        .unwrap();

    assert_eq!(shown(&setup, account), [Some(rent.0)]);
    assert_eq!(shown(&setup, wrong), [None]);
}

/// Two purchases with different categories are one transaction, part, and are one again. It shows the category of the purchase that was there, which can be the other one than before, and each still has its own when they part.
#[test]
fn two_purchases_that_are_one_again_show_the_category_of_the_transaction_they_are_on() {
    let (setup, _, wrong) = posted_again(&[500]);
    let [food, rent] = ["Food", "Rent"].map(|name| add_spending_category(&setup.path, name));
    let account = setup.account;
    setup.categorize(setup.counted(account, 500)[0], rent);
    setup.categorize(setup.counted(wrong, 500)[0], food);
    let correct = |from, to| {
        let first = setup.connection;
        setup.correct(first, FIRST_FEED, from, Some(to)).unwrap();
        (shown(&setup, account), shown(&setup, wrong))
    };
    let parted = (vec![Some(rent)], vec![Some(food)]);

    assert_eq!(correct(account, wrong), (vec![], vec![Some(rent)]));
    assert_eq!(correct(wrong, account), parted);
    assert_eq!(correct(account, wrong), (vec![], vec![Some(food)]));
    assert_eq!(correct(wrong, account), parted);
}

/// The bank withdraws a purchase. An equal one with a category joins it and leaves again, and takes the category along. When the bank sends its purchase again, that one has none, as nothing was set on it. An undo of the category in between takes it from the purchase it was set on.
#[test]
fn a_purchase_sent_again_shows_no_category_that_another_one_took_along() {
    for (purchases, undone) in [(1, false), (1, true), (2, false), (2, true)] {
        let (setup, second, wrong) = posted_again(&vec![500; purchases]);
        let food = CategoryId(add_spending_category(&setup.path, "Food"));
        let (_, key) = setup
            .owner(Operation::CreateKey, |journal| {
                journal.create_key("claude", KeyKind::Full, &[1; 32])
            })
            .unwrap();
        let account = setup.account;
        let withdrawn = update(vec![], vec![], &["again-0"], "d2");
        setup.send(second, "item-2", withdrawn, 3);
        let chosen = setup.counted(account, 500)[0];
        let (set, _) = setup
            .by(Actor::Agent(key), Operation::Classify, move |journal| {
                journal.classify(chosen, food, None)
            })
            .unwrap();
        for (from, to) in [(account, wrong), (wrong, account)] {
            let first = setup.connection;
            setup.correct(first, FIRST_FEED, from, Some(to)).unwrap();
        }
        let mut categories = vec![None; purchases];
        categories[purchases - 1] = Some(food.0);
        assert_eq!(shown(&setup, account), categories, "{purchases}");

        if undone {
            setup
                .by(Actor::Agent(key), Operation::Undo, move |journal| {
                    journal.undo(set.unwrap())
                })
                .unwrap();
            categories = vec![None; purchases];
        }
        let sent = bought(AGAIN, "again", &[500]);
        setup.send(second, "item-2", update(sent, vec![], &[], "d3"), 4);

        let counted = [account, wrong].map(|account| setup.counted(account, 500).len());
        assert_eq!(counted, [purchases; 2]);
        let shows = [account, wrong].map(|account| shown(&setup, account));
        let expected = [categories, vec![None; purchases]];
        assert_eq!(shows, expected, "{purchases}, undone: {undone}");
    }
}

/// The bank withdraws a purchase. An equal one with Food joins it and leaves again, to a transaction that shows Rent. Food shows nowhere else, so it stays on the transaction it was set on, where an undo finds it, and the withdrawn purchase shows it when the bank sends it again there. Food also shows on its own purchase when a correction parts the other two. After an undo it shows on neither.
#[test]
fn a_category_that_shows_nowhere_else_stays_where_it_was_set_and_an_undo_finds_it() {
    for undone in [false, true] {
        let (setup, second, wrong) = posted_again(&[500]);
        let [food, rent] = ["Food", "Rent"].map(|name| add_spending_category(&setup.path, name));
        let (_, key) = setup
            .owner(Operation::CreateKey, |journal| {
                journal.create_key("claude", KeyKind::Full, &[1; 32])
            })
            .unwrap();
        let (first, account) = (setup.connection, setup.account);
        let chosen = setup.counted(account, 500)[0];
        let withdrawn = update(vec![], vec![], &["again-0"], "d2");
        setup.send(second, "item-2", withdrawn, 3);
        let (set, _) = setup
            .by(Actor::Agent(key), Operation::Classify, move |journal| {
                journal.classify(chosen, CategoryId(food), None)
            })
            .unwrap();
        setup
            .correct(first, FIRST_FEED, account, Some(wrong))
            .unwrap();
        setup.import_into_any(account, &[500]);
        setup.categorize(setup.counted(account, 500)[0], rent);
        setup
            .correct(first, FIRST_FEED, wrong, Some(account))
            .unwrap();
        assert_eq!(shown(&setup, account), [Some(rent)], "undone: {undone}");
        assert_eq!(setup.category_of(chosen), Some(food), "undone: {undone}");

        if undone {
            setup
                .by(Actor::Agent(key), Operation::Undo, move |journal| {
                    journal.undo(set.unwrap())
                })
                .unwrap();
        }
        let sent = bought(AGAIN, "again", &[500]);
        setup.send(second, "item-2", update(sent, vec![], &[], "d3"), 4);
        let own = (!undone).then_some(food);
        assert_eq!(shown(&setup, wrong), [own], "undone: {undone}");
        let (_, new) = setup.correct(first, FIRST_FEED, account, None).unwrap();

        assert_eq!(setup.total(), 1_500, "undone: {undone}");
        let shows = [account, wrong, new].map(|account| shown(&setup, account));
        assert_eq!(shows, [[Some(rent)], [own], [own]], "undone: {undone}");
    }
}

/// A correction joins a purchase with a category to one with none that a file reports too. The bank withdraws the first one while they are one transaction. Returns the category as well.
fn withdrawn_from_the_transaction_of_a_file() -> (Setup, ConnectionId, i64) {
    let (setup, second, wrong) = posted_again(&[500]);
    let category = add_spending_category(&setup.path, "Food");
    setup.import_into_any(setup.account, &[500]);
    setup.categorize(setup.counted(wrong, 500)[0], category);
    setup
        .correct(second, AGAIN, wrong, Some(setup.account))
        .unwrap();
    let withdrawn = update(vec![], vec![], &["again-0"], "d2");
    setup.send(second, "item-2", withdrawn, 3);
    assert_eq!(setup.category(setup.account, 500), Some(category));
    (setup, second, category)
}

/// While a correction says the syncs again, two purchases of one bank can be one transaction for a moment. A category that one of them has does not stay on the other.
#[test]
fn a_category_stays_on_no_transaction_that_a_purchase_only_passed() {
    let (setup, second, wrong) = posted_again(&[2_000]);
    let food = add_spending_category(&setup.path, "Food");
    setup.categorize(setup.counted(setup.account, 2_000)[0], food);
    let send = |added, removed: &[&str], cursor, time| {
        setup.send(
            second,
            "item-2",
            update(added, vec![], removed, cursor),
            time,
        );
    };
    send(vec![sent_by(AGAIN, "equal", 2_000)], &[], "d2", 3);
    send(vec![], &["again-0"], "d3", 4);
    send(vec![sent_by(AGAIN, "again-0", 2_000)], &[], "d4", 5);
    setup.import_into_any(wrong, &[2_000]);
    let correct = |from, to| {
        let first = setup.connection;
        setup.correct(first, FIRST_FEED, from, Some(to)).unwrap();
        (shown(&setup, setup.account), shown(&setup, wrong))
    };
    let before = (vec![Some(food)], vec![None, None]);
    assert_eq!((shown(&setup, setup.account), shown(&setup, wrong)), before);

    let corrected = correct(setup.account, wrong);

    assert_eq!(corrected, (vec![], vec![None, Some(food)]));
    assert_eq!(correct(wrong, setup.account), before);
}

/// The purchase that brought a category to a transaction gets another amount and leaves with it, so a file alone reports the transaction, which keeps the category. Another purchase that comes there and leaves again did not bring it, and does not take it away.
#[test]
fn a_category_stays_when_a_purchase_that_did_not_bring_it_leaves() {
    let (setup, second, wrong) = posted_again(&[2_000]);
    let account = setup.account;
    let food = add_spending_category(&setup.path, "Food");
    setup.categorize(setup.counted(wrong, 2_000)[0], food);
    setup.correct(second, AGAIN, wrong, Some(account)).unwrap();
    setup.import_into_any(account, &[2_000]);
    let changed = vec![sent_by(AGAIN, "again-0", 3_000)];
    setup.send(second, "item-2", update(vec![], changed, &[], "d2"), 3);
    setup.remove(second, 4);
    let third = add_connection(&setup.path, "item-3", "sentinel-access-token-3");
    let newest = add_account(&setup.path, third, THIRD);
    let sent = vec![sent_by(THIRD, "third", 2_000)];
    setup.send(third, "item-3", update(sent, vec![], &[], "e1"), 5);
    assert_eq!(shown(&setup, account), [Some(food), Some(food)]);

    setup.correct(third, THIRD, newest, Some(account)).unwrap();
    assert_eq!(
        (setup.total(), shown(&setup, account)),
        (5_000, vec![Some(food); 2])
    );
    let (_, left) = setup.correct(third, THIRD, account, None).unwrap();

    assert_eq!((setup.total(), shown(&setup, left)), (7_000, vec![None]));
    assert_eq!(shown(&setup, account), [Some(food), Some(food)]);
}

/// The bank never sends the withdrawn purchase again. The purchase of the file shows no category, as before the first correction, and the withdrawn one, which no total counts, keeps its own.
#[test]
fn a_category_leaves_the_transaction_of_a_file_with_the_withdrawn_purchase() {
    let (setup, second, category) = withdrawn_from_the_transaction_of_a_file();

    let (_, new) = setup.correct(second, AGAIN, setup.account, None).unwrap();

    assert_eq!((setup.total(), setup.total_of(new)), (500, 0));
    assert_eq!(setup.category(setup.account, 500), None);
    let rows = transactions(&setup.path);
    let kept: Vec<_> = rows.iter().filter(|row| row.account == new).collect();
    assert_eq!(kept.len(), 1);
    assert!(!kept[0].counted);
    assert_eq!(kept[0].category, Some(category));
}

/// The posted version of a purchase has another identifier and a transaction of its own. The category set while it was pending follows both through a correction and the way back.
#[test]
fn a_category_of_a_pending_purchase_follows_its_posted_version() {
    let (setup, second, wrong) = posted_again(&[500]);
    let category = add_spending_category(&setup.path, "Food");
    let waiting = Transaction {
        pending: true,
        ..sent_by(AGAIN, "waiting", 700)
    };
    setup.send(
        second,
        "item-2",
        update(vec![waiting], vec![], &[], "d2"),
        3,
    );
    let waiting = transactions(&setup.path).pop().unwrap().id;
    setup.categorize(waiting, category);
    let posting = Transaction {
        pending_transaction_id: Some("waiting".to_owned()),
        ..sent_by(AGAIN, "posting", 700)
    };
    let changes = update(vec![posting], vec![], &["waiting"], "d3");
    setup.send(second, "item-2", changes, 4);
    assert_eq!(setup.category(wrong, 700), Some(category));

    for (from, to) in [(wrong, setup.account), (setup.account, wrong)] {
        setup.correct(second, AGAIN, from, Some(to)).unwrap();

        assert_eq!(setup.total_of(from), if from == wrong { 0 } else { 500 });
        assert_eq!(setup.category(to, 700), Some(category));
    }
    assert_eq!((setup.total(), setup.total_of(wrong)), (1_700, 1_200));
}

/// The bank withdraws a purchase that the owner or a rule gave a category. An equal one with none joins it and leaves again. The withdrawn purchase keeps its category, and shows it when the bank sends it again.
#[test]
fn a_purchase_sent_again_still_shows_the_category_it_was_given() {
    for by_rule in [false, true] {
        let (setup, second, wrong) = posted_again(&[500]);
        let food = add_spending_category(&setup.path, "Food");
        let (first, account) = (setup.connection, setup.account);
        let given = setup.counted(wrong, 500)[0];
        let merchant = by_rule.then(|| BankText::new("SHOP".to_owned()));
        setup
            .owner(Operation::Classify, move |journal| {
                journal.classify(given, CategoryId(food), merchant.as_ref())
            })
            .unwrap();
        let withdrawn = update(vec![], vec![], &["again-0"], "d2");
        setup.send(second, "item-2", withdrawn, 3);

        for (from, to) in [(account, wrong), (wrong, account)] {
            setup.correct(first, FIRST_FEED, from, Some(to)).unwrap();
            assert_eq!(setup.category_of(given), Some(food), "{by_rule}");
        }
        let sent = bought(AGAIN, "again", &[500]);
        setup.send(second, "item-2", update(sent, vec![], &[], "d3"), 4);

        assert_eq!(setup.total(), 1_000, "by a rule: {by_rule}");
        assert_eq!(shown(&setup, wrong), [Some(food)], "{by_rule}");
        assert_eq!(shown(&setup, account), [None], "{by_rule}");
    }
}

/// The owner changes the category of a purchase while a correction has it in another account. The purchase comes back with the later one, alone or to its report by another connection, which still has the earlier one.
#[test]
fn a_purchase_comes_back_with_the_category_that_replaced_its_earlier_one() {
    for two_reports in [false, true] {
        let (setup, second) = connected_again(&[500]);
        let [food, rent] = ["Food", "Rent"].map(|name| add_spending_category(&setup.path, name));
        let account = setup.account;
        let (moved, away) = if two_reports {
            setup.continue_account(account, second, AGAIN);
            let sent = bought(AGAIN, "again", &[500]);
            setup.send(second, "item-2", update(sent, vec![], &[], "d1"), 2);
            ((second, AGAIN), None)
        } else {
            let other = add_account(&setup.path, second, AGAIN);
            ((setup.connection, FIRST_FEED), Some(other))
        };
        setup.categorize(setup.counted(account, 500)[0], food);

        let (_, away) = setup.correct(moved.0, moved.1, account, away).unwrap();
        assert_eq!(shown(&setup, away), [Some(food)], "{two_reports}");
        setup.categorize(setup.counted(away, 500)[0], rent);
        setup
            .correct(moved.0, moved.1, away, Some(account))
            .unwrap();

        assert_eq!(setup.total(), 500, "{two_reports}");
        assert_eq!(shown(&setup, account), [Some(rent)], "{two_reports}");
    }
}

/// Two connections report one purchase. The owner changes its category while a correction has the report of the older one in another account, and that report comes back with the earlier category. The later one shows after every further correction and its way back, also when the bank gave the purchase another identifier.
#[test]
fn a_correction_and_the_way_back_keep_the_category_that_replaced_an_earlier_one() {
    for renamed in [false, true] {
        let (setup, second) = connected_again(&[500]);
        let [food, rent] = ["Food", "Rent"].map(|name| add_spending_category(&setup.path, name));
        let account = setup.account;
        setup.continue_account(account, second, AGAIN);
        let sent = bought(AGAIN, "again", &[500]);
        setup.send(second, "item-2", update(sent, vec![], &[], "d1"), 2);
        setup.categorize(setup.counted(account, 500)[0], food);
        let first = (setup.connection, FIRST_FEED);
        let (_, away) = setup.correct(first.0, first.1, account, None).unwrap();
        if renamed {
            let sent = vec![sent_by(AGAIN, "renamed", 500)];
            let changes = update(sent, vec![], &["again-0"], "d2");
            setup.send(second, "item-2", changes, 3);
        }
        setup.categorize(setup.counted(account, 500)[0], rent);
        setup
            .correct(first.0, first.1, away, Some(account))
            .unwrap();
        assert_eq!(shown(&setup, account), [Some(rent)], "{renamed}");

        let (_, away) = setup.correct(second, AGAIN, account, None).unwrap();
        assert_eq!(shown(&setup, account), [Some(food)], "{renamed}");
        assert_eq!(shown(&setup, away), [Some(rent)], "{renamed}");
        setup.correct(second, AGAIN, away, Some(account)).unwrap();

        assert_eq!(setup.total(), 500, "{renamed}");
        assert_eq!(shown(&setup, account), [Some(rent)], "{renamed}");
    }
}

/// A correction gives a purchase back the category that a rule set on it, on a transaction that another purchase holds. That sets nothing on the other one.
#[test]
fn a_category_a_rule_set_comes_back_with_its_purchase_alone() {
    let (setup, second, wrong) = posted_again(&[500]);
    let food = CategoryId(add_spending_category(&setup.path, "Food"));
    let (_, key) = setup
        .owner(Operation::CreateKey, |journal| {
            journal.create_key("claude", KeyKind::Full, &[1; 32])
        })
        .unwrap();
    let account = setup.account;
    let purchase = setup.counted(account, 500)[0];
    let merchant = BankText::new("SHOP".to_owned());
    setup
        .by(Actor::Agent(key), Operation::Classify, move |journal| {
            journal.classify(purchase, food, Some(&merchant))
        })
        .unwrap();
    let (first, again) = ((setup.connection, FIRST_FEED), (second, AGAIN));
    for ((connection, feed), from, to) in [
        (again, wrong, account),
        (first, account, wrong),
        (first, wrong, account),
    ] {
        setup.correct(connection, feed, from, Some(to)).unwrap();
    }
    assert_eq!(shown(&setup, account), [Some(food.0)]);

    setup
        .correct(again.0, again.1, account, Some(wrong))
        .unwrap();

    assert_eq!(shown(&setup, account), [Some(food.0)]);
    assert_eq!(shown(&setup, wrong), [None]);
}

/// A purchase arrives on a transaction whose category was replaced before, and then the replacement is undone. It has the category before that one, like the purchase that was there.
#[test]
fn a_purchase_that_arrives_on_a_replaced_category_has_the_one_before_it_after_the_undo() {
    let (setup, second) = connected_again(&[500]);
    setup.continue_account(setup.account, second, AGAIN);
    let [food, rent] =
        ["Food", "Rent"].map(|name| CategoryId(add_spending_category(&setup.path, name)));
    let (_, key) = setup
        .owner(Operation::CreateKey, |journal| {
            journal.create_key("claude", KeyKind::Full, &[1; 32])
        })
        .unwrap();
    let agent = Actor::Agent(key);
    let purchase = setup.counted(setup.account, 500)[0];
    setup.categorize(purchase, food.0);
    let (replaced, _) = setup
        .by(agent, Operation::Correct, move |journal| {
            journal.correct_transaction(purchase, food, rent)
        })
        .unwrap();
    let sent = bought(AGAIN, "again", &[500]);
    setup.send(second, "item-2", update(sent, vec![], &[], "d1"), 2);
    setup
        .by(agent, Operation::Undo, move |journal| {
            journal.undo(replaced.unwrap())
        })
        .unwrap();
    assert_eq!(shown(&setup, setup.account), [Some(food.0)]);

    let (_, new) = setup.correct(second, AGAIN, setup.account, None).unwrap();

    assert_eq!(shown(&setup, new), [Some(food.0)]);
    assert_eq!(shown(&setup, setup.account), [Some(food.0)]);
}

/// The purchase that brought a category got another amount and left with it, so no purchase of the transaction has the category it goes on showing. One that a sync reports there has it from its arrival, and takes it along.
#[test]
fn a_purchase_that_arrives_on_a_category_no_other_one_there_has_takes_it_along() {
    let (setup, second, wrong) = posted_again(&[2_000]);
    let account = setup.account;
    let food = add_spending_category(&setup.path, "Food");
    setup.categorize(setup.counted(wrong, 2_000)[0], food);
    setup.correct(second, AGAIN, wrong, Some(account)).unwrap();
    setup.import_into_any(account, &[2_000]);
    let changed = vec![sent_by(AGAIN, "again-0", 3_000)];
    setup.send(second, "item-2", update(vec![], changed, &[], "d2"), 3);
    setup.remove(second, 4);
    let third = add_connection(&setup.path, "item-3", "sentinel-access-token-3");
    setup.continue_account(account, third, THIRD);
    let sent = vec![sent_by(THIRD, "third", 2_000)];
    setup.send(third, "item-3", update(sent, vec![], &[], "e1"), 5);
    let joined = (5_000, vec![Some(food); 2]);
    assert_eq!((setup.total(), shown(&setup, account)), joined);

    let (_, left) = setup.correct(third, THIRD, account, None).unwrap();

    assert_eq!(
        (setup.total(), shown(&setup, left)),
        (7_000, vec![Some(food)])
    );
    assert_eq!(shown(&setup, account), [None, Some(food)]);
    setup.correct(third, THIRD, left, Some(account)).unwrap();
    assert_eq!((setup.total(), shown(&setup, account)), joined);
}

/// The bank gives a purchase a new identifier, and its category is replaced while it has another amount. It has the new category when it moves, not the one of the identifier the bank withdrew.
#[test]
fn a_purchase_that_moves_has_its_category_and_not_that_of_the_identifier_it_replaced() {
    let (setup, second, wrong) = posted_again(&[500]);
    let account = setup.account;
    let [food, rent] =
        ["Food", "Rent"].map(|name| CategoryId(add_spending_category(&setup.path, name)));
    // A file holds the transaction of each account, so another amount is another transaction.
    setup.import_into_any(account, &[500]);
    setup.import_into_any(wrong, &[500]);
    setup.categorize(setup.counted(wrong, 500)[0], food.0);
    let renamed = bought(AGAIN, "renamed", &[500]);
    let renamed = update(renamed, vec![], &["again-0"], "d2");
    setup.send(second, "item-2", renamed, 3);
    let amount = |amount| {
        let changed = vec![sent_by(AGAIN, "renamed-0", amount)];
        update(vec![], changed, &[], &format!("d-{amount}"))
    };
    setup.send(second, "item-2", amount(700), 4);
    let purchase = setup.counted(wrong, 700)[0];
    setup
        .owner(Operation::Correct, move |journal| {
            journal.correct_transaction(purchase, food, rent)
        })
        .unwrap();
    setup.send(second, "item-2", amount(500), 5);

    setup.correct(second, AGAIN, wrong, Some(account)).unwrap();

    assert_eq!(
        (setup.total(), shown(&setup, account)),
        (1_000, vec![Some(rent.0)])
    );
}

/// The exclusion of a file moves a category to another copy, and its undo takes it back. A later correction gives that copy no category.
#[test]
fn a_category_the_undo_of_an_exclusion_took_back_does_not_return_with_a_correction() {
    let (setup, second, wrong) = posted_again(&[700, 700]);
    let account = setup.account;
    let food = add_spending_category(&setup.path, "Food");
    setup.import_into_any(account, &[700, 700]);
    setup.categorize(setup.counted(account, 700)[1], food);
    setup.correct(second, AGAIN, wrong, Some(account)).unwrap();
    setup
        .correct(setup.connection, FIRST_FEED, account, None)
        .unwrap();
    setup.import_into_any(account, &[700]);
    let withdrawn = update(vec![], vec![], &["again-0"], "d2");
    setup.send(second, "item-2", withdrawn, 3);
    let one = [None, Some(food)];
    assert_eq!(shown(&setup, account), one);
    let excluded = setup.exclude(ImportId(1));
    assert_eq!(shown(&setup, account), [Some(food)]);
    setup
        .owner(Operation::Undo, move |journal| journal.owner_undo(excluded))
        .unwrap();
    assert_eq!(shown(&setup, account), one);

    setup.correct(second, AGAIN, account, None).unwrap();

    assert_eq!(shown(&setup, account), one);
}

/// A category that was taken back is set again by the undo of that undo, and it moves with its purchase.
#[test]
fn a_category_that_was_taken_back_and_restored_moves_with_its_purchase() {
    let (setup, second, wrong) = posted_again(&[500]);
    let food = CategoryId(add_spending_category(&setup.path, "Food"));
    let (_, key) = setup
        .owner(Operation::CreateKey, |journal| {
            journal.create_key("claude", KeyKind::Full, &[1; 32])
        })
        .unwrap();
    let agent = Actor::Agent(key);
    let purchase = setup.counted(wrong, 500)[0];
    let (set, _) = setup
        .by(agent, Operation::Classify, move |journal| {
            journal.classify(purchase, food, None)
        })
        .unwrap();
    let mut last = set.unwrap();
    for shows in [None, Some(food.0)] {
        let (undo, _) = setup
            .by(agent, Operation::Undo, move |journal| journal.undo(last))
            .unwrap();
        last = undo.unwrap();
        assert_eq!(shown(&setup, wrong), [shows]);
    }

    let correct = setup.account;
    setup.correct(second, AGAIN, wrong, Some(correct)).unwrap();

    assert_eq!(shown(&setup, correct), [Some(food.0)]);
}

/// Two purchases with different categories are one transaction, and a correction parts them. The owner then sets another category on the one that stays. The transaction shows that one after the way back, and each has its own when they part again.
#[test]
fn a_transaction_shows_the_category_set_last_when_a_purchase_with_another_one_comes_back() {
    let (setup, second) = connected_again(&[500]);
    let account = setup.account;
    setup.continue_account(account, second, AGAIN);
    let sent = bought(AGAIN, "again", &[500]);
    setup.send(second, "item-2", update(sent, vec![], &[], "d1"), 2);
    let renamed = bought(AGAIN, "renamed", &[500]);
    let renamed = update(renamed, vec![], &["again-0"], "d2");
    setup.send(second, "item-2", renamed, 3);
    let [food, rent] = ["Food", "Rent"].map(|name| add_spending_category(&setup.path, name));
    setup.categorize(setup.counted(account, 500)[0], food);
    let (_, wrong) = setup.correct(second, AGAIN, account, None).unwrap();
    assert_eq!(shown(&setup, account), [Some(food)]);
    setup.categorize(setup.counted(account, 500)[0], rent);
    assert_eq!(setup.total(), 1_000);

    setup.correct(second, AGAIN, wrong, Some(account)).unwrap();
    assert_eq!(setup.total(), 500);
    assert_eq!(shown(&setup, account), [Some(rent)]);
    setup.correct(second, AGAIN, account, Some(wrong)).unwrap();

    assert_eq!(setup.total(), 1_000);
    assert_eq!(shown(&setup, account), [Some(rent)]);
    assert_eq!(shown(&setup, wrong), [Some(food)]);
}

/// Three purchases, of which the third has two categories, one set after the other. The bank withdrew a purchase that had been one with it, and that one took both along. Its transaction is now the second purchase, which has no category: it shows the last one, and when that is taken back the one before, which nobody set on it (the limit of ADR-0006 decision 14). The totals stay the same, and what was taken back is shown nowhere.
#[test]
fn a_purchase_beside_a_withdrawn_one_shows_the_older_category_of_that_one_after_an_undo() {
    let (setup, second, wrong) = posted_again(&[500]);
    let account = setup.account;
    let withdrawn = update(vec![], vec![], &["again-0"], "d2");
    setup.send(second, "item-2", withdrawn, 3);
    let another = update(bought(AGAIN, "second", &[500]), vec![], &[], "d3");
    setup.send(second, "item-2", another, 4);
    let [food, rent] =
        ["Food", "Rent"].map(|name| CategoryId(add_spending_category(&setup.path, name)));
    let first = setup.counted(account, 500)[0];
    setup.categorize(first, food.0);
    setup.correct(second, AGAIN, wrong, Some(account)).unwrap();
    let third = update(bought(AGAIN, "third", &[500]), vec![], &[], "d4");
    setup.send(second, "item-2", third, 5);
    assert_eq!(shown(&setup, account), [None, Some(food.0)]);
    let (_, key) = setup
        .owner(Operation::CreateKey, |journal| {
            journal.create_key("claude", KeyKind::Full, &[1; 32])
        })
        .unwrap();
    let (set, _) = setup
        .by(Actor::Agent(key), Operation::Correct, move |journal| {
            journal.correct_transaction(first, food, rent)
        })
        .unwrap();
    setup.correct(second, AGAIN, account, Some(wrong)).unwrap();
    assert_eq!(shown(&setup, account), [Some(rent.0)]);
    assert_eq!(shown(&setup, wrong), [Some(rent.0); 2]);
    assert_eq!(setup.total(), 1_500);

    setup
        .by(Actor::Agent(key), Operation::Undo, move |journal| {
            journal.undo(set.unwrap())
        })
        .unwrap();

    assert_eq!(shown(&setup, account), [Some(food.0)]);
    assert_eq!(shown(&setup, wrong), [Some(food.0); 2]);
    assert_eq!(setup.total(), 1_500);
}

/// Two equal purchases of 5.00 of one day in the right account, one of them also in a file, and both in a new account wrongly answered for the bank's second connection. The owner sets the categories `names` on the right ones, while the bank withdraws the first one of the second connection and sends it again. Then the account is corrected and corrected back. Answers the two right purchases and the categories set on them.
fn two_equal_purchases_and_one_row(
    names: [Option<&str>; 2],
) -> (Setup, [TransactionId; 2], [Option<i64>; 2]) {
    let setup = setup();
    let right = setup.account;
    let set = names.map(|name| Some(add_spending_category(&setup.path, name?)));
    setup.describe(right, "First Bank", "1111");
    let sent = bought(FIRST_FEED, "old", &[500, 500]);
    setup.apply(update(sent, vec![], &[], "c1"), 0);
    setup.import_into(right, &[500]);
    setup.remove(setup.connection, 1);
    let second = add_connection(&setup.path, "item-2", "sentinel-access-token-2");
    let wrong = add_account(&setup.path, second, AGAIN);
    let sent = bought(AGAIN, "again", &[500, 500]);
    setup.send(second, "item-2", update(sent, vec![], &[], "d1"), 2);
    let withdrawn = update(vec![], vec![], &["again-0"], "d2");
    setup.send(second, "item-2", withdrawn, 3);
    let purchases = <[_; 2]>::try_from(setup.counted(right, 500)).unwrap();
    for (purchase, category) in purchases.into_iter().zip(set) {
        if let Some(category) = category {
            setup.categorize(purchase, category);
        }
    }
    let sent = bought(AGAIN, "again", &[500]);
    setup.send(second, "item-2", update(sent, vec![], &[], "d3"), 4);
    assert_eq!(first_reports(&setup), set);

    let (_, corrected) = setup.correct(second, AGAIN, wrong, Some(right)).unwrap();
    assert_eq!(setup.total(), 1_000);
    setup
        .correct(second, AGAIN, corrected, Some(wrong))
        .unwrap();

    assert_eq!(shown(&setup, wrong), [None, None]);
    assert_eq!(
        [right, wrong].map(|account| setup.total_of(account)),
        [1_000; 2]
    );
    (setup, purchases, set)
}

/// The categories of the first two purchases that the first connection reported.
fn first_reports(setup: &Setup) -> [Option<i64>; 2] {
    let held = setup.holdings();
    ["old-0", "old-1"].map(|identifier| {
        let mut held = held.iter().filter(|(.., reported)| reported == identifier);
        held.next().unwrap().3
    })
}

/// Two equal purchases of one day cannot be told apart, so after a correction and the way back the row of a file can be one with the other of them. It brings the category along, so both show it (ADR-0006 decision 14). No total changes, each change has its journal entry with the category before it, and the owner can give the other purchase the right category.
#[test]
fn the_row_of_a_file_can_be_one_with_the_other_of_two_equal_purchases_after_the_change_back() {
    let (setup, purchases, set) = two_equal_purchases_and_one_row([Some("Food"), None]);
    let food = CategoryId(set[0].unwrap());
    assert_eq!(first_reports(&setup), [Some(food.0); 2]);

    let mut held = BTreeMap::new();
    for entry in entries(&setup.path) {
        if entry.field.as_deref() == Some("category") {
            let [old, new] = [entry.old, entry.new].map(|value| {
                let value = serde_json::from_str::<serde_json::Value>(&value?).unwrap();
                value["category"].as_i64()
            });
            assert_eq!(held.insert(entry.record.1, new).flatten(), old);
        }
    }
    assert_eq!(
        held,
        purchases.map(|purchase| (purchase.0, Some(food.0))).into()
    );

    let rent = CategoryId(add_spending_category(&setup.path, "Rent"));
    setup
        .owner(Operation::Correct, move |journal| {
            journal.correct_transaction(purchases[1], food, rent)
        })
        .unwrap();
    assert_eq!(shown(&setup, setup.account), [Some(food.0), Some(rent.0)]);
}

/// In the same history each of the two purchases has a category of its own and keeps it: the row of a file does not hold a category that its purchase took along against that of the purchase it is one with now.
#[test]
fn two_equal_purchases_keep_their_own_categories_beside_the_row_of_a_file() {
    let (setup, _, set) = two_equal_purchases_and_one_row([Some("Food"), Some("Rent")]);
    assert_eq!(first_reports(&setup), set);
}

/// Each of two accounts has one purchase of 5.00, also in a file, with its own category, and the bank's account of each belongs to the other one. While both purchases are on one transaction, only one category shows there. The one that leaves does not show its category where it goes, because the row of the other file has the first one: so the row it leaves keeps it, and no category is gone.
#[test]
fn the_row_of_a_file_keeps_a_category_that_the_purchase_that_left_shows_nowhere_else() {
    let setup = setup();
    let first = setup.account;
    let [food, rent] = ["Food", "Rent"].map(|name| add_spending_category(&setup.path, name));
    setup.describe(first, "First Bank", "1111");
    let sent = bought(FIRST_FEED, "old", &[500]);
    setup.apply(update(sent, vec![], &[], "c1"), 0);
    setup.import_into(first, &[500]);
    setup.categorize(setup.counted(first, 500)[0], food);
    setup.remove(setup.connection, 1);
    let connection = add_connection(&setup.path, "item-2", "sentinel-access-token-2");
    let second = add_account(&setup.path, connection, AGAIN);
    let sent = bought(AGAIN, "again", &[500]);
    setup.send(connection, "item-2", update(sent, vec![], &[], "d1"), 2);
    setup.import_into(second, &[500]);
    setup.categorize(setup.counted(second, 500)[0], rent);
    setup
        .correct(setup.connection, FIRST_FEED, first, Some(second))
        .unwrap();
    assert_eq!(shown(&setup, first), [Some(food)]);
    assert_eq!(shown(&setup, second), [Some(rent)]);

    setup
        .correct(connection, AGAIN, second, Some(first))
        .unwrap();

    assert_eq!(shown(&setup, first), [Some(food)]);
    assert_eq!(shown(&setup, second), [Some(rent)]);
    assert_eq!(
        [first, second].map(|account| setup.total_of(account)),
        [500; 2]
    );
}

/// Equal purchases of 5.00 of one day: `count` in the first account, each with a category of its own, reported by a connection that is removed; and as many in a second account, each also in a file, reported by the bank's second connection. Answers that connection and its account.
fn equal_purchases_beside_rows(count: usize) -> (Setup, ConnectionId, AccountId) {
    let setup = setup();
    let first = setup.account;
    setup.describe(first, "First Bank", "1111");
    let sent = bought(FIRST_FEED, "old", &vec![500; count]);
    setup.apply(update(sent, vec![], &[], "c1"), 0);
    for (place, purchase) in setup.counted(first, 500).into_iter().enumerate() {
        let own = add_spending_category(&setup.path, &format!("Own {place}"));
        setup.categorize(purchase, own);
    }
    setup.remove(setup.connection, 1);
    let connection = add_connection(&setup.path, "item-2", "sentinel-access-token-2");
    let second = add_account(&setup.path, connection, AGAIN);
    setup.import_into(second, &vec![500; count]);
    let sent = bought(AGAIN, "again", &vec![500; count]);
    setup.send(connection, "item-2", update(sent, vec![], &[], "d1"), 2);
    (setup, connection, second)
}

/// The bank withdraws the purchases of the second connection one by one, the first of `order` last, sends them again in one update, and withdraws those in `gone`. One change gives all of them Food. Then the first connection's account is corrected to the second one. Answers the account, Food, and the transaction of each purchase in `order` before and after the correction.
fn purchases_that_change_places(
    order: &[&str],
    gone: &[&str],
) -> (Setup, AccountId, i64, [Vec<i64>; 2]) {
    let (setup, connection, second) = equal_purchases_beside_rows(order.len());
    // The one withdrawn last has its place first (ADR-0006 decision 6).
    for name in order.iter().rev() {
        let withdrawn = update(vec![], vec![], &[name], name);
        setup.send(connection, "item-2", withdrawn, 3);
    }
    let sent = order.iter().map(|name| sent_by(AGAIN, name, 500)).collect();
    setup.send(connection, "item-2", update(sent, vec![], &[], "d3"), 4);
    setup.send(connection, "item-2", update(vec![], vec![], gone, "d4"), 5);
    let food = add_spending_category(&setup.path, "Food");
    let rows = setup.counted(second, 500);
    setup
        .owner(Operation::Classify, move |journal| {
            let setter = Setter::Batch(journal.batch);
            for row in rows {
                journal.set_category(row, CategoryId(food), setter, None)?;
            }
            Ok(())
        })
        .unwrap();
    let conn = setup.raw();
    let places = || {
        let place = |name: &&str| {
            let sql = "SELECT transaction_id FROM transaction_links WHERE source_identifier = ?1 ORDER BY id DESC LIMIT 1";
            conn.query_row(sql, [name], |row| row.get(0)).unwrap()
        };
        order.iter().map(place).collect()
    };
    let before = places();
    setup
        .correct(setup.connection, FIRST_FEED, setup.account, Some(second))
        .unwrap();
    let after = places();
    assert_eq!(setup.counted(second, 500).len(), order.len());
    (setup, second, food, [before, after])
}

/// A correction can make two equal purchases change places between the rows of a file, beside others that have a category of their own. Each of the two has the category that the row shows, so neither row gives it up for the other one.
#[test]
fn two_purchases_that_change_places_beside_the_rows_of_a_file_keep_their_category() {
    let (setup, account, food, [before, after]) =
        purchases_that_change_places(&["again-1", "again-0"], &[]);

    assert_eq!(after, [before[1], before[0]]);
    assert_eq!(shown(&setup, account), [Some(food); 2]);
}

/// The first purchase takes the place of the second one, and the second takes the place of a third. The row that the first one left shows its category where it is now, so that row keeps the category too, although the second one shows it at the third.
#[test]
fn purchases_that_move_up_beside_the_rows_of_a_file_keep_their_category() {
    let order = ["again-1", "again-2", "again-0"];
    let (setup, account, food, [before, after]) =
        purchases_that_change_places(&order, &["again-0"]);

    assert_eq!(after[..2], before[1..]);
    assert_eq!(shown(&setup, account), [Some(food); 3]);
}

/// A purchase that the bank withdrew takes its category along to an account where nothing is counted. So the row of the file that it leaves keeps the category, and the owner still sees it.
#[test]
fn the_row_of_a_file_keeps_a_category_that_only_a_withdrawn_purchase_took_along() {
    let (setup, connection, second) = equal_purchases_beside_rows(1);
    let food = add_spending_category(&setup.path, "Food");
    setup.categorize(setup.counted(second, 500)[0], food);
    setup
        .correct(setup.connection, FIRST_FEED, setup.account, Some(second))
        .unwrap();
    let withdrawn = update(vec![], vec![], &["again-0"], "d2");
    setup.send(connection, "item-2", withdrawn, 3);

    setup.correct(connection, AGAIN, second, None).unwrap();

    assert_eq!(shown(&setup, second), [Some(food)]);
    assert_eq!(setup.total(), 500);
}

/// The row of a file can keep its category although a purchase with another one came there. One correction moves three equal purchases of one day along the rows of a file. The first row keeps Food, because its purchase went to the second row, where another category showed until this correction. So the Rent of the purchase that came to the first row does not show (ADR-0006 decision 14). No total changes, and Rent shows again when the account is corrected back.
#[test]
fn the_row_of_a_file_can_keep_its_category_against_that_of_an_equal_purchase_that_came_there() {
    let setup = setup();
    let first = setup.account;
    let names = ["Food", "Fun", "Rent"];
    let [food, fun, rent] = names.map(|name| add_spending_category(&setup.path, name));
    setup.describe(first, "First Bank", "1111");
    let sent = bought(FIRST_FEED, "old", &[500; 3]);
    setup.apply(update(sent, vec![], &[], "c1"), 0);
    setup.categorize(setup.counted(first, 500)[2], rent);
    setup.remove(setup.connection, 1);
    let connection = add_connection(&setup.path, "item-2", "sentinel-access-token-2");
    let second = add_account(&setup.path, connection, AGAIN);
    setup.import_into(second, &[500; 3]);
    let sent = bought(AGAIN, "again", &[500; 3]);
    setup.send(connection, "item-2", update(sent, vec![], &[], "d1"), 2);
    let order = ["again-1", "again-2", "again-0"];
    // The one withdrawn last has its place first (ADR-0006 decision 6).
    for name in order.iter().rev() {
        let withdrawn = update(vec![], vec![], &[name], name);
        setup.send(connection, "item-2", withdrawn, 3);
    }
    let sent = order.map(|name| sent_by(AGAIN, name, 500)).into();
    setup.send(connection, "item-2", update(sent, vec![], &[], "d3"), 4);
    let rows = setup.counted(second, 500);
    setup.categorize(rows[0], food);
    setup.categorize(rows[1], fun);

    setup
        .correct(setup.connection, FIRST_FEED, first, Some(second))
        .unwrap();

    assert_eq!(shown(&setup, second), [food, food, fun].map(Some));
    assert_eq!(setup.total(), 1_500);

    setup
        .correct(setup.connection, FIRST_FEED, second, Some(first))
        .unwrap();

    assert_eq!(shown(&setup, first), [None, None, Some(rent)]);
    assert_eq!(
        [first, second].map(|account| setup.total_of(account)),
        [1_500; 2]
    );
}

/// One step of a random history: what the owner, the bank or a file does. Each choice counts within what is there at that time, and a step that finds nothing to act on does nothing.
#[derive(Clone, Debug)]
enum StoryStep {
    /// The agent gives a purchase one of three categories, also in place of another one.
    Classify(Index, usize),
    /// The agent gives every purchase one category with one call, or with a call for each when the story is `apart`. No step takes such a call back.
    ClassifyAll(usize),
    /// The agent takes one of its changes back.
    TakeBack(Index),
    /// The owner corrects a bank account to another account or to a new one, and back again at once when the last value says so.
    Correct(Index, Index, bool),
    /// The owner corrects the feed at this place to the account of the feed at the other place, or to a new one.
    Move(usize, Option<usize>),
    /// The owner corrects the feed at this place to the account that the last corrected feed left.
    Follow(usize),
    /// The owner corrects the last corrected bank account back, whatever came between.
    CorrectBack,
    /// The bank withdraws a purchase, or sends a withdrawn one again under its identifier.
    WithdrawOrSendAgain(Index),
    /// The bank sends a purchase of 5.00 under a new identifier, pending or posted.
    Buy(bool),
    /// The bank withdraws a purchase and sends it under a new identifier in one sync, posted.
    Rename(Index),
    /// The bank changes the amount of a purchase to one it never had.
    Change(Index),
    /// A file reports a purchase of the bank in some account.
    Import(Index, Index, RefusedStep),
    /// The owner excludes a file.
    Exclude(Index),
    /// The owner removes the bank and connects it a third time, and answers that its account continues one, or that it is new. The bank sends its purchases under new identifiers.
    ConnectAgain(Option<Index>),
}

fn story_step() -> impl Strategy<Value = StoryStep> {
    let index = any::<Index>;
    prop_oneof![
        10 => (index(), 0..3_usize).prop_map(|(row, category)| StoryStep::Classify(row, category)),
        3 => index().prop_map(StoryStep::TakeBack),
        7 => (index(), index(), any::<bool>()).prop_map(|(feed, to, back)| StoryStep::Correct(feed, to, back)),
        4 => Just(StoryStep::CorrectBack),
        3 => index().prop_map(StoryStep::WithdrawOrSendAgain),
        1 => any::<bool>().prop_map(StoryStep::Buy),
        2 => index().prop_map(StoryStep::Rename),
        1 => index().prop_map(StoryStep::Change),
        1 => prop::option::of(index()).prop_map(StoryStep::ConnectAgain),
    ]
}

/// An import: its place in the history, its account and its purchase. Then the exclusion of a file, when there is one: its place after the import, and the file.
type FileSteps = ((Index, Index, Index), Option<(Index, Index)>);

/// One or two files for [`with_files`].
fn files() -> impl Strategy<Value = Vec<FileSteps>> {
    let index = any::<Index>;
    let import = (index(), index(), index());
    prop::collection::vec((import, prop::option::of((index(), index()))), 1..=2)
}

/// The history with an import of each of the files, which the program refuses since issue #324, and with their exclusions.
fn with_files(
    mut steps: Vec<StoryStep>,
    files: Vec<FileSteps>,
    refused: RefusedStep,
) -> Vec<StoryStep> {
    for ((at, account, sent), excluded) in files {
        let at = at.index(steps.len() + 1);
        steps.insert(at, StoryStep::Import(account, sent, refused));
        if let Some((later, file)) = excluded {
            let later = at + 1 + later.index(steps.len() - at);
            steps.insert(later, StoryStep::Exclude(file));
        }
    }
    steps
}

/// Steps that set a category before a correction and another one before the way back, on random purchases. Other steps can come between.
fn choices_around_a_correction() -> impl Strategy<Value = Vec<StoryStep>> {
    let index = any::<Index>;
    let classify =
        || (index(), 0..3_usize).prop_map(|(row, category)| StoryStep::Classify(row, category));
    let others = || prop::collection::vec(story_step(), 0..2);
    let correct = (index(), index()).prop_map(|(feed, to)| StoryStep::Correct(feed, to, false));
    (
        (classify(), others(), correct),
        (classify(), others()),
        others(),
    )
        .prop_map(|((first, between, correct), (second, later), last)| {
            let mut steps = vec![first];
            steps.extend(between);
            steps.extend([correct, second]);
            steps.extend(later);
            steps.push(StoryStep::CorrectBack);
            steps.extend(last);
            steps
        })
}

/// One category for both copies of a purchase. Then the copies join on one transaction and part, one gets another category, and they join again. A category can be set and undone before that, and the copies can move between the two. A third bank account with its own category can be there in between, and other steps can come between.
fn one_category_for_all() -> impl Strategy<Value = Vec<StoryStep>> {
    let index = any::<Index>;
    let classify =
        || (index(), 0..3_usize).prop_map(|(row, category)| StoryStep::Classify(row, category));
    let taken_back = (
        classify(),
        prop::option::of(0..2_usize),
        index().prop_map(StoryStep::TakeBack),
    );
    (
        (0..3_usize, prop::option::of(classify())),
        prop::array::uniform3(0..2_usize),
        prop::option::of(taken_back),
        classify(),
        prop::option::weighted(0.3, (any::<Index>(), story_step())),
    )
        .prop_map(
            |((all, third), [joins, parts, returns], taken_back, set, other)| {
                let join = |place: usize| StoryStep::Move(place, Some(1 - place));
                let mut steps = vec![StoryStep::ClassifyAll(all)];
                if let Some(set) = third {
                    let beside = StoryStep::Move(2, Some(parts));
                    steps.extend([StoryStep::ConnectAgain(None), set, beside]);
                    steps.extend([
                        StoryStep::Move(parts, None),
                        StoryStep::Move(1 - parts, Some(2)),
                    ]);
                    steps.push(StoryStep::Move(2, None));
                } else {
                    steps.extend([join(joins), StoryStep::Move(parts, None)]);
                }
                if let Some((set, moves, back)) = taken_back {
                    steps.push(set);
                    if let Some(first) = moves {
                        steps.extend([StoryStep::Move(first, None), StoryStep::Follow(1 - first)]);
                    }
                    steps.push(back);
                }
                steps.extend([set, join(returns)]);
                if let Some((place, other)) = other {
                    steps.insert(1 + place.index(steps.len()), other);
                }
                steps
            },
        )
}

/// What reports a purchase: an identifier on a connection, or the row of a file, which has the connection 0 and the number of its link.
type Source = (i64, String);

/// A category and the batch that set it.
type Setting = (BatchId, CategoryId);

/// What each live source reports: the account, the amount and the day of the purchase, and the category it shows.
type Shown = BTreeMap<Source, ((AccountId, i64, String), Option<i64>)>;

/// A purchase as the live feed sent it last.
struct Sent {
    identifier: String,
    amount: i64,
    pending: bool,
    withdrawn: bool,
}

/// A random history with its own list of what the owner set, which reads nothing of the correction.
///
/// It leaves out what no correction decides. A duplicate mark has no command (ADR-0006 decision 9). The bank never sends an amount or an identifier a second time after another one: a purchase that a file or another connection holds then shows the category it had with that amount, with or without a correction (ADR-0006 decision 14).
struct Story {
    setup: Setup,
    agent: KeyId,
    categories: [CategoryId; 3],
    /// Each feed with the account it belongs to, the live one last.
    feeds: Vec<(ConnectionId, &'static str, AccountId)>,
    accounts: Vec<AccountId>,
    sent: Vec<Sent>,
    /// A number no identifier and no amount had before.
    next: i64,
    /// The files by their numbers, and whether the owner excluded each.
    files: Vec<bool>,
    /// What was set on each purchase and not taken back, by what reports the purchase, in its order.
    set: BTreeMap<Source, Vec<Setting>>,
    /// Whatever was set on a purchase that was on one transaction with this one at some time. A purchase never shows anything else (the limit of ADR-0006 decision 14).
    near: BTreeMap<Source, BTreeSet<Setting>>,
    /// Whatever was set on a purchase that was on this transaction at some time.
    rows: BTreeMap<i64, BTreeSet<Setting>>,
    /// Every category the agent set and did not take back.
    standing: Vec<Setting>,
    /// The corrections that were not taken back, as the place of the feed and the account it had.
    corrected: Vec<(usize, AccountId)>,
    /// The changes that were taken back.
    undone: BTreeSet<BatchId>,
    /// Whether a category for every purchase is set with a call for each.
    apart: bool,
    /// The calls that gave several purchases their category. Such a category does not say which of them it belongs to.
    shared: BTreeSet<BatchId>,
}

impl Story {
    /// The bank is connected for the second time and sends `purchases` equal ones again, for the account they were in or wrongly for a new one.
    fn new(purchases: usize, continued: bool) -> Self {
        let amounts = vec![500; purchases];
        let (setup, second, account) = if continued {
            let (setup, second) = connected_again(&amounts);
            setup.continue_account(setup.account, second, AGAIN);
            let sent = bought(AGAIN, "again", &amounts);
            setup.send(second, "item-2", update(sent, vec![], &[], "d1"), 2);
            let account = setup.account;
            (setup, second, account)
        } else {
            posted_again(&amounts)
        };
        let categories = ["Food", "Rent", "Gifts"]
            .map(|name| CategoryId(add_spending_category(&setup.path, name)));
        let (_, agent) = setup
            .owner(Operation::CreateKey, |journal| {
                journal.create_key("claude", KeyKind::Full, &[1; 32])
            })
            .unwrap();
        let sent = (0..purchases).map(|place| Sent {
            identifier: format!("again-{place}"),
            amount: 500,
            pending: false,
            withdrawn: false,
        });
        Self {
            agent,
            categories,
            feeds: vec![
                (setup.connection, FIRST_FEED, setup.account),
                (second, AGAIN, account),
            ],
            accounts: BTreeSet::from([setup.account, account])
                .into_iter()
                .collect(),
            sent: sent.collect(),
            next: 10,
            files: vec![],
            set: BTreeMap::new(),
            near: BTreeMap::new(),
            rows: BTreeMap::new(),
            standing: vec![],
            corrected: vec![],
            undone: BTreeSet::new(),
            apart: false,
            shared: BTreeSet::new(),
            setup,
        }
    }

    /// The transaction each source reports or reported last, and whether it still does.
    fn sources(&self) -> BTreeMap<Source, (i64, bool)> {
        let conn = self.setup.raw();
        let mut statement = conn
            .prepare(
                "SELECT ifnull(provider_connection_id, 0), ifnull(source_identifier, 'row-' || links.id), transaction_id,
                        removed_at IS NULL AND NOT ifnull(excluded, 0) AS live
                 FROM transaction_links AS links LEFT JOIN file_imports ON file_imports.id = file_import_id
                 ORDER BY live, links.id",
            )
            .unwrap();
        statement
            .query_map([], |row| {
                Ok(((row.get(0)?, row.get(1)?), (row.get(2)?, row.get(3)?)))
            })
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    /// The categories that the purchases have which a source reports on the transaction `id`.
    fn own(&self, id: i64) -> BTreeSet<CategoryId> {
        let sources = self.sources().into_iter();
        let there = sources.filter(|(_, at)| *at == (id, true));
        there
            .filter_map(|(source, _)| Some(self.set.get(&source)?.last()?.1))
            .collect()
    }

    /// The category that the transaction `id` shows, with what set it.
    fn showing(&self, id: i64) -> Option<Setting> {
        let rows = transactions(&self.setup.path);
        let row = rows.iter().find(|row| row.id.0 == id).unwrap();
        Some((row.category_set_by?, CategoryId(row.category?)))
    }

    /// What each source reports, with the category that its transaction shows.
    fn shown(&self) -> Shown {
        let rows = transactions(&self.setup.path);
        let sources = self.sources().into_iter().filter(|(_, (_, live))| *live);
        sources
            .map(|(source, (id, _))| {
                let row = rows.iter().find(|row| row.id.0 == id).unwrap();
                let facts = (row.account, row.amount, row.posted_date.clone());
                (source, (facts, row.category))
            })
            .collect()
    }

    /// The number and the total of the purchases of each account.
    fn totals(&self) -> BTreeMap<AccountId, (usize, i64)> {
        let mut totals = BTreeMap::<_, (usize, i64)>::new();
        let rows = transactions(&self.setup.path).into_iter();
        for row in rows.filter(|row| row.counted) {
            let total = totals.entry(row.account).or_default();
            *total = (total.0 + 1, total.1 + row.amount);
        }
        totals
    }

    /// Notes what each source that was not there `before` has, or that is there again on another transaction. One that is `renamed` has what the old one had, also nothing; one that was pending until then, on a transaction of its own, only where that transaction shows nothing else. Another one of the bank has what its transaction shows: the purchase was there before under another identifier, or it is one with a purchase that has the category (ADR-0006 decision 14). A row of a file has nothing of its own.
    fn learn(
        &mut self,
        before: &BTreeMap<Source, (i64, bool)>,
        renamed: Option<&Source>,
        pending: bool,
    ) {
        for (source, (transaction, live)) in self.sources() {
            let known = before.get(&source);
            if known.is_some_and(|(left, lived)| *lived || !live || *left == transaction) {
                continue;
            }
            let there = || before.iter().filter(|(_, at)| at.0 == transaction);
            let brought = self.showing(transaction).and_then(|shown| {
                let mut own = there().filter_map(|(old, _)| self.set.get(old));
                let own = own.find(|set| set.last() == Some(&shown)).cloned();
                let stayed = |rows: &BTreeSet<Setting>| rows.contains(&shown);
                own.or_else(|| {
                    self.rows
                        .get(&transaction)
                        .is_some_and(stayed)
                        .then(|| vec![shown])
                })
            });
            let old = renamed.filter(|old| {
                there().any(|(there, _)| there == *old) || pending && brought.is_none()
            });
            let set = if let Some(old) = old {
                let near = self.near.get(old).cloned().unwrap_or_default();
                self.near.insert(source.clone(), near);
                self.set.get(old).cloned()
            } else {
                brought.filter(|_| source.0 != 0)
            };
            self.set.insert(source, set.unwrap_or_default());
        }
    }

    /// Applies one sync of the live feed.
    fn sync(&mut self, sent: Vec<Transaction>, changed: Vec<Transaction>, withdrawn: &[&str]) {
        let (connection, ..) = self.feeds[self.feeds.len() - 1];
        let before = self.sources();
        self.next += 1;
        let pending = sent
            .iter()
            .any(|sent| sent.pending_transaction_id.is_some());
        let changes = update(sent, changed, withdrawn, &format!("s{}", self.next));
        let item = format!("item-{}", self.feeds.len());
        self.setup.send(connection, &item, changes, self.next);
        let renamed = withdrawn
            .first()
            .map(|old| (connection.0, (*old).to_owned()));
        self.learn(&before, renamed.as_ref(), pending);
    }

    /// A purchase as the live feed sends it.
    fn purchase(&self, sent: &Sent) -> Transaction {
        let (_, feed, _) = self.feeds[self.feeds.len() - 1];
        Transaction {
            pending: sent.pending,
            ..sent_by(feed, &sent.identifier, sent.amount)
        }
    }

    /// Takes the steps one after the other and checks after each.
    fn play(&mut self, steps: &[StoryStep]) -> Result<(), TestCaseError> {
        for step in steps {
            let shown = self.shown();
            self.take(step)?;
            if !matches!(step, StoryStep::TakeBack(_)) {
                self.keeps(&shown, &BTreeMap::new())?;
            }
            self.check()?;
        }
        Ok(())
    }

    /// Takes the step.
    fn take(&mut self, step: &StoryStep) -> Result<(), TestCaseError> {
        self.next += 1;
        let fresh = format!("new-{}", self.next);
        match step {
            StoryStep::Classify(row, category) => {
                let sources = self.sources();
                let live: BTreeSet<i64> = sources
                    .values()
                    .filter(|(_, live)| *live)
                    .map(|(id, _)| *id)
                    .collect();
                let live: Vec<i64> = live.into_iter().collect();
                if live.is_empty() {
                    return Ok(());
                }
                let transaction = *row.get(&live);
                let category = self.categories[*category];
                let agent = Actor::Agent(self.agent);
                let row = TransactionId(transaction);
                let batch = if let Some((_, held)) = self.showing(transaction) {
                    let change = self.setup.by(agent, Operation::Correct, move |journal| {
                        journal.correct_transaction(row, held, category)
                    });
                    change.unwrap().0
                } else {
                    let change = self.setup.by(agent, Operation::Classify, move |journal| {
                        journal.classify(row, category, None)
                    });
                    change.unwrap().0
                };
                let Some(batch) = batch else {
                    return Ok(());
                };
                self.standing.push((batch, category));
                for (source, _) in sources.into_iter().filter(|(_, at)| at.0 == transaction) {
                    self.set.entry(source).or_default().push((batch, category));
                }
            }
            StoryStep::ClassifyAll(category) => self.classify_all(self.categories[*category]),
            StoryStep::TakeBack(change) => self.take_back(*change),
            StoryStep::Correct(feed, to, back) => {
                let place = feed.index(self.feeds.len());
                let (.., from) = self.feeds[place];
                let others = self.accounts.iter().copied().filter(|to| *to != from);
                let others: Vec<_> = others.collect();
                let to = others.get(to.index(others.len() + 1)).copied();
                if self.correct(place, to, *back)? && !back {
                    self.corrected.push((place, from));
                }
            }
            StoryStep::Move(place, beside) => {
                let (.., from) = self.feeds[*place];
                let to = beside.map(|beside| self.feeds[beside].2);
                if to != Some(from) && self.correct(*place, to, false)? {
                    self.corrected.push((*place, from));
                }
            }
            StoryStep::Follow(place) => {
                let (.., from) = self.feeds[*place];
                if let Some((_, left)) = self.corrected.last().copied()
                    && left != from
                    && self.correct(*place, Some(left), false)?
                {
                    self.corrected.push((*place, from));
                }
            }
            StoryStep::CorrectBack => {
                if let Some((place, from)) = self.corrected.pop() {
                    self.correct(place, Some(from), false)?;
                }
            }
            StoryStep::WithdrawOrSendAgain(purchase) => {
                let place = purchase.index(self.sent.len());
                let sent = &mut self.sent[place];
                sent.withdrawn = !sent.withdrawn;
                let sent = &self.sent[place];
                if sent.withdrawn {
                    let identifier = sent.identifier.clone();
                    self.sync(vec![], vec![], &[&identifier]);
                } else {
                    self.sync(vec![self.purchase(sent)], vec![], &[]);
                }
            }
            StoryStep::Buy(pending) => {
                let sent = Sent {
                    identifier: fresh,
                    amount: 500,
                    pending: *pending,
                    withdrawn: false,
                };
                self.sync(vec![self.purchase(&sent)], vec![], &[]);
                self.sent.push(sent);
            }
            StoryStep::Rename(purchase) => {
                let place = purchase.index(self.sent.len());
                if self.sent[place].withdrawn {
                    return Ok(());
                }
                let old = std::mem::replace(&mut self.sent[place].identifier, fresh);
                let pending = std::mem::replace(&mut self.sent[place].pending, false);
                let sent = Transaction {
                    pending_transaction_id: pending.then(|| old.clone()),
                    ..self.purchase(&self.sent[place])
                };
                self.sync(vec![sent], vec![], &[&old]);
            }
            StoryStep::Change(purchase) => {
                let place = purchase.index(self.sent.len());
                if self.sent[place].withdrawn {
                    return Ok(());
                }
                self.sent[place].amount = 500 + self.next;
                self.sync(vec![], vec![self.purchase(&self.sent[place])], &[]);
            }
            StoryStep::Import(account, sent, _) => {
                let before = self.sources();
                self.setup
                    .import_into_any(*account.get(&self.accounts), &[sent.get(&self.sent).amount]);
                self.files.push(false);
                self.learn(&before, None, false);
            }
            StoryStep::Exclude(file) => {
                if self.files.is_empty() {
                    return Ok(());
                }
                let place = file.index(self.files.len());
                if !std::mem::replace(&mut self.files[place], true) {
                    let before = self.sources();
                    self.setup
                        .exclude(ImportId(i64::try_from(place).unwrap() + 1));
                    self.learn(&before, None, false);
                }
            }
            StoryStep::ConnectAgain(continued) => {
                if self.feeds.len() == 3 {
                    return Ok(());
                }
                let before = self.sources();
                self.setup.remove(self.feeds[1].0, self.next);
                self.learn(&before, None, false);
                let third = add_connection(&self.setup.path, "item-3", "sentinel-access-token-3");
                let account = if let Some(account) = continued {
                    let account = *account.get(&self.accounts);
                    self.setup.continue_account(account, third, THIRD);
                    account
                } else {
                    let account = add_account(&self.setup.path, third, THIRD);
                    self.accounts.push(account);
                    account
                };
                self.feeds.push((third, THIRD, account));
                self.sent.retain(|sent| !sent.withdrawn);
                for (place, sent) in self.sent.iter_mut().enumerate() {
                    sent.identifier = format!("third-{place}");
                }
                if self.sent.is_empty() {
                    self.sent.push(Sent {
                        identifier: fresh,
                        amount: 500,
                        pending: false,
                        withdrawn: false,
                    });
                }
                let sent = self.sent.iter().map(|sent| self.purchase(sent)).collect();
                self.sync(sent, vec![], &[]);
            }
        }
        Ok(())
    }

    /// Gives every purchase that a source reports the category.
    fn classify_all(&mut self, category: CategoryId) {
        let sources = self.sources();
        let live = sources.values().filter(|(_, live)| *live);
        let live: BTreeSet<i64> = live.map(|(id, _)| *id).collect();
        let shown = live.into_iter().map(|id| (id, self.showing(id)));
        let mut rows: Vec<_> = shown
            .map(|(id, shown)| (id, shown.map(|shown| shown.1)))
            .collect();
        rows.retain(|(_, held)| *held != Some(category));
        let calls = if self.apart { 1 } else { rows.len().max(1) };
        for call in rows.chunks(calls) {
            let rows = call.to_vec();
            let change = self.setup.by(
                Actor::Agent(self.agent),
                Operation::Correct,
                move |journal| {
                    for (id, held) in rows {
                        let row = TransactionId(id);
                        if let Some(held) = held {
                            journal.correct_transaction(row, held, category)?;
                        } else {
                            journal.classify(row, category, None)?;
                        }
                    }
                    Ok(())
                },
            );
            let batch = change.unwrap().0.unwrap();
            if call.len() > 1 {
                self.shared.insert(batch);
            }
            for (source, (id, _)) in &sources {
                if call.iter().any(|(row, _)| row == id) {
                    self.set
                        .entry(source.clone())
                        .or_default()
                        .push((batch, category));
                }
            }
        }
    }

    /// Undoes a change of a category. When no transaction shows it, the undo changes nothing, and the category stays set.
    fn take_back(&mut self, change: Index) {
        if self.standing.is_empty() {
            return;
        }
        let (batch, _) = *change.get(&self.standing);
        let (undo, _) = self
            .setup
            .by(Actor::Agent(self.agent), Operation::Undo, move |journal| {
                journal.undo(batch)
            })
            .unwrap();
        if undo.is_none() {
            return;
        }
        self.undone.insert(batch);
        for set in self.set.values_mut().chain([&mut self.standing]) {
            set.retain(|(made, _)| *made != batch);
        }
    }

    /// Corrects the account of the feed at `place`, and back again when `back` says so. Returns whether the engine accepted it.
    fn correct(
        &mut self,
        place: usize,
        to: Option<AccountId>,
        back: bool,
    ) -> Result<bool, TestCaseError> {
        let (connection, name, from) = self.feeds[place];
        let (sources, shown, totals) = (self.sources(), self.shown(), self.totals());
        // Where a purchase has a category that its transaction does not show, the way back can show it (the limit of ADR-0006 decision 14).
        let mut hiding = shown.clone();
        hiding.retain(|source, (_, shown)| {
            let own = self.own(sources[source].0);
            own.iter().any(|own| Some(own.0) != *shown)
        });
        let Ok((batch, account)) = self.setup.correct(connection, name, from, to) else {
            return Ok(false);
        };
        self.keeps(&shown, &sources)?;
        if let Some(batch) = batch.filter(|_| self.sources() == sources) {
            let changed: i64 = self
                .setup
                .raw()
                .query_row(
                    "SELECT count(*) FROM journal_entries WHERE batch_id = ?1 AND field = 'category'",
                    [batch.0],
                    |row| row.get(0),
                )
                .unwrap();
            prop_assert_eq!(
                changed,
                0,
                "a correction that moves nothing changes a category"
            );
        }
        if !self.accounts.contains(&account) {
            self.accounts.push(account);
        }
        if back {
            self.check()?;
            let away = (self.shown(), self.sources());
            self.setup
                .correct(connection, name, account, Some(from))
                .unwrap();
            self.keeps(&away.0, &away.1)?;
            self.comes_back(&sources, &shown, &hiding)?;
            prop_assert_eq!(self.totals(), totals, "the way back changes a total");
        } else {
            self.feeds[place].2 = account;
        }
        Ok(true)
    }

    /// Checks that a correction and its immediate way back change nothing: each source reports a purchase of the same account, amount and day, which shows the same category. `before` and `shown` hold what was there before the correction, and `hiding` the sources whose category can change.
    ///
    /// Two equal purchases of one day cannot be told apart, so a source can be on one transaction with another one of them than before (ADR-0006 decision 14). Such a purchase can show a category that a source now on its transaction had before the correction, and no category is gone.
    ///
    /// For the same reason another one of two equal purchases of a connection can be the one it reports afterwards. The one that is withdrawn then takes its own category along, and the purchase that is left shows none: a known fault (#447), which is accepted only in a history with a file, because nobody can import one today (#324).
    ///
    /// A category can end on a purchase when it was set on no purchase of its transaction: it showed that of another one, which was one transaction with it at some time (the limit of ADR-0006 decision 14). The purchase it was set on still has it then, or was withdrawn.
    ///
    /// A category can appear on a purchase that never had one of its own. The withdrawn report of another connection was on another transaction, although it is the same purchase, and the way back brings it here with the category that was set on it. That is the open fault #584: the category was missing before the correction. Nothing on the transaction was given another one later.
    fn comes_back(
        &self,
        before: &BTreeMap<Source, (i64, bool)>,
        shown: &Shown,
        hiding: &Shown,
    ) -> Result<(), TestCaseError> {
        let (sources, mut back) = (self.sources(), self.shown());
        let mut at = sources.clone();
        let mut swapped = BTreeSet::new();
        for (gone, (facts, _)) in shown.iter().filter(|(source, _)| !sources[*source].1) {
            let mut equal = back.iter().filter(|(came, (now, _))| {
                came.0 == gone.0 && !shown.contains_key(*came) && now == facts
            });
            if let Some(came) = equal.next().map(|(came, _)| came.clone())
                && let Some(there) = back.remove(&came)
            {
                back.insert(gone.clone(), there);
                at.insert(gone.clone(), sources[&came]);
                swapped.insert(gone.clone());
            }
        }
        let beside = |sources: &BTreeMap<Source, (i64, bool)>, at: (i64, bool)| {
            let there = sources.iter().filter(|(_, other)| **other == at);
            there
                .map(|(other, _)| other.clone())
                .collect::<BTreeSet<_>>()
        };
        let mut now = back.clone();
        for (source, (_, shows)) in &mut now {
            let Some((_, showed)) = shown.get(source) else {
                continue;
            };
            let (was, is) = (before[source], at[source]);
            let took_its_own = |(other, left): (&Source, &(i64, bool))| {
                let there = sources[other].0;
                let own = self.set.get(other).and_then(|set| set.last());
                left.0 == was.0
                    && own.is_some_and(|own| Some(own.1.0) == *showed)
                    && own.copied() == self.showing(there)
            };
            if !self.files.is_empty()
                && shows.is_none()
                && !self.own(is.0).iter().any(|own| Some(own.0) == *showed)
                && before.iter().any(took_its_own)
            {
                *shows = *showed;
                continue;
            }
            prop_assert!(
                shows == showed || !self.files.is_empty() || !swapped.contains(source),
                "{:?} showed {:?}, and the equal purchase in its place shows {:?}",
                source,
                showed,
                shows
            );
            let set_there = |(other, at): (&Source, &(i64, bool))| {
                let mut sets = self.set.get(other).into_iter().flatten();
                at.0 == is.0 && sets.any(|set| Some(set.1.0) == *showed)
            };
            let lent = |(other, (there, live)): (&Source, &(i64, bool))| {
                let own = self.set.get(other).and_then(|set| set.last());
                let together = |own| self.near.get(source).is_some_and(|near| near.contains(own));
                own.is_some_and(|own| Some(own.1.0) == *showed && together(own))
                    && (!live || own.copied() == self.showing(*there))
            };
            if shows.is_none()
                && !swapped.contains(source)
                && !sources.iter().any(set_there)
                && sources.iter().any(lent)
            {
                *shows = *showed;
                continue;
            }
            let missed = |set: Setting| {
                let brings = |(other, now): (&Source, &(i64, bool))| {
                    let own = self.set.get(other).and_then(|set| set.last());
                    let elsewhere =
                        |left: &(i64, bool)| !left.1 && left.0 != was.0 && left.0 != is.0;
                    now.0 == is.0
                        && ![0, source.0].contains(&other.0)
                        && own == Some(&set)
                        && before.get(other).is_some_and(elsewhere)
                };
                let mut there = sources.iter().filter(|(_, now)| now.0 == is.0);
                self.set.get(source).is_none_or(Vec::is_empty)
                    && sources.iter().any(brings)
                    && there.all(|(other, _)| {
                        let sets = self.set.get(other).into_iter().flatten();
                        sets.map(|other| other.0).max() <= Some(set.0)
                    })
            };
            if showed.is_none() && self.showing(is.0).is_some_and(missed) {
                *shows = *showed;
                continue;
            }
            let others = beside(&sources, is);
            if others != beside(before, was) {
                let brought = others
                    .iter()
                    .any(|other| shown.get(other).is_some_and(|(_, showed)| showed == shows))
                    || shows.is_some_and(|shows| self.own(is.0).contains(&CategoryId(shows)));
                prop_assert!(
                    shows.is_none() || shows == showed || brought,
                    "{:?} shows {:?}, which nothing there had before the correction",
                    source,
                    shows
                );
                prop_assert!(
                    showed.is_none()
                        || hiding.contains_key(source)
                        || back.values().any(|(_, shows)| shows == showed),
                    "the category {:?} of {:?} is gone",
                    showed,
                    source
                );
            } else if !hiding.contains_key(source) {
                continue;
            }
            *shows = *showed;
        }
        prop_assert_eq!(&now, shown, "the way back changes something");
        Ok(())
    }

    /// Checks that a step that is no undo loses no category: a purchase that has one shows one, when it showed one before, as in `shown`, or when a correction moved a purchase to or from its transaction. A purchase that a correction moved shows no category of its own that a later one replaced; it also shows no category of a withdrawn purchase there when a live one has its own, unless the withdrawn one had that own category before or is the purchase of an excluded file, whose row keeps its category. A category of a shared call can be that of another purchase and is not checked. `before` holds the transactions before a correction, and nothing for another step. Only an undo leaves a transaction without a category although a purchase there has one (ADR-0003 decision 5).
    fn keeps(
        &self,
        shown: &Shown,
        before: &BTreeMap<Source, (i64, bool)>,
    ) -> Result<(), TestCaseError> {
        let now = self.sources();
        let left = now.iter().filter_map(|(source, (id, _))| {
            let (left, _) = before.get(source)?;
            (left != id).then_some([*left, *id])
        });
        let moved: BTreeSet<i64> = left.flatten().collect();
        for id in &moved {
            let own = |lives: bool| {
                let there = now.iter().filter(move |(_, at)| **at == (*id, lives));
                there.filter_map(|(source, _)| self.set.get(source))
            };
            let Some(shows) = self
                .showing(*id)
                .filter(|shows| !self.shared.contains(&shows.0))
            else {
                continue;
            };
            // One purchase shows the category set last, also when the report it was set on has ended.
            let later = |withdrawn: &Vec<Setting>| {
                let mut sets = withdrawn
                    .iter()
                    .skip_while(|set| !own(true).any(|own| own.last() == Some(*set)));
                sets.any(|set| *set == shows)
            };
            // The row of a file keeps its category, also while the file is excluded.
            let of_a_file = now.iter().any(|(source, at)| {
                let own = self.set.get(source);
                source.0 == 0 && at.0 == *id && own.and_then(|own| own.last()) == Some(&shows)
            });
            prop_assert!(
                !own(false).any(|own| own.contains(&shows))
                    || own(true).all(|own| own.is_empty())
                    || own(true).any(|own| own.contains(&shows))
                    || own(false).any(later)
                    || of_a_file,
                "transaction {} shows {:?} of a withdrawn purchase, and a live one there has its own",
                id,
                shows
            );
        }
        for (source, (id, live)) in &now {
            let showed = shown.get(source).is_some_and(|(_, shown)| shown.is_some());
            let has = self.set.get(source).is_some_and(|set| !set.is_empty());
            prop_assert!(
                !live || !has || !showed && !moved.contains(id) || self.showing(*id).is_some(),
                "the purchase {:?} on transaction {} loses its category",
                source,
                id
            );
            if let Some(own) = self.set.get(source)
                && before.get(source).is_some_and(|(left, _)| left != id)
                && let Some(shows) = self.showing(*id)
                && !self.shared.contains(&shows.0)
            {
                prop_assert!(
                    !live || !own.contains(&shows) || own.last() == Some(&shows),
                    "the purchase {:?} on transaction {} shows {:?}, an earlier one of {:?}",
                    source,
                    id,
                    shows,
                    own
                );
            }
        }
        Ok(())
    }

    /// Checks that exactly the files the owner excluded are excluded, that exactly the changes that were taken back are marked so, and that no transaction shows a category that was taken back or one from anywhere else: what a transaction shows was set on a purchase that was on one transaction with a purchase there at some time (the limit of ADR-0006 decision 14).
    fn check(&mut self) -> Result<(), TestCaseError> {
        let sources = self.sources();
        for row in transactions(&self.setup.path) {
            let id = row.id.0;
            let there = || sources.iter().filter(|(_, at)| at.0 == id).map(|at| at.0);
            let mut near = self.rows.remove(&id).unwrap_or_default();
            for source in there() {
                near.extend(self.set.get(source).into_iter().flatten());
                near.extend(self.near.get(source).into_iter().flatten());
            }
            if let Some(shown) = self.showing(id) {
                prop_assert!(
                    !self.undone.contains(&shown.0),
                    "transaction {} shows {:?}, which was taken back",
                    id,
                    shown
                );
                prop_assert!(
                    near.contains(&shown),
                    "transaction {} shows {:?}, which is not one of {:?}",
                    id,
                    shown,
                    near
                );
            }
            for source in there() {
                self.near.insert(source.clone(), near.clone());
            }
            self.rows.insert(id, near);
        }
        let conn = self.setup.raw();
        let mut statement = conn
            .prepare("SELECT excluded FROM file_imports ORDER BY id")
            .unwrap();
        let excluded = statement
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<Vec<bool>, _>>()
            .unwrap();
        prop_assert_eq!(excluded, self.files.clone());
        let mut statement = conn
            .prepare("SELECT id FROM batches WHERE undone_by_batch_id IS NOT NULL")
            .unwrap();
        let undone = statement
            .query_map([], |row| row.get(0).map(BatchId))
            .unwrap()
            .collect::<Result<BTreeSet<_>, _>>()
            .unwrap();
        prop_assert_eq!(&undone, &self.undone);
        Ok(())
    }
}

/// What the bank says in one sync, or what happens to the account that it names.
#[derive(Clone, Debug)]
enum Word {
    /// The amount of each purchase, or none when the bank withdraws it, also one that this identifier of its account never reported.
    Say(Vec<(&'static str, Option<i64>)>),
    /// The bank gives its account a new identifier on the same connection.
    NewFeed,
    /// The owner removes the connection and connects the bank again.
    Reconnect,
}

/// Random words around a shape in which a second look pairs equal purchases differently: a purchase that two identifiers of the account report, and one between them that changes its amount.
fn words() -> impl Strategy<Value = Vec<Word>> {
    let said = prop_oneof![6 => Just(Some(500)), 2 => Just(Some(600)), 2 => Just(None)];
    let said =
        prop::collection::btree_map(prop::sample::select(vec!["a", "b", "c", "d"]), said, 1..4);
    let word = prop_oneof![
        6 => said.prop_map(|said| Word::Say(said.into_iter().collect())),
        3 => Just(Word::NewFeed),
        1 => Just(Word::Reconnect),
    ];
    let shape = Just(vec!["a", "b", "c", "d"])
        .prop_shuffle()
        .prop_map(|names| {
            vec![
                say(&names[..2]),
                Word::NewFeed,
                say(&names[2..3]),
                Word::Say(vec![(names[0], Some(500)), (names[2], Some(600))]),
            ]
        });
    let around = || prop::collection::vec(word.clone(), 0..4);
    (around(), shape, around()).prop_map(|(before, shape, after)| [before, shape, after].concat())
}

/// The first connection reported a purchase of 7.00, which equals no other. Then the bank is connected again and says `words` of other purchases in the same account, on up to four connections in all. Returns each connection with an identifier of its account too, in their order.
fn beside_another_purchase(words: &[Word]) -> (Setup, Vec<(ConnectionId, String)>) {
    let setup = setup();
    let feeds = say_beside(&setup, words, |_| ());
    (setup, feeds)
}

/// As [`beside_another_purchase`], where `connected` runs on the second connection before it says `words`.
fn say_beside(
    setup: &Setup,
    words: &[Word],
    connected: impl Fn(ConnectionId),
) -> Vec<(ConnectionId, String)> {
    let account = setup.account;
    let alone = update(vec![sent_by(FIRST_FEED, "alone", 700)], vec![], &[], "c0");
    setup.send(setup.connection, "item-1", alone, 0);
    let mut feeds = vec![(setup.connection, FIRST_FEED.to_owned())];
    let mut live = (setup.connection, "item-1", FIRST_FEED.to_owned());
    let mut items = ["item-2", "item-3", "item-4"].iter();
    for (minute, word) in (1..).zip([&Word::Reconnect].into_iter().chain(words)) {
        let (mut sent, mut withdrawn) = (Vec::new(), Vec::new());
        let feed = format!("account-{minute}");
        match word {
            Word::Say(said) => {
                for &(purchase, amount) in said {
                    match amount {
                        Some(amount) => sent.push(sent_by(&live.2, purchase, amount)),
                        None => withdrawn.push(purchase),
                    }
                }
            }
            Word::NewFeed => {
                setup.continue_account(account, live.0, &feed);
                live.2 = feed;
                feeds.push((live.0, live.2.clone()));
            }
            Word::Reconnect => {
                let Some(&item) = items.next() else { continue };
                setup.remove(live.0, minute);
                let connection = add_connection(&setup.path, item, item);
                setup.continue_account(account, connection, &feed);
                live = (connection, item, feed);
                feeds.push((live.0, live.2.clone()));
            }
        }
        let changes = update(sent, vec![], &withdrawn, &format!("c{minute}"));
        setup.send(live.0, live.1, changes, minute);
        if minute == 1 {
            connected(live.0);
        }
    }
    feeds
}

/// The feed of the account that [`beside_other_accounts`] corrects.
const WRONG: &str = "account-wrong";

/// As [`beside_another_purchase`], with two more accounts. One, on the first connection, reported a purchase of 9.00 that the bank then moved to the account of the others, and one that it changed from 7.00 to 5.00. The other one, on the second connection with the feed [`WRONG`], reports a purchase of 5.00. Returns these two accounts too.
fn beside_other_accounts(words: &[Word]) -> (Setup, Vec<(ConnectionId, String)>, [AccountId; 2]) {
    let setup = setup();
    let other = add_account(&setup.path, setup.connection, "account-other");
    let from_other = |purchase, amount| sent_by("account-other", purchase, amount);
    let sent = [
        vec![from_other("moved", 900), from_other("changed", 700)],
        vec![
            sent_by(FIRST_FEED, "moved", 900),
            from_other("changed", 500),
        ],
    ];
    for (place, sent) in sent.into_iter().enumerate() {
        let changes = update(sent, vec![], &[], &format!("b{place}"));
        setup.send(setup.connection, "item-1", changes, 0);
    }
    let feeds = say_beside(&setup, words, |second| {
        add_account(&setup.path, second, WRONG);
        let sent = update(vec![sent_by(WRONG, "x", 500)], vec![], &[], "w");
        setup.send(second, "item-2", sent, 1);
    });
    let wrong = setup.raw().query_row(
        "SELECT id FROM accounts WHERE provider_account = ?1",
        [WRONG],
        |row| row.get(0),
    );
    (setup, feeds, [other, AccountId(wrong.unwrap())])
}

/// Corrects the purchase of [`WRONG`] to the other account, and the one of 7.00 to a new account, each there and back. Returns the counted amounts that `words` left in the account of the 7.00, before and after each correction. The 9.00 goes along with the 7.00, as one feed reports both.
fn corrected_beside(words: &[Word]) -> [Vec<i64>; 5] {
    let (setup, feeds, [other, wrong]) = beside_other_accounts(words);
    let others = || {
        let rows = transactions(&setup.path).into_iter();
        let rows = rows.filter(|row| row.counted && row.account == setup.account);
        let mut amounts: Vec<_> = rows
            .map(|row| row.amount)
            .filter(|amount| *amount < 700)
            .collect();
        amounts.sort_unstable();
        amounts
    };
    let (first, second) = (feeds[0].0, feeds[1].0);
    let before = others();
    setup.correct(second, WRONG, wrong, Some(other)).unwrap();
    let there = others();
    setup.correct(second, WRONG, other, Some(wrong)).unwrap();
    let back = others();
    let (_, moved) = setup
        .correct(first, FIRST_FEED, setup.account, None)
        .unwrap();
    let alone = others();
    setup
        .correct(first, FIRST_FEED, moved, Some(setup.account))
        .unwrap();
    [before, there, back, alone, others()]
}

/// The counted amounts, in order.
fn counted_in_order(setup: &Setup) -> Vec<i64> {
    let mut amounts = setup.counted_amounts();
    amounts.sort_unstable();
    amounts
}

/// Corrects the account that `feed` belongs to, and back again. Returns the counted amounts before, between and after.
fn moved_and_back(setup: &Setup, (connection, feed): &(ConnectionId, String)) -> [Vec<i64>; 3] {
    let account = setup.account;
    let before = counted_in_order(setup);
    let (_, moved) = setup.correct(*connection, feed, account, None).unwrap();
    let between = counted_in_order(setup);
    setup
        .correct(*connection, feed, moved, Some(account))
        .unwrap();
    [before, between, counted_in_order(setup)]
}

/// One sync that reports each of `purchases` at 5.00.
fn say(purchases: &[&'static str]) -> Word {
    Word::Say(
        purchases
            .iter()
            .map(|purchase| (*purchase, Some(500)))
            .collect(),
    )
}

/// A correction says only the purchases again that it concerns. The bank gave the purchase of 7.00 no amount of another one, so all others keep their reports, also where a second look at them would pair them differently.
#[test]
fn a_correction_leaves_the_reports_of_other_purchases() {
    let (setup, feeds) = beside_another_purchase(&[
        say(&["a", "d"]),
        Word::NewFeed,
        say(&["b"]),
        Word::Say(vec![("a", Some(500)), ("b", Some(600))]),
    ]);

    let amounts = moved_and_back(&setup, &feeds[0]);

    assert_eq!(amounts, [[500, 500, 600, 700]; 3]);
}

/// A correction says a withdrawal again with what was known then. One by a feed that never sent the purchase ends only the report under that identifier, and one by the feed that was live then ends the older ones too, also when the bank gave the account another identifier later. The corrected purchase, now 8.00, was equal to the others once.
#[test]
fn a_withdrawal_is_said_again_with_what_was_known_then() {
    use Word::{NewFeed, Reconnect};
    let once_equal = [say(&["q"]), Word::Say(vec![("q", Some(800))]), Reconnect];
    let withdrawn = Word::Say(vec![("a", None)]);
    let by_another_feed = [
        say(&["b"]),
        NewFeed,
        say(&["a"]),
        NewFeed,
        withdrawn.clone(),
    ];
    let by_the_live_feed = [say(&["b"]), Reconnect, say(&["a"]), withdrawn, NewFeed];
    for (words, counted) in [
        (by_another_feed, vec![500, 700, 800]),
        (by_the_live_feed, vec![700, 800]),
    ] {
        let words = [&once_equal[..], &words].concat();
        let (setup, feeds) = beside_another_purchase(&words);

        let amounts = moved_and_back(&setup, &feeds[1]);

        assert_eq!(amounts, [&counted; 3].map(Clone::clone), "{words:?}");
    }
}

/// `c` of the first bank connection and `a` of the second one were equal once, so the second connection reports two purchases of 6.00 now only because `a` was taken for `c`. A correction of the first connection says all of them again, and the way back finds the two again.
#[test]
fn a_correction_concerns_every_purchase_that_was_equal_once() {
    let (setup, feeds) = beside_another_purchase(&[
        say(&["c"]),
        Word::Reconnect,
        say(&["a"]),
        Word::NewFeed,
        Word::Say(vec![("c", Some(600))]),
        Word::Say(vec![("a", Some(600))]),
    ]);

    let amounts = moved_and_back(&setup, &feeds[1]);

    let apart = vec![500, 600, 600, 700];
    assert_eq!(amounts, [vec![600, 600, 700], apart, vec![600, 600, 700]]);
}

/// The corrected `q` was once equal to `r`, and `r` later to `b` and `c`, which `q` never equaled. The bank withdraws `c`, so one purchase of 8.00 is left, and that is only found again when `b` and `c` are said again too.
#[test]
fn a_correction_concerns_purchases_that_are_equal_only_through_another_one() {
    let at_eight = |purchase| Word::Say(vec![(purchase, Some(800))]);
    let (setup, feeds) = beside_another_purchase(&[
        say(&["q"]),
        Word::Reconnect,
        at_eight("b"),
        say(&["r"]),
        at_eight("r"),
        Word::Reconnect,
        at_eight("c"),
        Word::Say(vec![("c", None)]),
    ]);

    let amounts = moved_and_back(&setup, &feeds[1]);

    assert_eq!(
        amounts,
        [vec![700, 800], vec![500, 700, 800], vec![700, 800]]
    );
}

/// Purchases are equal only in one account. A correction of a 5.00 leaves the purchases of 5.00 in a third account alone, although the bank once moved a 9.00 between that account and the corrected one, and a correction of the 7.00 leaves them alone, although a purchase of another account was 7.00 and 5.00 in turn.
#[test]
fn a_correction_leaves_equal_purchases_of_another_account_alone() {
    let amounts = corrected_beside(&[
        say(&["a", "d"]),
        Word::NewFeed,
        say(&["b"]),
        Word::Say(vec![("a", Some(500)), ("b", Some(600))]),
    ]);

    assert_eq!(amounts, [[500, 500, 600]; 5]);
}

/// `x` got Food in an account of its own, came back at 6.00, and was withdrawn. `y`, sent under a new identifier, took its place with the Food, and moved to another account with it. A correction of the identifier that sent `x` does not concern `y` any more, so `y` keeps the Food. It is the same when `y` was a purchase of 5.00 without a category first, and when the bank withdraws `y` before that correction and sends it again after it.
#[test]
fn a_correction_leaves_the_category_of_a_purchase_that_took_the_place_of_another() {
    for (first_at_five, sent_again) in [(false, false), (true, false), (false, true)] {
        let (setup, feeds) = beside_another_purchase(&[
            say(&["z"]),
            Word::Say(vec![("z", None)]),
            Word::Reconnect,
            say(&["x"]),
        ]);
        let (connection, first) = &feeds[2];
        let (connection, account) = (*connection, setup.account);
        let send = |sent, withdrawn: &[&str], minute: i64| {
            let changes = update(sent, vec![], withdrawn, &format!("later-{minute}"));
            setup.send(connection, "item-3", changes, minute);
        };
        let food = add_spending_category(&setup.path, "Food");
        let (_, apart) = setup.correct(connection, first, account, None).unwrap();
        setup.categorize(setup.counted(apart, 500)[0], food);
        send(vec![sent_by(first, "x", 600)], &[], 20);
        setup
            .correct(connection, first, apart, Some(account))
            .unwrap();
        send(vec![], &["x"], 21);
        setup.continue_account(account, connection, "account-next");
        if first_at_five {
            send(vec![sent_by("account-next", "y", 500)], &[], 30);
        }
        send(vec![sent_by("account-next", "y", 600)], &[], 31);
        let next = setup.correct(connection, "account-next", account, None);
        let (_, next) = next.unwrap();
        assert_eq!(setup.category(next, 600), Some(food));

        if sent_again {
            send(vec![], &["y"], 32);
        }
        setup.correct(connection, first, account, None).unwrap();
        if sent_again {
            send(vec![sent_by("account-next", "y", 600)], &[], 33);
        }

        let case = (first_at_five, sent_again);
        assert_eq!(setup.category(next, 600), Some(food), "{case:?}");
    }
}

/// `y`, sent under a new identifier, took the place of the withdrawn `x` and moved to another account with it, so a correction there does not concern `x`. The owner gives `c` Food in a third account. A correction makes `c` one with `y`, which then shows the Food, and a later one parts them again: `c` takes the Food along, and `y` has none.
#[test]
fn a_correction_gives_a_category_where_a_withdrawn_purchase_was() {
    let (setup, feeds) = beside_another_purchase(&[
        Word::Say(vec![("x", Some(600))]),
        Word::Say(vec![("x", None)]),
        Word::NewFeed,
        Word::Say(vec![("y", Some(600))]),
    ]);
    let (connection, next) = &feeds[2];
    let moved = setup.correct(*connection, next, setup.account, None);
    let (_, shared) = moved.unwrap();
    setup.remove(*connection, 10);
    let third = add_connection(&setup.path, "item-3", "item-3");
    setup.continue_account(shared, third, "account-third");
    let send = |amount, minute: i64| {
        let sent = vec![sent_by("account-third", "c", amount)];
        let changes = update(sent, vec![], &[], &format!("later-{minute}"));
        setup.send(third, "item-3", changes, minute);
    };
    send(500, 11);
    let (_, own) = setup.correct(third, "account-third", shared, None).unwrap();
    send(600, 12);
    let food = add_spending_category(&setup.path, "Food");
    setup.categorize(setup.counted(own, 600)[0], food);

    setup
        .correct(third, "account-third", own, Some(shared))
        .unwrap();

    assert_eq!(setup.counted(shared, 600).len(), 1);
    assert_eq!(setup.category(shared, 600), Some(food));

    let parted = setup.correct(third, "account-third", shared, None);
    let (_, apart) = parted.unwrap();

    assert_eq!(setup.counted(shared, 600).len(), 1);
    assert_eq!(setup.category(shared, 600), None);
    assert_eq!(setup.category(apart, 600), Some(food));
}

/// The limit of ADR-0006 decision 14: which of several equal purchases a new identifier stands for is a choice, and a correction that concerns them makes it again. `d` is a new purchase first and the new name of `c` afterwards. The bank can mean either.
#[test]
fn a_correction_can_pair_equal_purchases_of_a_replaced_identifier_differently() {
    let (setup, feeds) = beside_another_purchase(&[
        say(&["q"]),
        Word::Say(vec![("q", Some(800))]),
        Word::Reconnect,
        say(&["a", "b", "c"]),
        Word::NewFeed,
        say(&["a", "d"]),
        Word::Say(vec![("b", Some(500)), ("d", Some(600))]),
    ]);

    let amounts = moved_and_back(&setup, &feeds[1]);

    let again = vec![500, 500, 600, 700, 800];
    let first = vec![500, 500, 500, 600, 700, 800];
    assert_eq!(amounts, [first, again.clone(), again]);
}

proptest! {
    #![proptest_config(crate::proptest_cases::config(48))]

    /// Whatever the bank says of other purchases in the account, a correction of a purchase that equals none of them changes no count, and neither does the way back.
    #[test]
    fn a_correction_of_a_purchase_that_equals_no_other_changes_no_count(words in words()) {
        let (setup, feeds) = beside_another_purchase(&words);
        let [before, between, after] = moved_and_back(&setup, &feeds[0]);
        prop_assert_eq!(&between, &before);
        prop_assert_eq!(after, before);
    }

    /// The same for a purchase of another account that equals some of them, also when the bank moved another purchase between the accounts.
    #[test]
    fn a_correction_beside_other_accounts_changes_no_count(words in words()) {
        let amounts = corrected_beside(&words);
        for after in &amounts[1..] {
            prop_assert_eq!(after, &amounts[0]);
        }
    }
}

proptest! {
    #![proptest_config(crate::proptest_cases::config(32))]

    /// Whatever the owner corrects and the bank sends, nothing the owner set is lost.
    #[test]
    fn corrections_lose_nothing_the_owner_set(
        purchases in 1..3_usize,
        continued in any::<bool>(),
        steps in prop::collection::vec(story_step(), 1..12),
    ) {
        Story::new(purchases, continued).play(&steps)?;
    }

    /// Of the categories set on a purchase before and after a correction, the later one stays through the way back.
    #[test]
    fn choices_around_a_correction_are_kept(
        purchases in 1..3_usize,
        continued in any::<bool>(),
        steps in choices_around_a_correction(),
    ) {
        Story::new(purchases, continued).play(&steps)?;
    }

    /// One call that sorts several purchases leaves the same as a call for each, whatever the owner corrects later. With a call for each, every check of the story applies.
    #[test]
    fn one_call_leaves_the_same_as_a_call_for_each(
        steps in one_category_for_all(),
    ) {
        one_call_and_a_call_for_each(&steps)?;
    }
}

/// The rule of `corrections_lose_nothing_the_owner_set` with the import of a file, which the program refuses since issue #324.
#[test]
fn corrections_beside_a_file_lose_nothing_the_owner_set() {
    let steps = prop::collection::vec(story_step(), 1..12);
    let histories = (1..3_usize, any::<bool>(), steps, files());
    check_refused_step(
        &histories,
        |(purchases, continued, steps, files), refused| {
            Story::new(purchases, continued).play(&with_files(steps, files, refused))
        },
    );
}

/// The rule of `choices_around_a_correction_are_kept` with the import of a file, which the program refuses since issue #324.
#[test]
fn choices_around_a_correction_beside_a_file_are_kept() {
    let steps = choices_around_a_correction();
    let histories = (1..3_usize, any::<bool>(), steps, files());
    check_refused_step(
        &histories,
        |(purchases, continued, steps, files), refused| {
            Story::new(purchases, continued).play(&with_files(steps, files, refused))
        },
    );
}

/// The rule of `one_call_leaves_the_same_as_a_call_for_each` with the import of a file, which the program refuses since issue #324.
#[test]
fn one_call_beside_a_file_leaves_the_same_as_a_call_for_each() {
    let histories = (one_category_for_all(), files());
    check_refused_step(&histories, |(steps, files), refused| {
        one_call_and_a_call_for_each(&with_files(steps, files, refused))
    });
}

#[test]
fn a_history_with_files_holds_each_of_them() {
    let histories = (choices_around_a_correction(), files());
    check_refused_step(&histories, |(steps, files), refused| {
        let excluded = files.iter().filter(|(_, excluded)| excluded.is_some());
        let expected = (files.len(), excluded.count());
        let steps = with_files(steps, files, refused);
        let held = |file: fn(&&StoryStep) -> bool| steps.iter().filter(file).count();
        let imports = held(|step| matches!(step, StoryStep::Import(..)));
        prop_assert_eq!(
            (imports, held(|step| matches!(step, StoryStep::Exclude(_)))),
            expected
        );
        Ok(())
    });
}

/// Takes the steps with one call that sorts several purchases, and with a call for each, and checks that both leave the same.
fn one_call_and_a_call_for_each(steps: &[StoryStep]) -> Result<(), TestCaseError> {
    let mut together = Story::new(1, false);
    let mut apart = Story {
        apart: true,
        ..Story::new(1, false)
    };
    for step in steps {
        together.play(std::slice::from_ref(step))?;
        apart.play(std::slice::from_ref(step))?;
        prop_assert_eq!(together.totals(), apart.totals());
        prop_assert_eq!(together.shown(), apart.shown());
    }
    Ok(())
}

/// The index that is the place `place` among `count`.
fn pick(place: usize, count: usize) -> Index {
    let mut runner = TestRunner::deterministic();
    let mut picks =
        std::iter::repeat_with(|| any::<Index>().new_tree(&mut runner).unwrap().current());
    picks.find(|pick| pick.index(count) == place).unwrap()
}

/// One step of a history in which the owner corrects accounts several times.
#[derive(Clone, Debug)]
enum Deed {
    /// The bank says something, or its account changes hands.
    Bank(Word),
    /// The owner gives a counted purchase, chosen by its place, one of three categories.
    Sort(usize, usize),
    /// The owner corrects an identifier of the bank, chosen by its place, to one of the accounts, or to a new one.
    Correct(usize, Option<usize>),
}

/// Random deeds, half of the time between the steps of a shape in which a purchase takes the place of a withdrawn one and moves away from it: any of these steps can be missing.
fn deeds() -> impl Strategy<Value = Vec<Deed>> {
    let said = prop_oneof![6 => Just(Some(500)), 3 => Just(Some(600)), 3 => Just(None)];
    let said =
        prop::collection::btree_map(prop::sample::select(vec!["a", "b", "c", "d"]), said, 1..3);
    let deed = prop_oneof![
        5 => said.prop_map(|said| Deed::Bank(Word::Say(said.into_iter().collect()))),
        2 => Just(Deed::Bank(Word::NewFeed)),
        1 => Just(Deed::Bank(Word::Reconnect)),
        3 => (0..6_usize, 0..3_usize).prop_map(|(row, category)| Deed::Sort(row, category)),
        4 => (0..5_usize, prop::option::of(0..3_usize)).prop_map(|(place, to)| Deed::Correct(place, to)),
    ];
    let one = |purchase, amount| Deed::Bank(Word::Say(vec![(purchase, amount)]));
    let shape = Just(vec!["a", "b", "c"])
        .prop_shuffle()
        .prop_map(move |names| {
            vec![
                one(names[0], Some(500)),
                one(names[0], None),
                Deed::Bank(Word::Reconnect),
                one(names[1], Some(500)),
                Deed::Correct(2, None),
                Deed::Sort(1, 0),
                one(names[1], Some(600)),
                Deed::Correct(2, Some(0)),
                one(names[1], None),
                Deed::Bank(Word::NewFeed),
                one(names[2], Some(600)),
                Deed::Correct(3, None),
                Deed::Correct(2, None),
            ]
        });
    let between = prop::collection::vec(
        (
            prop::bool::weighted(0.95),
            prop::option::weighted(0.1, deed.clone()),
        ),
        13,
    );
    let shaped = (shape, between).prop_map(|(shape, between)| {
        let steps = shape.into_iter().zip(between);
        steps
            .flat_map(|(step, (kept, extra))| kept.then_some(step).into_iter().chain(extra))
            .collect()
    });
    prop_oneof![prop::collection::vec(deed, 6..16), shaped]
}

/// A report that is live: its connection, the identifier of the account and that of the purchase.
type Live = (i64, String, String);

/// A purchase of a connection, whichever identifier of the account it was said under.
type Bought = (ConnectionId, &'static str);

/// What the test itself knows of a history of [`Deed`]s.
struct Deeds {
    setup: Setup,
    /// Every identifier of the bank's account, with the account it belongs to.
    feeds: Vec<(ConnectionId, String, AccountId)>,
    accounts: Vec<AccountId>,
    /// Every amount that the bank gave, with the place of the identifier.
    said: Vec<(Bought, usize, i64)>,
    /// The live reports that were on a transaction when the owner gave it another category. What a sync brings along is not counted here, nor is the category that the transaction shows already, which writes nothing (ADR-0006 decision 14).
    sorted: BTreeSet<Live>,
    categories: [i64; 3],
    connections: usize,
}

impl Deeds {
    fn new() -> Self {
        let setup = setup();
        let alone = update(vec![sent_by(FIRST_FEED, "alone", 700)], vec![], &[], "c0");
        setup.send(setup.connection, "item-1", alone, 0);
        let mut deeds = Self {
            feeds: vec![(setup.connection, FIRST_FEED.to_owned(), setup.account)],
            accounts: vec![setup.account],
            said: vec![((setup.connection, "alone"), 0, 700)],
            sorted: BTreeSet::new(),
            categories: ["Food", "Rent", "Gifts"]
                .map(|name| add_spending_category(&setup.path, name)),
            connections: 1,
            setup,
        };
        deeds.bank(&Word::Reconnect, 1);
        deeds
    }

    /// Each live report with its transaction, the category there, and whether it is counted.
    fn reports(&self) -> BTreeMap<Live, (i64, Option<i64>, bool)> {
        let rows: BTreeMap<_, _> = transactions(&self.setup.path)
            .into_iter()
            .map(|row| (row.id.0, (row.category, row.counted)))
            .collect();
        let conn = self.setup.raw();
        let mut statement = conn
            .prepare(
                "SELECT provider_connection_id, provider_account, source_identifier, transaction_id
                 FROM transaction_links WHERE removed_at IS NULL AND provider_connection_id IS NOT NULL",
            )
            .unwrap();
        let reports = statement.query_map([], |row| {
            let on: i64 = row.get(3)?;
            Ok((
                (row.get(0)?, row.get(1)?, row.get(2)?),
                (on, rows[&on].0, rows[&on].1),
            ))
        });
        reports.unwrap().map(Result::unwrap).collect()
    }

    fn bank(&mut self, word: &Word, minute: i64) {
        let live = self.feeds.len() - 1;
        let (connection, feed, account) = self.feeds[live].clone();
        let next = format!("account-{minute}");
        match word {
            Word::Say(said) => {
                let (mut sent, mut withdrawn) = (Vec::new(), Vec::new());
                for &(purchase, amount) in said {
                    if let Some(amount) = amount {
                        sent.push(sent_by(&feed, purchase, amount));
                        self.said.push(((connection, purchase), live, amount));
                    } else {
                        withdrawn.push(purchase);
                    }
                }
                let changes = update(sent, vec![], &withdrawn, &format!("c{minute}"));
                let item = format!("item-{}", self.connections);
                self.setup.send(connection, &item, changes, minute);
            }
            Word::NewFeed => {
                self.setup.continue_account(account, connection, &next);
                self.feeds.push((connection, next, account));
            }
            Word::Reconnect if self.connections == 4 => {}
            Word::Reconnect => {
                self.setup.remove(connection, minute);
                self.connections += 1;
                let item = format!("item-{}", self.connections);
                let connection = add_connection(&self.setup.path, &item, &item);
                self.setup.continue_account(account, connection, &next);
                self.feeds.push((connection, next, account));
            }
        }
        let now = self.reports();
        self.sorted.retain(|report| now.contains_key(report));
    }

    fn sort(&mut self, row: usize, category: usize) {
        let rows: Vec<_> = transactions(&self.setup.path)
            .into_iter()
            .filter(|row| row.counted)
            .collect();
        let row = &rows[row % rows.len()];
        let category = self.categories[category];
        if row.category == Some(category) {
            return;
        }
        self.setup.categorize(row.id, category);
        let here = self
            .reports()
            .into_iter()
            .filter(|(_, (on, ..))| *on == row.id.0);
        self.sorted.extend(here.map(|(report, _)| report));
    }

    /// The purchases that a correction of the identifier at `place` concerned, which left `from` (ADR-0006 decision 14), by comparing every two amounts that the bank gave.
    fn concerned(&self, place: usize, from: AccountId) -> BTreeSet<Bought> {
        let accounts = |of: usize| {
            let left = (of == place).then_some(from);
            [Some(self.feeds[of].2), left].into_iter().flatten()
        };
        let own = self.said.iter().filter(|(_, by, _)| *by == place);
        let mut concerned: BTreeSet<_> = own.map(|(purchase, ..)| *purchase).collect();
        loop {
            let known = concerned.len();
            for (one, by, amount) in &self.said {
                let equal = |(other, of, same): &&(Bought, usize, i64)| {
                    concerned.contains(other)
                        && same == amount
                        && accounts(*of).any(|account| accounts(*by).any(|held| held == account))
                };
                if self.said.iter().any(|other| equal(&other)) {
                    concerned.insert(*one);
                }
            }
            if concerned.len() == known {
                return concerned;
            }
        }
    }

    /// A correction leaves each live report that it does not concern on its transaction, with its category, and takes no category from a counted purchase that was given one.
    fn correct(&mut self, place: usize, to: Option<usize>) -> Result<(), TestCaseError> {
        let place = place % self.feeds.len();
        let (connection, feed, from) = self.feeds[place].clone();
        let to = to.map(|to| self.accounts[to % self.accounts.len()]);
        if to == Some(from) {
            return Ok(());
        }
        let before = self.reports();
        let Ok((_, account)) = self.setup.correct(connection, &feed, from, to) else {
            prop_assert_eq!(self.reports(), before);
            return Ok(());
        };
        self.feeds[place].2 = account;
        if to.is_none() {
            self.accounts.push(account);
        }
        let concerned = self.concerned(place, from);
        let now = self.reports();
        for (report, (on, category, counted)) in &before {
            let is = |(of, name): &&Bought| of.0 == report.0 && *name == report.2;
            if !concerned.iter().any(|purchase| is(&purchase)) {
                let left = Some(&(*on, *category, *counted));
                prop_assert_eq!(now.get(report), left, "not concerned: {:?}", report);
            } else if *counted
                && category.is_some()
                && self.sorted.contains(report)
                && let Some((_, category, true)) = now.get(report)
            {
                prop_assert!(category.is_some(), "lost its category: {:?}", report);
            }
        }
        self.sorted.retain(|report| now.contains_key(report));
        Ok(())
    }
}

proptest! {
    #![proptest_config(crate::proptest_cases::config(48))]

    /// However often the owner corrects accounts, a correction changes nothing of a purchase that it does not concern, and no counted purchase loses the category that the owner gave it. Which category a purchase has is compared by `one_call_leaves_the_same_as_a_call_for_each`.
    #[test]
    fn corrections_in_a_row_leave_other_purchases_and_every_category(deeds in deeds()) {
        let mut history = Deeds::new();
        for (minute, deed) in (2..).zip(&deeds) {
            match deed {
                Deed::Bank(word) => history.bank(word, minute),
                Deed::Sort(row, category) => history.sort(*row, *category),
                Deed::Correct(place, to) => history.correct(*place, *to)?,
            }
        }
    }
}

/// The bank changes `b` from 5.00 to the 6.00 of `c`, and their transaction shows the category that the owner gave one of the two. To sort it into the same category once more, by a classification or a correction, writes nothing. A correction of the account parts them, each at its amount, and the other one has no category again (ADR-0006 decision 14).
#[test]
fn a_changed_purchase_and_the_one_it_equals_each_keep_their_own_category_when_sorted_the_same_again()
 {
    for sorted in ["b", "c"] {
        for (again, corrected) in [(false, 1), (false, 2), (true, 1), (true, 2)] {
            let mut history = Deeds::new();
            let account = history.setup.account;
            let food = history.categories[0];
            let sort = |history: &Deeds, amount| {
                let purchase = history.setup.counted(account, amount)[0];
                history.setup.categorize(purchase, food);
            };
            history.bank(&Word::Say(vec![("c", Some(600))]), 2);
            if sorted == "c" {
                sort(&history, 600);
            }
            history.bank(&Word::Reconnect, 3);
            history.bank(&Word::Say(vec![("b", Some(500))]), 4);
            if sorted == "b" {
                sort(&history, 500);
            }
            history.bank(&Word::Say(vec![("b", Some(600))]), 5);
            assert_eq!(history.setup.category(account, 600), Some(food));
            if again {
                let shared = history.setup.counted(account, 600)[0];
                let food = CategoryId(food);
                let written = entries(&history.setup.path).len();
                let classified = history.setup.owner(Operation::Classify, move |journal| {
                    journal.classify(shared, food, None)
                });
                assert_eq!(classified.unwrap(), (None, Classified::Skipped));
                let corrected = history.setup.owner(Operation::Correct, move |journal| {
                    journal.correct_transaction(shared, food, food)
                });
                assert_eq!(corrected.unwrap(), (None, false));
                assert_eq!(entries(&history.setup.path).len(), written);
            }

            let (connection, feed, from) = history.feeds[corrected].clone();
            let parted = history.setup.correct(connection, &feed, from, None);
            parted.unwrap();

            let rows = transactions(&history.setup.path);
            let amount = |on| rows.iter().find(|row| row.id.0 == on).unwrap().amount;
            let shown: Vec<_> = history
                .reports()
                .into_iter()
                .filter(|((.., name), _)| name != "alone")
                .map(|((.., name), (on, category, counted))| (name, amount(on), category, counted))
                .collect();
            let expected = ["c", "b"].map(|name| {
                let category = (name == sorted).then_some(food);
                (name.to_owned(), 600, category, true)
            });
            assert_eq!(shown, expected, "{sorted}, {again}, {corrected}");
        }
    }
}

/// The transaction of two joined purchases shows Food, which was set on a third one, `old-1`, that is withdrawn there. A correction parts them, and after the way back `old-1` is on another transaction, because equal purchases of one day cannot be told apart. Food is where `old-1` is, and the purchase that never had it waits in the work queue (ADR-0006 decision 14).
#[test]
fn a_withdrawn_purchase_takes_its_category_along_on_the_way_back_to_another_transaction() {
    let (setup, second, wrong) = posted_again(&[500, 500]);
    let food = add_spending_category(&setup.path, "Food");
    let send = |sent: &[&str], withdrawn: &[&str], minute| {
        let sent = sent.iter().map(|name| sent_by(AGAIN, name, 500)).collect();
        let changes = update(sent, vec![], withdrawn, &format!("d{minute}"));
        setup.send(second, "item-2", changes, minute);
    };
    send(&[], &["again-0"], 3);
    let sorted = setup.counted(setup.account, 500)[1];
    setup.categorize(sorted, food);
    setup.import_into_any(setup.account, &[500]);
    send(&["next"], &["again-1"], 4);
    send(&["again-0"], &[], 5);
    let first = setup.connection;
    let old = setup.account;
    setup.correct(first, FIRST_FEED, old, Some(wrong)).unwrap();
    assert_eq!(shown(&setup, wrong), [None, Some(food)]);
    let total = setup.total_of(wrong);

    let (_, new) = setup.correct(first, FIRST_FEED, wrong, None).unwrap();
    assert_eq!(shown(&setup, new), [None, Some(food)]);
    setup.correct(first, FIRST_FEED, new, Some(wrong)).unwrap();

    assert_eq!((setup.total_of(wrong), total), (1_000, 1_000));
    assert_eq!(shown(&setup, wrong), [None, None]);
    let rows = transactions(&setup.path).into_iter();
    let mut kept = rows.filter(|row| row.account == wrong && row.category == Some(food));
    assert!(kept.next().is_some_and(|row| !row.counted));
}

/// One case of [`the_check_of_the_way_back_accepts_a_lost_category_only_in_a_history_with_a_file`].
#[derive(Clone, Copy, Debug, PartialEq)]
enum Swapped {
    /// The purchase had no category, so nothing is lost.
    NothingLost,
    /// It took its Food along, in a history with a file: the fault of #447.
    WithFile,
    /// The same without a file.
    WithoutFile,
    /// The same without a file, and a third purchase shows Food as before.
    ShownElsewhere,
    /// The purchase in its place shows Rent.
    ShowsAnother,
    /// Food was set on the purchase in its place too.
    SetOnBoth,
    /// It took Rent along and not Food.
    TookAnother,
    /// Its transaction does not show Food either.
    LostByBoth,
    /// Food is that of a purchase that was on another transaction.
    OfAnotherPlace,
    /// The equal purchase is one of another connection.
    OtherConnection,
}

/// One of the equal purchases of a connection has Food and is withdrawn, and the check is told that it was the reported one before. The purchase in its place shows none. That is accepted only as the fault of #447, in a history with a file.
#[test]
fn the_check_of_the_way_back_accepts_a_lost_category_only_in_a_history_with_a_file() {
    for swapped in [
        Swapped::NothingLost,
        Swapped::WithFile,
        Swapped::WithoutFile,
        Swapped::ShownElsewhere,
        Swapped::ShowsAnother,
        Swapped::SetOnBoth,
        Swapped::TookAnother,
        Swapped::LostByBoth,
        Swapped::OfAnotherPlace,
        Swapped::OtherConnection,
    ] {
        let mut story = Story::new(3, false);
        let [older, newer] = [0, 1].map(|place| story.feeds[place].0.0);
        let [gone, stays, third] =
            ["again-0", "again-1", "again-2"].map(|name| (newer, name.to_owned()));
        let [food, rent, _] = story.categories.map(|category| category.0);
        let sort = |story: &mut Story, source: &Source, category: i64| {
            let on = story.sources()[source].0;
            story.setup.categorize(TransactionId(on), category);
            let set = story.showing(on).unwrap();
            story.set.entry(source.clone()).or_default().push(set);
        };
        let nothing_lost = matches!(swapped, Swapped::NothingLost | Swapped::OtherConnection);
        match swapped {
            Swapped::NothingLost | Swapped::OtherConnection => {}
            Swapped::TookAnother => sort(&mut story, &gone, rent),
            Swapped::OfAnotherPlace => sort(&mut story, &third, food),
            _ => sort(&mut story, &gone, food),
        }
        match swapped {
            Swapped::ShownElsewhere => sort(&mut story, &third, food),
            Swapped::OfAnotherPlace => story.sync(vec![], vec![], &["again-2"]),
            _ => {}
        }
        story.sync(vec![], vec![], &["again-0"]);
        let without_file = [
            Swapped::NothingLost,
            Swapped::WithoutFile,
            Swapped::ShownElsewhere,
        ];
        if !without_file.contains(&swapped) {
            story.files.push(false);
        }
        let sources = story.sources();
        let show = |on: i64, category: Option<i64>| {
            let shows = "UPDATE transactions SET category_id = ?2,
                 category_set_by_batch_id = CASE WHEN ?2 IS NOT NULL THEN (SELECT max(id) FROM batches) END
                 WHERE id = ?1";
            story.setup.raw().execute(shows, (on, category)).unwrap();
        };
        match swapped {
            Swapped::ShowsAnother => show(sources[&stays].0, Some(rent)),
            Swapped::LostByBoth => show(sources[&gone].0, None),
            _ => {}
        }
        if swapped == Swapped::SetOnBoth {
            let set = story.set[&gone].clone();
            story.set.insert(stays.clone(), set);
        }
        let place = if swapped == Swapped::OtherConnection {
            (older, "old-1".to_owned())
        } else {
            stays
        };
        let (mut before, mut shown) = (sources.clone(), story.shown());
        before.insert(gone.clone(), sources[&place]);
        before.insert(place.clone(), sources[&gone]);
        let (facts, _) = shown.remove(&place).unwrap();
        shown.insert(gone, (facts, (!nothing_lost).then_some(food)));

        let checked = story.comes_back(&before, &shown, &Shown::new());

        let accepted = matches!(swapped, Swapped::NothingLost | Swapped::WithFile);
        assert_eq!(checked.is_ok(), accepted, "{swapped:?}: {checked:?}");
    }
}

/// A sort into the category that a purchase shows already writes nothing, so it does not make the owner's sorted purchases more. Another category does.
#[test]
fn only_a_sort_that_changes_the_category_counts_as_one() {
    let mut deeds = Deeds::new();
    deeds.sort(0, 0);
    let sorted = std::mem::take(&mut deeds.sorted);
    assert!(!sorted.is_empty());

    deeds.sort(0, 0);
    assert!(deeds.sorted.is_empty());
    deeds.sort(0, 1);
    assert_eq!(deeds.sorted, sorted);
}

/// One call gives both copies of a purchase Food, a correction makes them one, and another one parts them. The category of the second copy is changed, and that is undone. Returns the account of the first copy, the second copy, and the undo.
fn parted_with_an_undone_category() -> (Copies, AccountId, TransactionId, BatchId) {
    let mut copies = Copies::new();
    let accounts = [copies.setup.account, copies.wrong];
    let rows = accounts.map(|account| copies.setup.counted(account, 500)[0]);
    let both = rows.map(|row| (row, copies.food));
    copies.classify(both.to_vec(), false);
    copies.older(accounts[0], Some(copies.wrong));
    let apart = copies.older(copies.wrong, None);
    let second = copies.setup.counted(copies.wrong, 500)[0];
    let changed = copies.set(copies.wrong, copies.rent).unwrap();
    let back = copies.undo(changed);
    (copies, apart, second, back)
}

/// Two copies are parted as in [`parted_with_an_undone_category`], and the bank withdraws the second one. The last correction makes them one again, so neither counts. The withdrawn row showed the Food of the other copy and shows its own now: an entry with the same category, which tells whose it is and changes nothing that is seen.
#[test]
fn a_correction_after_an_undo_tells_whose_category_a_withdrawn_purchase_shows() {
    for undone in ["nothing", "the undo", "the call for both"] {
        let seen = [false, true].map(|joined| {
            let (copies, apart, withdrawn, back) = parted_with_an_undone_category();
            let gone = update(vec![], vec![], &["again-0"], "d2");
            copies.setup.send(copies.second, "item-2", gone, 3);
            assert_eq!(copies.setup.total(), 500);
            if joined {
                copies.older(apart, Some(copies.wrong));
                assert_eq!(copies.setup.total(), 0);
            }
            match undone {
                "the undo" => _ = copies.undo(back),
                "the call for both" => _ = copies.undo(copies.calls[0]),
                _ => {}
            }
            assert_eq!(copies.setup.total(), if joined { 0 } else { 500 });
            copies.setup.category_of(withdrawn)
        });

        let copies = Copies::new();
        let expected = match undone {
            "the undo" => Some(copies.rent.0),
            "the call for both" => None,
            _ => Some(copies.food.0),
        };
        assert_eq!(seen, [expected; 2], "undone: {undone}");
    }
}

/// One call gives both copies of a purchase Food, and the second one gets Rent. A correction makes them one, another one parts them, and the row that shows this Rent gets Gifts. Both changes are undone, the older one first, so the row shows the Food of the other copy. After two more corrections each copy shows its own Food again: an entry with the same category, which is needed.
#[test]
fn corrections_after_two_undos_give_each_copy_its_own_category() {
    let mut copies = Copies::new();
    let (account, wrong) = (copies.setup.account, copies.wrong);
    let both = [account, wrong].map(|at| (copies.setup.counted(at, 500)[0], copies.food));
    copies.classify(both.to_vec(), false);
    let rent = copies.set(wrong, copies.rent).unwrap();
    copies.older(account, Some(wrong));
    let apart = copies.older(wrong, None);
    let gifts = copies.set(wrong, copies.gifts).unwrap();
    copies.undo(rent);
    copies.undo(gifts);
    let shows = |at: AccountId| {
        let counted = copies.setup.counted(at, 500);
        let categories = counted.iter().map(|row| copies.setup.category_of(*row));
        categories.collect::<Vec<_>>()
    };
    let food = vec![Some(copies.food.0)];
    assert_eq!((shows(apart), shows(wrong)), (food.clone(), food.clone()));

    copies.older(apart, Some(wrong));
    assert_eq!((shows(wrong), copies.setup.total()), (food.clone(), 500));
    let newer = copies.newer(wrong, None);

    assert_eq!((shows(wrong), shows(newer)), (food.clone(), food));
    assert_eq!(copies.setup.total(), 1000);
}

/// The undo in one case of [`the_check_of_a_correction_finds_a_category_that_was_there_already`].
#[derive(Clone, Copy, Debug, PartialEq)]
enum Undone {
    Nothing,
    /// A category of the transaction, before the entry.
    Before,
    /// The same, after the entry.
    After,
    /// A category of another transaction.
    Elsewhere,
    /// Another field of the transaction.
    AnotherField,
}

/// An entry with the category that a transaction shows already, from the same transaction as before, changes nothing, and the check of a correction finds it, also when a correction had brought the category. After an undo of a category of this transaction it does so only when the category was set on this transaction alone.
#[test]
fn the_check_of_a_correction_finds_a_category_that_was_there_already() {
    for (alone, brought, undone, found) in [
        (false, false, Undone::Nothing, 1),
        (false, true, Undone::Nothing, 1),
        (true, false, Undone::Nothing, 1),
        (true, false, Undone::Before, 1),
        (false, false, Undone::Before, 0),
        (false, false, Undone::After, 1),
        (false, false, Undone::Elsewhere, 1),
        (false, false, Undone::AnotherField, 1),
    ] {
        let copies = Copies::sorted(Sorted::AtOnce);
        let mut account = copies.setup.account;
        if brought {
            copies.older(account, Some(copies.wrong));
            copies.older(copies.wrong, None);
            account = copies.wrong;
        }
        if alone {
            copies.set(account, copies.fuel).unwrap();
        }
        let undo_at = |at: AccountId| {
            let changed = copies.set(at, copies.rent).unwrap();
            copies.undo(changed);
        };
        let row = copies.setup.counted(account, 500)[0];
        let conn = copies.setup.raw();
        match undone {
            Undone::Before => undo_at(account),
            Undone::Elsewhere => undo_at(copies.wrong),
            Undone::AnotherField => {
                let undo = "INSERT INTO batches (created_at, actor, operation) VALUES (0, 'owner', 'undo')";
                conn.execute(undo, []).unwrap();
                let field = "INSERT INTO journal_entries (batch_id, transaction_id, field) VALUES (?1, ?2, 'account')";
                let batch = conn.last_insert_rowid();
                conn.execute(field, [batch, row.0]).unwrap();
            }
            Undone::Nothing | Undone::After => {}
        }
        let last = "SELECT json_extract(new_value, '$.carried_from') FROM journal_entries
             WHERE field = 'category' AND transaction_id = ?1 ORDER BY id DESC LIMIT 1";
        let from: Option<i64> = conn.query_row(last, [row.0], |row| row.get(0)).unwrap();
        assert_eq!(from.is_some_and(|from| from != row.0), brought);
        let batch = "INSERT INTO batches (created_at, actor, operation) VALUES (0, 'owner', 'correct_account')";
        conn.execute(batch, []).unwrap();
        let batch = BatchId(conn.last_insert_rowid());
        let planted = "INSERT INTO journal_entries (batch_id, transaction_id, field, old_value, new_value)
             SELECT ?1, transaction_id, field, json_remove(new_value, '$.carried_from'), new_value
             FROM journal_entries WHERE field = 'category' AND transaction_id = ?2 ORDER BY id DESC LIMIT 1";
        conn.execute(planted, [batch.0, row.0]).unwrap();
        if undone == Undone::After {
            undo_at(account);
        }

        let empty = copies.setup.empty_categories(batch);

        let case = (alone, brought, undone);
        assert_eq!(empty, [found, 0], "{case:?}");
    }
}

/// A correction of a closed account writes no entry on its closing, so the undo of the close must see that the feed moved away: opened again, the account would get no purchases and no warning (ADR-0024 decision 13).
#[test]
fn the_close_of_an_account_is_not_undone_after_a_correction_moved_its_feed_away() {
    for removed in [false, true] {
        let (setup, second, wrong) = wrong_new();
        crate::storage::testing::set_last_listed(&setup.path, wrong, now(-2 * 24 * 60));
        crate::storage::testing::set_list_tried(&setup.path, second, now(0));
        let (closed, _) = setup
            .owner(Operation::CloseAccount, move |journal| {
                journal.close_account(wrong, true)
            })
            .unwrap();
        if removed {
            setup.remove(second, 3);
        }
        setup
            .correct(second, AGAIN, wrong, Some(setup.account))
            .unwrap();
        let (feeds, total) = (setup.feeds(), setup.total());
        assert_eq!(feeds[1], (true, None, None), "removed: {removed}");
        let error = setup
            .owner(Operation::Undo, move |journal| {
                journal.owner_undo(closed.unwrap())
            })
            .unwrap_err();
        let StorageError::BatchNotUndoable { reason, .. } = error else {
            panic!("the account has no bank any more: {error:?}");
        };
        assert!(reason.contains("a correction moved the bank's account away"));
        assert_eq!((setup.feeds(), setup.total()), (feeds, total));
    }
}
