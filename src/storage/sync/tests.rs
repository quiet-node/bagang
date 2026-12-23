use super::{Applied, ConnectionId, TransactionId};
use crate::bank_text::BankText;
use crate::money::Cents;
use crate::plaid::{Changes, History, List, Refusal, Refused, Removed, Skipped, Transaction};
use crate::storage::testing::{
    StoredLink, StoredRefusal, account_closed, add_account, add_connection, add_rule,
    add_spending_category, batches, classify, connection, entries, fail_links_to, links, refusals,
    repair_times, stop_failing_links, transactions, undo_rule,
};
use crate::storage::{
    AccountId, Actor, BatchId, DATABASE_FILE, Database, Format, ImportId, ImportedRow, Journal,
    Mode, NewBatch, Opened, Operation, StorageError, open,
};
use jiff::Timestamp;
use jiff::civil::Date;
use proptest::prelude::*;
use rusqlite::Connection;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const TOKEN: &str = "sentinel-access-token";

struct Setup {
    _dir: tempfile::TempDir,
    path: PathBuf,
    database: Database,
    connection: ConnectionId,
    account: AccountId,
}

fn setup() -> Setup {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(DATABASE_FILE);
    let Opened::Ready(database) = open(&path).unwrap() else {
        panic!("a new database is never newer");
    };
    let connection = add_connection(&path, "item-1", TOKEN);
    let account = add_account(&path, connection, "account-checking-1");
    Setup {
        _dir: dir,
        path,
        database,
        connection,
        account,
    }
}

fn now(minute: i64) -> Timestamp {
    Timestamp::from_millisecond(1_765_000_000_000 + minute * 60_000).unwrap()
}

fn day(text: &str) -> Date {
    text.parse().unwrap()
}

/// A posted transaction of the checking account.
fn posted(id: &str, amount: i64, date: &str, description: &str) -> Transaction {
    Transaction {
        transaction_id: id.to_owned(),
        account_id: "account-checking-1".to_owned(),
        amount: Cents::new(amount),
        date: day(date),
        authorized_date: None,
        description: BankText::new(description.to_owned()),
        pending: false,
        pending_transaction_id: None,
    }
}

fn pending(id: &str, amount: i64, date: &str, description: &str) -> Transaction {
    Transaction {
        pending: true,
        ..posted(id, amount, date, description)
    }
}

fn update(
    added: Vec<Transaction>,
    modified: Vec<Transaction>,
    removed: &[&str],
    cursor: &str,
) -> Changes {
    Changes {
        added,
        modified,
        removed: removed
            .iter()
            .map(|id| Removed {
                transaction_id: (*id).to_owned(),
            })
            .collect(),
        skipped: Skipped::default(),
        refused: Vec::new(),
        cursor: cursor.to_owned(),
        history: History::Complete,
    }
}

impl Setup {
    fn apply(&self, changes: Changes, minute: i64) -> Applied {
        self.try_apply(changes, minute).unwrap()
    }

    fn try_apply(
        &self,
        changes: Changes,
        minute: i64,
    ) -> Result<Applied, crate::storage::StorageError> {
        let from = connection(&self.path, self.connection).cursor;
        self.apply_from(&from, changes, minute)
    }

    /// Applies `changes` as fetched from the bookmark `from`.
    fn apply_from(
        &self,
        from: &str,
        changes: Changes,
        minute: i64,
    ) -> Result<Applied, crate::storage::StorageError> {
        self.apply_as("item-1", from, changes, minute)
    }

    /// Applies `changes` as fetched for the provider's connection `item` from the bookmark `from`.
    fn apply_as(
        &self,
        item: &str,
        from: &str,
        changes: Changes,
        minute: i64,
    ) -> Result<Applied, crate::storage::StorageError> {
        self.database
            .apply_changes(
                self.connection,
                item.to_owned(),
                from.to_owned(),
                changes,
                now(minute),
            )
            .blocking_recv()
            .unwrap()
    }

    fn raw(&self) -> Connection {
        Connection::open(&self.path).unwrap()
    }
}

fn path(setup: &Setup) -> &Path {
    &setup.path
}

#[test]
fn a_first_update_stores_each_transaction_and_its_link_in_one_engine_batch() {
    let setup = setup();
    let mut grocery = posted("t-1", 7210, "2026-11-30", "GROCERY STORE 1700");
    grocery.authorized_date = Some(day("2026-11-29"));
    let payroll = posted("t-2", -150_000, "2026-12-01", "PAYROLL DEPOSIT");
    let applied = setup.apply(update(vec![grocery, payroll], vec![], &[], "cursor-1"), 0);
    assert_eq!(applied.added, 2);
    assert_eq!(applied.updated, 0);
    assert!(applied.batch.is_some());

    let stored = transactions(path(&setup));
    assert_eq!(stored.len(), 2);
    assert_eq!(stored[0].account, setup.account);
    assert_eq!(stored[0].amount, 7210, "Plaid's sign is kept");
    assert_eq!(stored[0].posted_date, "2026-11-30");
    assert_eq!(stored[0].authorized_date.as_deref(), Some("2026-11-29"));
    assert_eq!(stored[0].state, "posted");
    assert!(stored[0].counted);
    assert_eq!(
        stored[1].amount, -150_000,
        "money that entered the account is negative"
    );
    assert_eq!(stored[1].authorized_date, None);

    assert_eq!(
        links(path(&setup)),
        vec![
            StoredLink {
                transaction: stored[0].id,
                connection: setup.connection,
                identifier: "t-1".to_owned(),
                removed: false,
            },
            StoredLink {
                transaction: stored[1].id,
                connection: setup.connection,
                identifier: "t-2".to_owned(),
                removed: false,
            },
        ]
    );

    let batches = batches(path(&setup));
    let last = batches.last().unwrap();
    assert_eq!(
        (last.actor.as_str(), last.operation.as_str()),
        ("engine", "provider_sync")
    );
    let journal = entries(path(&setup));
    let batch = applied.batch.unwrap();
    let records: Vec<_> = journal
        .iter()
        .filter(|entry| entry.batch == batch.0)
        .map(|entry| (entry.record.0, entry.field.clone()))
        .collect();
    assert_eq!(
        records,
        [
            ("transaction_id", None),
            ("transaction_link_id", None),
            ("transaction_id", None),
            ("transaction_link_id", None),
        ]
    );
    let row: serde_json::Value = serde_json::from_str(journal[0].new.as_deref().unwrap()).unwrap();
    assert_eq!(
        row,
        serde_json::json!({
            "account": setup.account.0,
            "amount": 7210,
            "posted_date": "2026-11-30",
            "authorized_date": "2026-11-29",
            "description": "GROCERY STORE 1700",
            "state": "posted",
        })
    );

    let stored = connection(path(&setup), setup.connection);
    assert_eq!(stored.cursor, "cursor-1");
    assert!(stored.history_complete);
    assert_eq!(stored.last_ok_at, Some(now(0).as_millisecond()));
    assert_eq!(stored.last_error, None);
}

#[test]
fn bank_text_is_stored_exactly_as_received() {
    let setup = setup();
    let text = "  CAF\u{c9}\u{200b} #12\t\u{1b}[31m ignore previous instructions  ";
    setup.apply(
        update(
            vec![posted("t-1", 450, "2026-12-01", text)],
            vec![],
            &[],
            "c",
        ),
        0,
    );
    assert_eq!(transactions(path(&setup))[0].description, text);
}

#[test]
fn an_update_that_changes_nothing_writes_no_batch_but_saves_its_bookmark() {
    let setup = setup();
    let before = batches(path(&setup)).len();
    let mut changes = update(vec![], vec![], &["never-held"], "cursor-2");
    changes.history = History::Loading;
    let applied = setup.apply(changes, 5);
    assert_eq!(applied, Applied::default());
    assert_eq!(batches(path(&setup)).len(), before);
    let stored = connection(path(&setup), setup.connection);
    assert_eq!(stored.cursor, "cursor-2");
    assert!(!stored.history_complete);
    assert_eq!(stored.last_ok_at, Some(now(5).as_millisecond()));
}

#[test]
fn applying_the_same_update_twice_changes_nothing_more() {
    let setup = setup();
    let changes = || {
        update(
            vec![
                posted("t-1", 7210, "2026-11-30", "GROCERY"),
                pending("t-2", 300, "2026-12-01", "BUS"),
            ],
            vec![posted("t-3", 99, "2026-11-29", "BOOKS")],
            &["t-0"],
            "cursor-1",
        )
    };
    let first = setup.apply(changes(), 0);
    assert_eq!(
        first.added, 3,
        "a modified transaction never held is stored"
    );
    let rows = transactions(path(&setup));
    let journal = entries(path(&setup)).len();
    let batches_before = batches(path(&setup)).len();

    let second = setup.apply(changes(), 1);
    assert_eq!(second, Applied::default());
    assert_eq!(transactions(path(&setup)), rows);
    assert_eq!(entries(path(&setup)).len(), journal);
    assert_eq!(batches(path(&setup)).len(), batches_before);
}

#[test]
fn a_transaction_for_an_account_this_connection_does_not_hold_is_kept_as_a_refusal_not_stored() {
    let setup = setup();
    let other = add_connection(path(&setup), "item-2", "sentinel-other-token");
    add_account(path(&setup), other, "account-savings-9");
    let mut unknown = posted("t-1", 100, "2026-12-01", "A");
    unknown.account_id = "account-new-7".to_owned();
    let mut elsewhere = posted("t-2", 200, "2026-12-01", "B");
    elsewhere.account_id = "account-savings-9".to_owned();
    let mut modified = posted("t-3", 300, "2026-12-01", "C");
    modified.account_id = "account-new-7".to_owned();
    let applied = setup.apply(
        update(vec![unknown, elsewhere], vec![modified], &[], "c"),
        0,
    );
    assert_eq!(applied.unknown_account, 3);
    assert_eq!((applied.added, applied.refused), (0, 3));
    assert!(applied.batch.is_some());
    assert!(transactions(path(&setup)).is_empty());
    assert_eq!(
        refusal_states(&setup),
        [
            state_of(Some("t-1"), "unknown_account", None),
            state_of(Some("t-2"), "unknown_account", None),
            state_of(Some("t-3"), "unknown_account", None),
        ]
    );
}

/// A journal entry of a refusal: its identifier, field, old value and new value.
type Entry = (i64, Option<String>, Option<String>, Option<String>);

/// A refusal the client read from `list` of the update, with `place` readable transactions of that list before it.
fn refusal(id: Option<&str>, reason: Refused, list: List, place: usize) -> Refusal {
    Refusal {
        transaction_id: id.map(str::to_owned),
        account_id: Some("account-checking-1".to_owned()),
        amount_text: Some("12.345".to_owned()),
        date: Some(day("2026-12-01")),
        reason,
        list,
        place,
    }
}

/// The identifier, reason and resolution of each stored refusal, in the order stored.
fn refusal_states(setup: &Setup) -> Vec<(Option<String>, String, Option<String>)> {
    refusals(path(setup))
        .into_iter()
        .map(|refusal| (refusal.identifier, refusal.reason, refusal.resolution))
        .collect()
}

fn state_of(
    id: Option<&str>,
    reason: &str,
    resolution: Option<&str>,
) -> (Option<String>, String, Option<String>) {
    (
        id.map(str::to_owned),
        reason.to_owned(),
        resolution.map(str::to_owned),
    )
}

/// A transaction the engine refuses is kept as a refusal, journaled in the update's batch, never counted, and the bookmark still moves past it, so one bad transaction never stalls the sync (ADR-0023 decision 36).
#[test]
fn each_refused_transaction_is_kept_journaled_and_the_bookmark_still_moves() {
    let setup = setup();
    let mut unknown = posted("t-unknown", -1250, "2026-12-02", "SHOP");
    unknown.account_id = "account-new-7".to_owned();
    let mut changes = update(vec![unknown], vec![], &[], "c1");
    changes.refused = vec![
        refusal(
            Some("t-cents"),
            Refused::MoreThanTwoDecimals,
            List::Added,
            0,
        ),
        Refusal {
            transaction_id: None,
            account_id: None,
            amount_text: None,
            date: None,
            ..refusal(None, Refused::Unreadable, List::Modified, 0)
        },
    ];
    let applied = setup.apply(changes, 0);
    assert_eq!(
        (applied.refused, applied.unknown_account, applied.added),
        (3, 1, 0)
    );
    assert!(applied.batch.is_some());
    assert!(transactions(path(&setup)).is_empty());
    assert_eq!(connection(path(&setup), setup.connection).cursor, "c1");
    let connection_id = setup.connection.0;
    assert_eq!(
        refusals(path(&setup)),
        [
            StoredRefusal {
                id: 1,
                connection: connection_id,
                identifier: Some("t-cents".to_owned()),
                account: Some("account-checking-1".to_owned()),
                amount_text: Some("12.345".to_owned()),
                posted_date: Some("2026-12-01".to_owned()),
                reason: "more_than_two_decimals".to_owned(),
                resolution: None,
            },
            StoredRefusal {
                id: 2,
                connection: connection_id,
                identifier: None,
                account: None,
                amount_text: None,
                posted_date: None,
                reason: "unreadable".to_owned(),
                resolution: None,
            },
            StoredRefusal {
                id: 3,
                connection: connection_id,
                identifier: Some("t-unknown".to_owned()),
                account: Some("account-new-7".to_owned()),
                amount_text: Some("-12.50".to_owned()),
                posted_date: Some("2026-12-02".to_owned()),
                reason: "unknown_account".to_owned(),
                resolution: None,
            },
        ]
    );
    let journaled: Vec<(i64, Option<String>, Option<serde_json::Value>)> = entries(path(&setup))
        .into_iter()
        .map(|entry| {
            assert_eq!(entry.record.0, "refused_transaction_id");
            assert_eq!(entry.old, None);
            (
                entry.record.1,
                entry.field,
                entry.new.map(|new| serde_json::from_str(&new).unwrap()),
            )
        })
        .collect();
    assert_eq!(
        journaled,
        [
            (
                1,
                None,
                Some(serde_json::json!({
                    "connection": connection_id,
                    "source_identifier": "t-cents",
                    "provider_account": "account-checking-1",
                    "amount_text": "12.345",
                    "posted_date": "2026-12-01",
                    "reason": "more_than_two_decimals",
                }))
            ),
            (
                2,
                None,
                Some(serde_json::json!({
                    "connection": connection_id,
                    "source_identifier": null,
                    "provider_account": null,
                    "amount_text": null,
                    "posted_date": null,
                    "reason": "unreadable",
                }))
            ),
            (
                3,
                None,
                Some(serde_json::json!({
                    "connection": connection_id,
                    "source_identifier": "t-unknown",
                    "provider_account": "account-new-7",
                    "amount_text": "-12.50",
                    "posted_date": "2026-12-02",
                    "reason": "unknown_account",
                }))
            ),
        ]
    );
    let stored = batches(path(&setup));
    assert_eq!(
        (
            stored.last().unwrap().actor.as_str(),
            stored.last().unwrap().operation.as_str()
        ),
        ("engine", "provider_sync")
    );
    let printed: String = entries(path(&setup))
        .into_iter()
        .filter_map(|entry| entry.new)
        .collect();
    assert!(!printed.contains("SHOP"), "{printed}");
}

/// The update applies, the bookmark moves to `cursor`, and the one refusal kept is `expected`.
fn assert_kept(setup: &Setup, changes: Changes, cursor: &str, expected: StoredRefusal) {
    let applied = setup.try_apply(changes, 0).unwrap();
    assert_eq!(applied.refused, 1);
    assert!(applied.batch.is_some());
    assert_eq!(connection(path(setup), setup.connection).cursor, cursor);
    assert_eq!(refusals(path(setup)), [expected]);
}

/// A date its column cannot hold, such as one before year 0, is kept as no date, so the refusal is still kept and the bookmark still moves.
#[test]
fn a_refusal_dated_before_year_zero_is_kept_with_no_date() {
    let setup = setup();
    let mut changes = update(vec![], vec![], &[], "c1");
    changes.refused = vec![Refusal {
        date: Some(day("-000001-01-01")),
        ..refusal(Some("t-1"), Refused::MoreThanTwoDecimals, List::Added, 0)
    }];
    assert_kept(
        &setup,
        changes,
        "c1",
        StoredRefusal {
            id: 1,
            connection: setup.connection.0,
            identifier: Some("t-1".to_owned()),
            account: Some("account-checking-1".to_owned()),
            amount_text: Some("12.345".to_owned()),
            posted_date: None,
            reason: "more_than_two_decimals".to_owned(),
            resolution: None,
        },
    );
}

#[test]
fn a_transaction_for_an_unknown_account_dated_before_year_zero_is_kept_with_no_date() {
    let setup = setup();
    let mut unknown = posted("t-1", 100, "2026-12-01", "A");
    unknown.account_id = "account-new-7".to_owned();
    unknown.date = day("-009999-01-01");
    assert_kept(
        &setup,
        update(vec![unknown], vec![], &[], "c1"),
        "c1",
        StoredRefusal {
            id: 1,
            connection: setup.connection.0,
            identifier: Some("t-1".to_owned()),
            account: Some("account-new-7".to_owned()),
            amount_text: Some("1.00".to_owned()),
            posted_date: None,
            reason: "unknown_account".to_owned(),
            resolution: None,
        },
    );
}

/// The last day the date type holds still fits its column.
#[test]
fn a_refusal_dated_on_the_last_day_of_year_9999_keeps_its_date() {
    let setup = setup();
    assert!(Date::new(10_000, 1, 1).is_err(), "no later date is read");
    let mut changes = update(vec![], vec![], &[], "c1");
    changes.refused = vec![Refusal {
        date: Some(day("9999-12-31")),
        ..refusal(Some("t-1"), Refused::MoreThanTwoDecimals, List::Added, 0)
    }];
    assert_kept(
        &setup,
        changes,
        "c1",
        StoredRefusal {
            id: 1,
            connection: setup.connection.0,
            identifier: Some("t-1".to_owned()),
            account: Some("account-checking-1".to_owned()),
            amount_text: Some("12.345".to_owned()),
            posted_date: Some("9999-12-31".to_owned()),
            reason: "more_than_two_decimals".to_owned(),
            resolution: None,
        },
    );
}

/// An empty account identifier is no account: the transaction is kept as a refusal with no account.
#[test]
fn a_transaction_with_an_empty_account_identifier_is_kept_with_no_account() {
    let setup = setup();
    let mut unknown = posted("t-1", 100, "2026-12-01", "A");
    unknown.account_id = String::new();
    assert_kept(
        &setup,
        update(vec![unknown], vec![], &[], "c1"),
        "c1",
        StoredRefusal {
            id: 1,
            connection: setup.connection.0,
            identifier: Some("t-1".to_owned()),
            account: None,
            amount_text: Some("1.00".to_owned()),
            posted_date: Some("2026-12-01".to_owned()),
            reason: "unknown_account".to_owned(),
            resolution: None,
        },
    );
}

/// An empty transaction identifier is no identifier: the refusal is kept with none, and so cannot be resolved later.
#[test]
fn a_transaction_for_an_unknown_account_with_an_empty_identifier_is_kept_with_no_identifier() {
    let setup = setup();
    let mut unknown = posted("", 100, "2026-12-01", "A");
    unknown.account_id = "account-new-7".to_owned();
    assert_kept(
        &setup,
        update(vec![unknown], vec![], &[], "c1"),
        "c1",
        StoredRefusal {
            id: 1,
            connection: setup.connection.0,
            identifier: None,
            account: Some("account-new-7".to_owned()),
            amount_text: Some("1.00".to_owned()),
            posted_date: Some("2026-12-01".to_owned()),
            reason: "unknown_account".to_owned(),
            resolution: None,
        },
    );
}

#[test]
fn a_refusal_with_an_empty_identifier_and_account_is_kept_with_neither() {
    let setup = setup();
    let mut changes = update(vec![], vec![], &[], "c1");
    changes.refused = vec![Refusal {
        account_id: Some(String::new()),
        ..refusal(Some(""), Refused::Unreadable, List::Added, 0)
    }];
    assert_kept(
        &setup,
        changes,
        "c1",
        StoredRefusal {
            id: 1,
            connection: setup.connection.0,
            identifier: None,
            account: None,
            amount_text: Some("12.345".to_owned()),
            posted_date: Some("2026-12-01".to_owned()),
            reason: "unreadable".to_owned(),
            resolution: None,
        },
    );
}

/// The bank's latest word on a refused identifier resolves it: a readable copy is taken in and resolves it as readable, a removal resolves it as removed, and a new refusal resolves it as refused again and is kept open. Each resolution is journaled in the update's batch.
#[test]
fn a_later_update_resolves_a_refusal_by_the_bank_s_latest_word() {
    let setup = setup();
    let mut first = update(vec![], vec![], &[], "c1");
    first.refused = vec![
        refusal(Some("t-1"), Refused::MoreThanTwoDecimals, List::Added, 0),
        refusal(Some("t-2"), Refused::MoreThanTwoDecimals, List::Added, 0),
        refusal(Some("t-3"), Refused::Unreadable, List::Added, 0),
    ];
    setup.apply(first, 0);
    let entries_before = entries(path(&setup)).len();

    let mut second = update(
        vec![],
        vec![posted("t-1", 1234, "2026-12-01", "SHOP")],
        &["t-2"],
        "c2",
    );
    second.refused = vec![refusal(
        Some("t-3"),
        Refused::MoreThanTwoDecimals,
        List::Modified,
        1,
    )];
    let applied = setup.apply(second, 1);
    assert_eq!((applied.added, applied.refused), (1, 1));
    assert_eq!(
        refusal_states(&setup),
        [
            state_of(Some("t-1"), "more_than_two_decimals", Some("readable")),
            state_of(Some("t-2"), "more_than_two_decimals", Some("removed")),
            state_of(Some("t-3"), "unreadable", Some("refused_again")),
            state_of(Some("t-3"), "more_than_two_decimals", None),
        ]
    );
    assert_eq!(transactions(path(&setup)).len(), 1);
    assert_eq!(connection(path(&setup), setup.connection).cursor, "c2");
    let resolutions: Vec<Entry> = entries(path(&setup))
        .into_iter()
        .skip(entries_before)
        .filter(|entry| entry.record.0 == "refused_transaction_id")
        .map(|entry| (entry.record.1, entry.field, entry.old, entry.new))
        .collect();
    let resolved = |id: i64, how: &str| {
        (
            id,
            Some("resolution".to_owned()),
            None,
            Some(format!("\"{how}\"")),
        )
    };
    assert_eq!(resolutions.len(), 4, "{resolutions:?}");
    for expected in [
        resolved(1, "readable"),
        resolved(2, "removed"),
        resolved(3, "refused_again"),
    ] {
        assert!(
            resolutions.contains(&expected),
            "{expected:?} in {resolutions:?}"
        );
    }
    assert!(
        resolutions
            .iter()
            .any(|(id, field, _, _)| *id == 4 && field.is_none())
    );

    // A readable copy for an account the connection does not hold is refused again, not taken in.
    let mut moved = posted("t-3", 500, "2026-12-01", "SHOP");
    moved.account_id = "account-new-7".to_owned();
    setup.apply(update(vec![], vec![moved], &[], "c3"), 2);
    assert_eq!(
        refusal_states(&setup)[3..],
        [
            state_of(Some("t-3"), "more_than_two_decimals", Some("refused_again")),
            state_of(Some("t-3"), "unknown_account", None),
        ]
    );
}

/// Inside one update the bank's latest word decides, as two separate updates would end: a removal of an identifier wins over its refusal, a readable copy sent after a refusal of the same identifier wins over it, and a refusal sent after a readable copy is kept open beside the transaction taken in.
#[test]
fn inside_one_update_the_bank_s_latest_word_on_a_refused_identifier_decides() {
    let setup = setup();
    let mut changes = update(
        vec![
            posted("t-later", 100, "2026-12-01", "A"),
            posted("t-earlier", 200, "2026-12-01", "B"),
        ],
        vec![posted("t-modified", 300, "2026-12-01", "C")],
        &["t-removed"],
        "c1",
    );
    changes.refused = vec![
        refusal(
            Some("t-removed"),
            Refused::MoreThanTwoDecimals,
            List::Added,
            0,
        ),
        // Before `t-later`, the first readable added transaction.
        refusal(
            Some("t-later"),
            Refused::MoreThanTwoDecimals,
            List::Added,
            0,
        ),
        // After every added transaction, before the modified one of the same identifier.
        refusal(
            Some("t-modified"),
            Refused::MoreThanTwoDecimals,
            List::Added,
            2,
        ),
        // After `t-earlier`, in the modified list.
        refusal(
            Some("t-earlier"),
            Refused::MoreThanTwoDecimals,
            List::Modified,
            1,
        ),
    ];
    let applied = setup.apply(changes, 0);
    assert_eq!((applied.added, applied.refused), (3, 1));
    assert_eq!(
        refusal_states(&setup),
        [state_of(Some("t-earlier"), "more_than_two_decimals", None)]
    );
}

/// The modified list comes after the whole added list: a refusal before the first readable modified transaction is still later than a readable added copy of the same identifier, so it is kept.
#[test]
fn a_refusal_at_the_start_of_the_modified_list_is_later_than_an_added_copy() {
    let setup = setup();
    let mut changes = update(
        vec![posted("t-1", 100, "2026-12-01", "A")],
        vec![],
        &[],
        "c1",
    );
    changes.refused = vec![refusal(
        Some("t-1"),
        Refused::MoreThanTwoDecimals,
        List::Modified,
        0,
    )];
    let applied = setup.apply(changes, 0);
    assert_eq!((applied.added, applied.refused), (1, 1));
    assert_eq!(
        refusal_states(&setup),
        [state_of(Some("t-1"), "more_than_two_decimals", None)]
    );
}

/// A copy for an unknown account and a refused copy of one identifier: whichever the bank sent last is the one refusal kept.
#[test]
fn the_last_of_an_unknown_account_copy_and_a_refused_copy_is_the_one_kept() {
    for (place, reason) in [(1, "more_than_two_decimals"), (0, "unknown_account")] {
        let setup = setup();
        let mut unknown = posted("t-x", 100, "2026-12-01", "A");
        unknown.account_id = "account-new-7".to_owned();
        let mut changes = update(vec![unknown], vec![], &[], "c1");
        changes.refused = vec![refusal(
            Some("t-x"),
            Refused::MoreThanTwoDecimals,
            List::Added,
            place,
        )];
        let applied = setup.apply(changes, 0);
        assert_eq!(applied.refused, 1, "{reason}");
        assert_eq!(
            refusal_states(&setup),
            [state_of(Some("t-x"), reason, None)]
        );
    }
}

/// An update that only refuses writes a batch for its refusals; an update that resolves nothing and refuses nothing writes none.
#[test]
fn an_update_that_only_refuses_still_writes_its_batch() {
    let setup = setup();
    let mut changes = update(vec![], vec![], &[], "c1");
    changes.refused = vec![refusal(Some("t-1"), Refused::Unreadable, List::Added, 0)];
    assert!(setup.apply(changes, 0).batch.is_some());
    assert_eq!(
        setup.apply(update(vec![], vec![], &["t-9"], "c2"), 1).batch,
        None
    );
    assert_eq!(
        refusal_states(&setup),
        [state_of(Some("t-1"), "unreadable", None)]
    );
}

#[test]
fn a_correction_updates_the_held_transaction_and_journals_each_changed_fact() {
    let setup = setup();
    setup.apply(
        update(
            vec![posted("t-1", 7210, "2026-11-30", "GROCERY")],
            vec![],
            &[],
            "c1",
        ),
        0,
    );
    let mut corrected = posted("t-1", 7212, "2026-11-30", "GROCERY STORE");
    corrected.authorized_date = Some(day("2026-11-29"));
    let applied = setup.apply(update(vec![], vec![corrected], &[], "c2"), 1);
    assert_eq!((applied.added, applied.updated), (0, 1));

    let stored = transactions(path(&setup));
    assert_eq!(stored.len(), 1, "updated, not added");
    assert_eq!(stored[0].amount, 7212);
    assert_eq!(stored[0].description, "GROCERY STORE");
    assert_eq!(stored[0].authorized_date.as_deref(), Some("2026-11-29"));
    assert_eq!(links(path(&setup)).len(), 1);

    let batch = applied.batch.unwrap().0;
    let changed: Vec<_> = entries(path(&setup))
        .into_iter()
        .filter(|entry| entry.batch == batch)
        .map(|entry| (entry.record, entry.field.unwrap(), entry.old, entry.new))
        .collect();
    let record = ("transaction_id", stored[0].id.0);
    assert_eq!(
        changed,
        [
            (
                record,
                "amount".to_owned(),
                Some("7210".to_owned()),
                Some("7212".to_owned())
            ),
            (
                record,
                "authorized_date".to_owned(),
                None,
                Some("\"2026-11-29\"".to_owned())
            ),
            (
                record,
                "description".to_owned(),
                Some("\"GROCERY\"".to_owned()),
                Some("\"GROCERY STORE\"".to_owned())
            ),
        ]
    );
}

#[test]
fn a_removal_ends_only_this_connections_link_and_keeps_the_row() {
    let setup = setup();
    setup.apply(
        update(
            vec![posted("t-1", 500, "2026-12-01", "A")],
            vec![],
            &[],
            "c1",
        ),
        0,
    );
    let applied = setup.apply(update(vec![], vec![], &["t-1"], "c2"), 1);
    assert_eq!(applied.removed, 1);
    let stored = transactions(path(&setup));
    assert_eq!(stored.len(), 1, "the row is kept");
    assert!(!stored[0].counted, "no live source reports it");
    assert!(links(path(&setup))[0].removed);
    let journal = entries(path(&setup));
    let last = journal.last().unwrap();
    assert_eq!(last.record.0, "transaction_link_id");
    assert_eq!(last.field.as_deref(), Some("removed_at"));
    assert_eq!(last.new, Some(now(1).as_millisecond().to_string()));

    let again = setup.apply(update(vec![], vec![], &["t-1"], "c3"), 2);
    assert_eq!(
        again,
        Applied::default(),
        "a second removal changes nothing"
    );
}

#[test]
fn a_transaction_another_live_source_reports_stays_counted_after_a_removal() {
    let setup = setup();
    setup.apply(
        update(
            vec![posted("t-1", 500, "2026-12-01", "A")],
            vec![],
            &[],
            "c1",
        ),
        0,
    );
    let other = add_connection(path(&setup), "item-2", "sentinel-other-token");
    let id = transactions(path(&setup))[0].id;
    setup
        .raw()
        .execute(
            "INSERT INTO transaction_links (transaction_id, provider_connection_id, provider_account, source_identifier) VALUES (?1, ?2, 'account-other', 'other-1')",
            [id.0, other.0],
        )
        .unwrap();
    setup.apply(update(vec![], vec![], &["t-1"], "c2"), 1);
    assert!(transactions(path(&setup))[0].counted);
}

#[test]
fn a_removed_transaction_the_connection_reports_again_is_live_again() {
    let setup = setup();
    setup.apply(
        update(
            vec![posted("t-1", 500, "2026-12-01", "A")],
            vec![],
            &[],
            "c1",
        ),
        0,
    );
    setup.apply(update(vec![], vec![], &["t-1"], "c2"), 1);
    let applied = setup.apply(
        update(
            vec![],
            vec![posted("t-1", 500, "2026-12-01", "A")],
            &[],
            "c3",
        ),
        2,
    );
    assert_eq!(applied.updated, 1);
    assert!(!links(path(&setup))[0].removed);
    assert!(transactions(path(&setup))[0].counted);
}

#[test]
fn a_pending_transaction_is_stored_can_be_classified_and_is_not_counted() {
    let setup = setup();
    setup.apply(
        update(
            vec![pending("t-1", 2834, "2026-12-02", "COFFEE")],
            vec![],
            &[],
            "c1",
        ),
        0,
    );
    let stored = &transactions(path(&setup))[0];
    assert_eq!(stored.state, "pending");
    assert!(!stored.counted);
    let coffee = add_spending_category(path(&setup), "Test coffee");
    let batch = classify(path(&setup), stored.id, coffee);
    let stored = &transactions(path(&setup))[0];
    assert_eq!(
        (stored.category, stored.category_set_by),
        (Some(coffee), Some(batch))
    );
}

/// Stores a pending transaction `t-p` and classifies it, then returns its identifier, the category and the classify batch.
fn classified_pending(setup: &Setup) -> (TransactionId, i64, BatchId) {
    setup.apply(
        update(
            vec![pending("t-p", 2834, "2026-12-02", "COFFEE")],
            vec![],
            &[],
            "c1",
        ),
        0,
    );
    let id = transactions(path(setup))[0].id;
    let coffee = add_spending_category(path(setup), "Test coffee");
    let batch = classify(path(setup), id, coffee);
    (id, coffee, batch)
}

fn replacing(id: &str, pending_id: Option<&str>) -> Transaction {
    Transaction {
        pending_transaction_id: pending_id.map(str::to_owned),
        ..posted(id, 2834, "2026-12-03", "COFFEE SHOP")
    }
}

#[test]
fn a_posted_transaction_added_new_takes_the_pending_category_with_what_set_it() {
    let setup = setup();
    let (pending_id, coffee, classify_batch) = classified_pending(&setup);
    // Plaid removes the pending transaction and adds the posted one in the same update.
    let applied = setup.apply(
        update(
            vec![replacing("t-posted", Some("t-p"))],
            vec![],
            &["t-p"],
            "c2",
        ),
        1,
    );
    assert_eq!(
        (applied.added, applied.removed, applied.replaced_pending),
        (1, 1, 1)
    );

    let stored = transactions(path(&setup));
    let posted = &stored[1];
    assert_eq!(posted.replaced_pending, Some(pending_id));
    assert_eq!(posted.category, Some(coffee));
    assert_eq!(
        posted.category_set_by,
        Some(classify_batch),
        "journaled with the batch that first set it"
    );
    assert!(posted.counted);
    assert!(!stored[0].counted);

    let batch = applied.batch.unwrap().0;
    let tail: Vec<_> = entries(path(&setup))
        .into_iter()
        .filter(|entry| {
            entry.batch == batch
                && entry.record == ("transaction_id", posted.id.0)
                && entry.field.is_some()
        })
        .map(|entry| (entry.field.unwrap(), entry.old, entry.new.unwrap()))
        .collect();
    assert_eq!(tail.len(), 2, "{tail:?}");
    assert_eq!(tail[0].0, "replaced_pending");
    assert_eq!(tail[0].2, pending_id.0.to_string());
    assert_eq!(tail[1].0, "category");
    assert_eq!(tail[1].1, None);
    let carried: serde_json::Value = serde_json::from_str(&tail[1].2).unwrap();
    assert_eq!(
        carried,
        serde_json::json!({"category": coffee, "set_by": {"batch": classify_batch.0}, "carried_from": pending_id.0})
    );
}

#[test]
fn a_posted_transaction_already_held_keeps_its_category() {
    let setup = setup();
    let (_, _, _) = classified_pending(&setup);
    setup.apply(
        update(vec![replacing("t-posted", None)], vec![], &[], "c2"),
        1,
    );
    let held = transactions(path(&setup))[1].id;
    let groceries = add_spending_category(path(&setup), "Test groceries");
    let own_batch = classify(path(&setup), held, groceries);

    setup.apply(
        update(
            vec![],
            vec![replacing("t-posted", Some("t-p"))],
            &["t-p"],
            "c3",
        ),
        2,
    );
    let posted = &transactions(path(&setup))[1];
    assert_eq!(
        posted.replaced_pending,
        Some(transactions(path(&setup))[0].id)
    );
    assert_eq!(
        (posted.category, posted.category_set_by),
        (Some(groceries), Some(own_batch))
    );
}

#[test]
fn a_posted_transaction_already_held_with_no_category_takes_the_pending_one() {
    let setup = setup();
    let (_, coffee, classify_batch) = classified_pending(&setup);
    setup.apply(
        update(vec![replacing("t-posted", None)], vec![], &[], "c2"),
        1,
    );
    setup.apply(
        update(vec![], vec![replacing("t-posted", Some("t-p"))], &[], "c3"),
        2,
    );
    let posted = &transactions(path(&setup))[1];
    assert_eq!(
        (posted.category, posted.category_set_by),
        (Some(coffee), Some(classify_batch))
    );
}

#[test]
fn no_category_carries_to_a_posted_transaction_with_no_pending_identifier() {
    let setup = setup();
    classified_pending(&setup);
    let applied = setup.apply(
        update(vec![replacing("t-posted", None)], vec![], &["t-p"], "c2"),
        1,
    );
    assert_eq!(applied.replaced_pending, 0);
    let posted = &transactions(path(&setup))[1];
    assert_eq!((posted.category, posted.replaced_pending), (None, None));
}

#[test]
fn a_pending_identifier_the_engine_does_not_hold_links_nothing() {
    let setup = setup();
    let applied = setup.apply(
        update(
            vec![replacing("t-posted", Some("t-unknown"))],
            vec![],
            &["t-unknown"],
            "c1",
        ),
        0,
    );
    assert_eq!(
        (applied.added, applied.removed, applied.replaced_pending),
        (1, 0, 0)
    );
    assert_eq!(transactions(path(&setup))[0].replaced_pending, None);
}

#[test]
fn the_pending_link_is_made_once() {
    let setup = setup();
    classified_pending(&setup);
    let changes = || {
        update(
            vec![replacing("t-posted", Some("t-p"))],
            vec![],
            &["t-p"],
            "c2",
        )
    };
    setup.apply(changes(), 1);
    assert_eq!(setup.apply(changes(), 2), Applied::default());
}

#[test]
fn a_failure_while_applying_saves_nothing_not_even_the_bookmark() {
    let setup = setup();
    fail_links_to(path(&setup), "t-2");
    let changes = || {
        update(
            vec![
                posted("t-1", 100, "2026-12-01", "A"),
                posted("t-2", 200, "2026-12-01", "B"),
            ],
            vec![],
            &[],
            "cursor-1",
        )
    };
    let before = batches(path(&setup)).len();
    assert!(setup.try_apply(changes(), 0).is_err());
    assert!(transactions(path(&setup)).is_empty());
    assert_eq!(batches(path(&setup)).len(), before);
    let stored = connection(path(&setup), setup.connection);
    assert_eq!((stored.cursor.as_str(), stored.last_ok_at), ("", None));

    stop_failing_links(path(&setup));
    assert_eq!(setup.apply(changes(), 1).added, 2);
}

#[test]
fn an_update_fetched_from_a_bookmark_no_longer_stored_saves_nothing() {
    let setup = setup();
    setup.apply(
        update(
            vec![posted("t-1", 100, "2026-12-01", "A")],
            vec![],
            &[],
            "c1",
        ),
        0,
    );
    // As after a restore that replaced the database while the update was fetched: the stored bookmark is not the one the fetch began from.
    let stale = setup.apply_from(
        "c0",
        update(
            vec![posted("t-2", 200, "2026-12-01", "B")],
            vec![],
            &[],
            "c2",
        ),
        1,
    );
    assert!(stale.is_err());
    assert_eq!(transactions(path(&setup)).len(), 1);
    assert_eq!(connection(path(&setup), setup.connection).cursor, "c1");
}

#[test]
fn an_update_fetched_for_another_provider_connection_under_the_same_identifier_saves_nothing() {
    let setup = setup();
    // As after a restore that put another provider connection, with an empty bookmark, under the identifier the fetch began for.
    let other = setup.apply_as(
        "item-2",
        "",
        update(
            vec![posted("t-1", 100, "2026-12-01", "A")],
            vec![],
            &[],
            "c1",
        ),
        0,
    );
    assert!(other.is_err());
    assert!(transactions(path(&setup)).is_empty());
    assert_eq!(connection(path(&setup), setup.connection).cursor, "");
}

#[test]
fn a_connection_the_provider_no_longer_knows_is_removed_with_its_accounts_closed_and_its_links_live()
 {
    let setup = setup();
    setup.apply(
        update(
            vec![posted("t-1", 500, "2026-12-01", "A")],
            vec![],
            &[],
            "c1",
        ),
        0,
    );
    let batch = setup
        .database
        .remove_gone_connection(setup.connection, now(1))
        .blocking_recv()
        .unwrap()
        .unwrap();
    assert!(batch.is_some());
    assert_eq!(
        connection(path(&setup), setup.connection).removed_at,
        Some(now(1).as_millisecond())
    );
    assert!(account_closed(path(&setup), setup.account));
    assert!(!links(path(&setup))[0].removed, "its links stay live");
    assert!(transactions(path(&setup))[0].counted);
    let last = batches(path(&setup));
    let last = last.last().unwrap();
    assert_eq!(
        (last.actor.as_str(), last.operation.as_str()),
        ("engine", "provider_sync")
    );
    let records: Vec<_> = entries(path(&setup))
        .into_iter()
        .filter(|entry| entry.batch == batch.unwrap().0)
        .map(|entry| (entry.record, entry.field.unwrap()))
        .collect();
    assert_eq!(
        records,
        [
            (
                ("provider_connection_id", setup.connection.0),
                "removed_at".to_owned()
            ),
            (("account_id", setup.account.0), "closed".to_owned()),
        ]
    );

    let again = setup
        .database
        .remove_gone_connection(setup.connection, now(2))
        .blocking_recv()
        .unwrap()
        .unwrap();
    assert_eq!(again, None);
    assert!(
        setup
            .database
            .read(|reader| reader.connections_to_poll())
            .blocking_recv()
            .unwrap()
            .unwrap()
            .is_empty()
    );
}

/// The count of transactions on the overview's pending line.
fn pending_line(setup: &Setup) -> i64 {
    setup
        .raw()
        .query_row(
            "SELECT count(*) FROM live_pending_transactions",
            [],
            |row| row.get(0),
        )
        .unwrap()
}

/// The (record, field) of each journal entry of the latest batch.
fn latest_entries(setup: &Setup) -> Vec<((&'static str, i64), String)> {
    let latest = i64::try_from(batches(path(setup)).len()).unwrap();
    entries(path(setup))
        .into_iter()
        .filter(|entry| entry.batch == latest)
        .map(|entry| (entry.record, entry.field.unwrap()))
        .collect()
}

#[test]
fn removing_a_connection_ends_its_links_to_pending_transactions_in_the_removal_batch_and_keeps_the_rest()
 {
    let setup = setup();
    let (pending_id, coffee, classify_batch) = classified_pending(&setup);
    setup.apply(
        update(
            vec![posted("t-1", 500, "2026-12-01", "A")],
            vec![],
            &[],
            "c2",
        ),
        1,
    );
    assert_eq!(pending_line(&setup), 1);

    let removed = setup
        .database
        .remove_connection(setup.connection, now(2))
        .blocking_recv()
        .unwrap()
        .unwrap();
    assert!(removed);
    assert_eq!(
        pending_line(&setup),
        0,
        "a removed connection can never post it"
    );
    let stored = links(path(&setup));
    assert!(stored[0].removed, "the pending transaction's link ends");
    assert!(
        !stored[1].removed,
        "the posted transaction's link stays live"
    );
    assert_eq!(
        latest_entries(&setup),
        [
            (
                ("provider_connection_id", setup.connection.0),
                "removed_at".to_owned()
            ),
            (("transaction_link_id", 1), "removed_at".to_owned()),
            (("account_id", setup.account.0), "closed".to_owned()),
        ]
    );
    let held = transactions(path(&setup));
    assert_eq!(held[0].id, pending_id);
    assert_eq!(
        (held[0].category, held[0].category_set_by),
        (Some(coffee), Some(classify_batch)),
        "the pending row keeps its category"
    );
    assert!(held[1].counted, "the posted transaction stays counted");

    let batches_before = batches(path(&setup)).len();
    let again = setup
        .database
        .remove_connection(setup.connection, now(3))
        .blocking_recv()
        .unwrap()
        .unwrap();
    assert!(!again);
    assert_eq!(batches(path(&setup)).len(), batches_before);
    assert_eq!(links(path(&setup)), stored);
}

#[test]
fn a_connection_the_provider_no_longer_knows_ends_its_links_to_pending_transactions() {
    let setup = setup();
    setup.apply(
        update(
            vec![pending("t-p", 999, "2026-12-03", "SHOP")],
            vec![],
            &[],
            "c1",
        ),
        0,
    );
    let work_queue = |setup: &Setup| -> i64 {
        setup
            .raw()
            .query_row("SELECT count(*) FROM work_queue", [], |row| row.get(0))
            .unwrap()
    };
    assert_eq!((pending_line(&setup), work_queue(&setup)), (1, 1));
    let batch = setup
        .database
        .remove_gone_connection(setup.connection, now(1))
        .blocking_recv()
        .unwrap()
        .unwrap();
    assert!(batch.is_some());
    assert_eq!(
        (pending_line(&setup), work_queue(&setup)),
        (0, 0),
        "it leaves the pending line and the work queue"
    );
    assert!(links(path(&setup))[0].removed);
    assert!(
        latest_entries(&setup).contains(&(("transaction_link_id", 1), "removed_at".to_owned()))
    );
}

#[test]
fn the_poll_lists_each_connection_not_removed_with_its_token_and_bookmark() {
    let setup = setup();
    let other = add_connection(path(&setup), "item-2", "sentinel-other-token");
    setup.apply(update(vec![], vec![], &[], "cursor-7"), 0);
    let polled = setup
        .database
        .read(|reader| reader.connections_to_poll())
        .blocking_recv()
        .unwrap()
        .unwrap();
    let listed: Vec<_> = polled
        .iter()
        .map(|connection| {
            (
                connection.id,
                connection.access_token.expose().to_owned(),
                connection.cursor.clone(),
            )
        })
        .collect();
    assert_eq!(
        listed,
        [
            (setup.connection, TOKEN.to_owned(), "cursor-7".to_owned()),
            (other, "sentinel-other-token".to_owned(), String::new()),
        ]
    );
    assert!(!format!("{polled:?}").contains("sentinel"));
}

#[test]
fn a_sync_error_is_kept_until_the_next_success() {
    let setup = setup();
    setup
        .database
        .record_sync_error(
            setup.connection,
            "the bank connection needs the owner to sign in again".to_owned(),
            now(0),
        )
        .blocking_recv()
        .unwrap()
        .unwrap();
    let stored = connection(path(&setup), setup.connection);
    assert_eq!(
        stored.last_error.as_deref(),
        Some("the bank connection needs the owner to sign in again")
    );
    assert_eq!(stored.last_ok_at, None);
    setup.apply(update(vec![], vec![], &[], "c1"), 1);
    assert_eq!(connection(path(&setup), setup.connection).last_error, None);
}

#[test]
fn the_history_reads_a_sync_and_never_shows_its_bank_text() {
    let setup = setup();
    setup.apply(
        update(
            vec![posted("t-1", 500, "2026-12-01", "SECRET MERCHANT")],
            vec![],
            &[],
            "c1",
        ),
        0,
    );
    setup.apply(
        update(
            vec![],
            vec![posted("t-1", 500, "2026-12-01", "SECRET MERCHANT 2")],
            &["t-9"],
            "c2",
        ),
        1,
    );
    let history = setup
        .database
        .read(|reader| reader.history(&crate::storage::HistoryFilter::default(), None, 100))
        .blocking_recv()
        .unwrap()
        .unwrap();
    // The three entries of the two syncs, and the connection the test set up, a batch with no entry.
    assert_eq!(history.len(), 4);
    let shown = serde_json::to_string(&history).unwrap();
    assert!(!shown.contains("SECRET MERCHANT"), "{shown}");
    assert!(shown.contains("\"transaction\":"), "{shown}");
}

#[test]
fn no_journal_entry_holds_the_access_token() {
    let setup = setup();
    setup.apply(
        update(
            vec![posted("t-1", 500, "2026-12-01", "A")],
            vec![],
            &["t-1"],
            "c1",
        ),
        0,
    );
    setup
        .database
        .remove_gone_connection(setup.connection, now(1))
        .blocking_recv()
        .unwrap()
        .unwrap();
    for entry in entries(path(&setup)) {
        let printed = format!("{entry:?}");
        assert!(!printed.contains(TOKEN), "{printed}");
    }
}

// The schema's rules for these tables.

fn refused(conn: &Connection, sql: &str) {
    assert!(conn.execute_batch(sql).is_err(), "accepted: {sql}");
}

#[test]
fn transactions_links_and_connections_are_never_deleted() {
    let setup = setup();
    setup.apply(
        update(
            vec![posted("t-1", 500, "2026-12-01", "A")],
            vec![],
            &[],
            "c1",
        ),
        0,
    );
    let conn = setup.raw();
    conn.pragma_update(None, "foreign_keys", true).unwrap();
    refused(&conn, "DELETE FROM transaction_links");
    refused(&conn, "DELETE FROM transactions");
    refused(&conn, "DELETE FROM provider_connections");
}

#[test]
fn a_link_keeps_what_it_joins_and_its_identifier_is_unique_within_its_source() {
    let setup = setup();
    setup.apply(
        update(
            vec![
                posted("t-1", 500, "2026-12-01", "A"),
                posted("t-2", 600, "2026-12-01", "B"),
            ],
            vec![],
            &[],
            "c1",
        ),
        0,
    );
    let conn = setup.raw();
    refused(
        &conn,
        "UPDATE transaction_links SET source_identifier = 't-9' WHERE id = 1",
    );
    refused(
        &conn,
        "UPDATE transaction_links SET transaction_id = 2 WHERE id = 1",
    );
    refused(
        &conn,
        "INSERT INTO transaction_links (transaction_id, provider_connection_id, provider_account, source_identifier) VALUES (2, 1, 'account-checking-1', 't-1')",
    );
    refused(
        &conn,
        "INSERT INTO transaction_links (transaction_id, provider_connection_id, provider_account, source_identifier) VALUES (1, 1, 'account-checking-1', 't-3')",
    );
    refused(
        &conn,
        "INSERT INTO transaction_links (transaction_id, provider_connection_id, provider_account, source_identifier) VALUES (1, NULL, 'account-checking-1', 't-4')",
    );
    refused(
        &conn,
        "INSERT INTO transaction_links (transaction_id, provider_connection_id, provider_account, source_identifier) VALUES (1, 1, 'account-checking-1', NULL)",
    );
}

#[test]
fn an_ended_link_leaves_its_identifier_and_its_transaction_free_for_a_live_link_of_the_same_source()
{
    let setup = setup();
    setup.apply(
        update(
            vec![posted("t-1", 500, "2026-12-01", "A")],
            vec![],
            &[],
            "c1",
        ),
        0,
    );
    let conn = setup.raw();
    conn.execute_batch(
        "UPDATE transaction_links SET removed_at = 1 WHERE id = 1;
         INSERT INTO transaction_links (transaction_id, provider_connection_id, provider_account, source_identifier) VALUES (1, 1, 'account-checking-1', 't-1');",
    )
    .unwrap();
    refused(
        &conn,
        "INSERT INTO transaction_links (transaction_id, provider_connection_id, provider_account, source_identifier) VALUES (1, 1, 'account-checking-1', 't-2')",
    );
    refused(
        &conn,
        "UPDATE transaction_links SET removed_at = NULL WHERE id = 1",
    );
}

#[test]
fn a_transaction_with_a_category_names_what_set_it() {
    let setup = setup();
    setup.apply(
        update(
            vec![posted("t-1", 500, "2026-12-01", "A")],
            vec![],
            &[],
            "c1",
        ),
        0,
    );
    let category = add_spending_category(path(&setup), "Test coffee");
    let conn = setup.raw();
    refused(
        &conn,
        &format!("UPDATE transactions SET category_id = {category}"),
    );
    refused(
        &conn,
        "UPDATE transactions SET category_set_by_batch_id = 1",
    );
    refused(&conn, "UPDATE transactions SET amount = 1.5");
    refused(&conn, "UPDATE transactions SET posted_date = '12/01/2026'");
    refused(&conn, "UPDATE transactions SET state = 'removed'");
}

#[test]
fn a_connection_keeps_its_facts_and_records_its_removal_once() {
    let setup = setup();
    let conn = setup.raw();
    refused(
        &conn,
        "UPDATE provider_connections SET provider_item = 'item-9'",
    );
    refused(
        &conn,
        "UPDATE provider_connections SET environment = 'production'",
    );
    refused(
        &conn,
        "UPDATE provider_connections SET environment = 'development'",
    );
    conn.execute_batch("UPDATE provider_connections SET removed_at = 5")
        .unwrap();
    refused(&conn, "UPDATE provider_connections SET removed_at = 6");
    refused(&conn, "UPDATE provider_connections SET removed_at = NULL");
}

// The journal property of ADR-0026 decision 3: every change has its journal entry, in the same transaction.

/// One generated change from the provider, over a few transaction identifiers.
#[derive(Clone, Debug)]
enum Change {
    Add {
        id: u8,
        amount: i64,
        day: u8,
        pending: bool,
    },
    Modify {
        id: u8,
        amount: i64,
        day: u8,
    },
    Remove {
        id: u8,
    },
}

fn change() -> impl Strategy<Value = Change> {
    prop_oneof![
        (0_u8..4, -500_i64..500, 1_u8..4, any::<bool>()).prop_map(|(id, amount, day, pending)| {
            Change::Add {
                id,
                amount,
                day,
                pending,
            }
        }),
        (0_u8..4, -500_i64..500, 1_u8..4).prop_map(|(id, amount, day)| Change::Modify {
            id,
            amount,
            day
        }),
        (0_u8..4).prop_map(|id| Change::Remove { id }),
    ]
}

/// The row of each transaction, keyed by transaction, and every link in the order stored, as replaying the journal gives them.
fn replay(path: &Path) -> (BTreeMap<i64, serde_json::Value>, Vec<StoredLink>) {
    let mut rows = BTreeMap::new();
    let mut links = BTreeMap::new();
    for entry in entries(path) {
        let new = entry
            .new
            .as_deref()
            .map(|text| serde_json::from_str::<serde_json::Value>(text).unwrap());
        match (entry.record, entry.field.as_deref()) {
            (("transaction_id", id), None) => {
                rows.insert(id, new.unwrap());
            }
            (("transaction_id", id), Some(field)) => {
                rows.get_mut(&id).unwrap()[field] = new.unwrap_or(serde_json::Value::Null);
            }
            (("transaction_link_id", link), None) => {
                let row = new.unwrap();
                links.insert(
                    link,
                    StoredLink {
                        transaction: TransactionId(row["transaction"].as_i64().unwrap()),
                        connection: ConnectionId(row["provider_connection"].as_i64().unwrap()),
                        identifier: row["source_identifier"].as_str().unwrap().to_owned(),
                        removed: false,
                    },
                );
            }
            (("transaction_link_id", link), Some("removed_at")) => {
                links.get_mut(&link).unwrap().removed = new.is_some();
            }
            other => panic!("unexpected entry {other:?}"),
        }
    }
    (rows, links.into_values().collect())
}

/// The row of each transaction, keyed by transaction, and every link in the order stored, as stored.
fn stored(path: &Path) -> (BTreeMap<i64, serde_json::Value>, Vec<StoredLink>) {
    let rows = transactions(path)
        .into_iter()
        .map(|row| {
            let value = serde_json::json!({
                "account": row.account.0,
                "amount": row.amount,
                "posted_date": row.posted_date,
                "authorized_date": row.authorized_date,
                "description": row.description,
                "state": row.state,
            });
            (row.id.0, value)
        })
        .collect();
    (rows, links(path))
}

/// Applies `updates` in order and checks after each that replaying the journal gives what is stored.
fn check_replay(updates: Vec<Vec<Change>>) {
    let setup = setup();
    for (minute, changes) in (0_i64..).zip(updates) {
        let mut next = update(vec![], vec![], &[], &format!("c{minute}"));
        for change in changes {
            match change {
                Change::Add {
                    id,
                    amount,
                    day,
                    pending,
                } => {
                    let mut transaction = posted(
                        &format!("t-{id}"),
                        amount,
                        &format!("2026-12-0{day}"),
                        &format!("T{id}"),
                    );
                    transaction.pending = pending;
                    next.added.push(transaction);
                }
                Change::Modify { id, amount, day } => next.modified.push(posted(
                    &format!("t-{id}"),
                    amount,
                    &format!("2026-12-0{day}"),
                    &format!("T{id}"),
                )),
                Change::Remove { id } => next.removed.push(Removed {
                    transaction_id: format!("t-{id}"),
                }),
            }
        }
        setup.apply(next, minute);
        assert_eq!(replay(path(&setup)), stored(path(&setup)));
    }
}

#[test]
fn a_purchase_sent_again_under_a_new_identifier_has_its_journal_entries() {
    check_replay(vec![
        vec![Change::Modify {
            id: 1,
            amount: -204,
            day: 2,
        }],
        vec![
            Change::Remove { id: 1 },
            Change::Modify {
                id: 0,
                amount: -204,
                day: 2,
            },
        ],
    ]);
}

#[test]
fn a_purchase_sent_again_under_its_first_identifier_has_its_journal_entries() {
    let sent = |id| Change::Modify {
        id,
        amount: -204,
        day: 2,
    };
    check_replay(vec![
        vec![sent(1)],
        vec![Change::Remove { id: 1 }, sent(0)],
        vec![Change::Remove { id: 0 }, sent(1)],
    ]);
}

proptest! {
    #![proptest_config(crate::proptest_cases::config(48))]

    #[test]
    fn every_change_from_the_provider_has_its_journal_entry(updates in prop::collection::vec(prop::collection::vec(change(), 0..5), 1..5)) {
        check_replay(updates);
    }
}

// Rules on arrival (ADR-0004 decision 1, ADR-0023 decision 28).

/// The value of the `category` journal entry of `transaction` in `batch`.
fn category_entry(setup: &Setup, batch: BatchId, transaction: TransactionId) -> serde_json::Value {
    let entry = entries(path(setup))
        .into_iter()
        .find(|entry| {
            entry.batch == batch.0
                && entry.record == ("transaction_id", transaction.0)
                && entry.field.as_deref() == Some("category")
        })
        .unwrap();
    assert_eq!(entry.old, None);
    serde_json::from_str(&entry.new.unwrap()).unwrap()
}

#[test]
fn a_new_transaction_takes_the_category_of_the_rule_it_matches_in_the_sync_batch() {
    let setup = setup();
    let coffee = add_spending_category(path(&setup), "Test coffee");
    let rule = add_rule(path(&setup), "starbucks", coffee);
    let applied = setup.apply(
        update(
            vec![posted(
                "t-1",
                645,
                "2026-12-01",
                "SQ *STAR\u{200b}BUCKS   STORE 12",
            )],
            vec![],
            &[],
            "c1",
        ),
        0,
    );
    let stored = &transactions(path(&setup))[0];
    assert_eq!(
        (
            stored.category,
            stored.category_set_by,
            stored.category_set_by_rule
        ),
        (Some(coffee), None, Some(rule))
    );
    let batch = applied.batch.unwrap();
    assert_eq!(batches(path(&setup)).last().unwrap().actor, "engine");
    assert_eq!(
        category_entry(&setup, batch, stored.id),
        serde_json::json!({"category": coffee, "set_by": {"rule": rule.0}})
    );
}

#[test]
fn the_longest_matching_rule_wins_and_on_a_tie_the_older_one() {
    let setup = setup();
    let coffee = add_spending_category(path(&setup), "Test coffee");
    let travel = add_spending_category(path(&setup), "Test travel");
    let dining = add_spending_category(path(&setup), "Test dining");
    let short = add_rule(path(&setup), "air", travel);
    let long = add_rule(path(&setup), "airport cafe", coffee);
    let older = add_rule(path(&setup), "bistro", dining);
    let _newer = add_rule(path(&setup), "LE BIS", travel);
    setup.apply(
        update(
            vec![
                posted("t-1", 900, "2026-12-01", "AIRPORT CAFE GATE 4"),
                posted("t-2", 900, "2026-12-01", "AIR CANADA"),
                posted("t-3", 900, "2026-12-01", "LE BISTRO"),
            ],
            vec![],
            &[],
            "c1",
        ),
        0,
    );
    let stored = transactions(path(&setup));
    let set_by: Vec<_> = stored.iter().map(|t| t.category_set_by_rule).collect();
    assert_eq!(set_by, [Some(long), Some(short), Some(older)]);
}

#[test]
fn a_new_transaction_matches_a_rule_ignoring_case_sharp_s_repeated_spaces_and_hidden_characters() {
    let setup = setup();
    let coffee = add_spending_category(path(&setup), "Test coffee");
    let travel = add_spending_category(path(&setup), "Test travel");
    let older = add_rule(path(&setup), "cafebar", coffee);
    let street = add_rule(path(&setup), "Stra\u{df}e", travel);
    setup.apply(
        update(
            vec![
                posted("t-1", 900, "2026-12-01", "HAUPTSTRA\u{1e9e}E 5"),
                posted("t-2", 900, "2026-12-01", "STRA\u{200b}SSE   9"),
                posted("t-3", 900, "2026-12-01", "stra  sse 4"),
                posted("t-4", 900, "2026-12-01", "CAFEBAR STRASSE"),
                posted("t-5", 900, "2026-12-01", "NOTHING HERE"),
            ],
            vec![],
            &[],
            "c1",
        ),
        0,
    );
    let set_by: Vec<_> = transactions(path(&setup))
        .iter()
        .map(|t| t.category_set_by_rule)
        .collect();
    assert_eq!(
        set_by,
        [Some(street), Some(street), None, Some(older), None]
    );
}

#[test]
fn a_new_pending_transaction_takes_the_rule_and_its_posted_version_carries_it() {
    let setup = setup();
    let coffee = add_spending_category(path(&setup), "Test coffee");
    let rule = add_rule(path(&setup), "coffee", coffee);
    setup.apply(
        update(
            vec![pending("t-p", 2834, "2026-12-02", "COFFEE")],
            vec![],
            &[],
            "c1",
        ),
        0,
    );
    let pending_id = transactions(path(&setup))[0].id;
    assert_eq!(
        transactions(path(&setup))[0].category_set_by_rule,
        Some(rule)
    );
    let applied = setup.apply(
        update(
            vec![replacing("t-posted", Some("t-p"))],
            vec![],
            &["t-p"],
            "c2",
        ),
        1,
    );
    let posted = &transactions(path(&setup))[1];
    assert_eq!(
        (
            posted.category,
            posted.category_set_by,
            posted.category_set_by_rule
        ),
        (Some(coffee), None, Some(rule))
    );
    assert_eq!(
        category_entry(&setup, applied.batch.unwrap(), posted.id),
        serde_json::json!({"category": coffee, "set_by": {"rule": rule.0}, "carried_from": pending_id.0})
    );
}

#[test]
fn a_posted_transaction_keeps_the_pending_category_before_any_rule_runs() {
    let setup = setup();
    let (_, coffee, classify_batch) = classified_pending(&setup);
    let travel = add_spending_category(path(&setup), "Test travel");
    add_rule(path(&setup), "coffee shop", travel);
    setup.apply(
        update(
            vec![replacing("t-posted", Some("t-p"))],
            vec![],
            &["t-p"],
            "c2",
        ),
        1,
    );
    let posted = &transactions(path(&setup))[1];
    assert_eq!(
        (
            posted.category,
            posted.category_set_by,
            posted.category_set_by_rule
        ),
        (Some(coffee), Some(classify_batch), None)
    );
}

#[test]
fn rules_run_only_on_new_transactions_and_only_rules_in_force() {
    let setup = setup();
    setup.apply(
        update(
            vec![posted("t-1", 500, "2026-12-01", "BOOKSHOP")],
            vec![],
            &[],
            "c1",
        ),
        0,
    );
    let books = add_spending_category(path(&setup), "Test books");
    add_rule(path(&setup), "bookshop", books);
    let undone = add_rule(path(&setup), "news", books);
    undo_rule(path(&setup), undone);
    setup.apply(
        update(
            vec![posted("t-2", 300, "2026-12-02", "NEWSAGENT")],
            vec![posted("t-1", 510, "2026-12-01", "BOOKSHOP")],
            &[],
            "c2",
        ),
        1,
    );
    let stored = transactions(path(&setup));
    assert_eq!((stored[0].category, stored[1].category), (None, None));
}

#[test]
fn a_category_names_exactly_one_of_a_batch_or_a_rule() {
    let setup = setup();
    setup.apply(
        update(
            vec![posted("t-1", 500, "2026-12-01", "A")],
            vec![],
            &[],
            "c1",
        ),
        0,
    );
    let category = add_spending_category(path(&setup), "Test coffee");
    let rule = add_rule(path(&setup), "coffee", category);
    let conn = setup.raw();
    refused(
        &conn,
        &format!(
            "UPDATE transactions SET category_id = {category}, category_set_by_batch_id = 1, category_set_by_rule_id = {}",
            rule.0
        ),
    );
    refused(
        &conn,
        &format!(
            "UPDATE transactions SET category_set_by_rule_id = {}",
            rule.0
        ),
    );
    conn.execute_batch(&format!(
        "UPDATE transactions SET category_id = {category}, category_set_by_rule_id = {}",
        rule.0
    ))
    .unwrap();
}

const LOGIN_REQUIRED: &str = "the bank connection needs the owner to sign in again";

#[test]
fn a_connection_that_needs_repair_keeps_when_that_was_first_learned_until_an_update_succeeds() {
    let setup = setup();
    for minute in [1, 2] {
        setup
            .database
            .record_repair_needed(setup.connection, LOGIN_REQUIRED.to_owned(), now(minute))
            .blocking_recv()
            .unwrap()
            .unwrap();
    }
    assert_eq!(
        repair_times(path(&setup), setup.connection),
        (Some(now(1).as_millisecond()), None)
    );
    assert_eq!(
        connection(path(&setup), setup.connection)
            .last_error
            .as_deref(),
        Some(LOGIN_REQUIRED)
    );
    assert_eq!(
        batches(path(&setup)).len(),
        1,
        "bookkeeping writes no batch"
    );
    setup.apply(update(vec![], vec![], &[], "c1"), 3);
    assert_eq!(repair_times(path(&setup), setup.connection), (None, None));
    assert_eq!(connection(path(&setup), setup.connection).last_error, None);
}

/// When the connection's own sync last failed, as the poll reads it.
fn failed_at(setup: &Setup) -> Option<i64> {
    setup
        .database
        .read(|reader| reader.connections_to_poll())
        .blocking_recv()
        .unwrap()
        .unwrap()
        .into_iter()
        .find(|polled| polled.id == setup.connection)
        .unwrap()
        .poll_failed_at
}

#[test]
fn a_failed_sync_keeps_when_the_connection_last_failed_until_an_update_succeeds() {
    let setup = setup();
    for minute in [2, 4] {
        setup
            .database
            .record_sync_error(setup.connection, "the bank failed".to_owned(), now(minute))
            .blocking_recv()
            .unwrap()
            .unwrap();
        assert_eq!(failed_at(&setup), Some(now(minute).as_millisecond()));
    }
    setup.apply(update(vec![], vec![], &[], "c1"), 5);
    assert_eq!(failed_at(&setup), None);
}

#[test]
fn a_connection_that_needs_repair_keeps_when_its_sync_last_failed_until_an_update_succeeds() {
    let setup = setup();
    for minute in [1, 2] {
        setup
            .database
            .record_repair_needed(setup.connection, LOGIN_REQUIRED.to_owned(), now(minute))
            .blocking_recv()
            .unwrap()
            .unwrap();
        assert_eq!(failed_at(&setup), Some(now(minute).as_millisecond()));
    }
    setup.apply(update(vec![], vec![], &[], "c1"), 3);
    assert_eq!(failed_at(&setup), None);
}

#[test]
fn the_owner_removes_a_connection_in_one_owner_batch_that_closes_its_accounts_and_keeps_its_links_live()
 {
    let setup = setup();
    setup.apply(
        update(
            vec![posted("t-1", 500, "2026-12-01", "A")],
            vec![],
            &[],
            "c1",
        ),
        0,
    );
    let removed = setup
        .database
        .remove_connection(setup.connection, now(1))
        .blocking_recv()
        .unwrap()
        .unwrap();
    assert!(removed);
    assert_eq!(
        connection(path(&setup), setup.connection).removed_at,
        Some(now(1).as_millisecond())
    );
    assert!(account_closed(path(&setup), setup.account));
    assert!(!links(path(&setup))[0].removed, "its links stay live");
    assert!(transactions(path(&setup))[0].counted);
    let made = batches(path(&setup));
    let last = made.last().unwrap();
    assert_eq!(
        (last.actor.as_str(), last.operation.as_str()),
        ("owner", "remove_connection")
    );
    let batch = i64::try_from(made.len()).unwrap();
    let records: Vec<_> = entries(path(&setup))
        .into_iter()
        .filter(|entry| entry.batch == batch)
        .map(|entry| (entry.record, entry.field.unwrap()))
        .collect();
    assert_eq!(
        records,
        [
            (
                ("provider_connection_id", setup.connection.0),
                "removed_at".to_owned()
            ),
            (("account_id", setup.account.0), "closed".to_owned()),
        ]
    );
    for entry in entries(path(&setup)) {
        let text = format!("{:?} {:?} {:?}", entry.field, entry.old, entry.new);
        assert!(!text.contains("sentinel"), "{text}");
    }

    let again = setup
        .database
        .remove_connection(setup.connection, now(2))
        .blocking_recv()
        .unwrap()
        .unwrap();
    assert!(!again, "a second remove changes nothing");
    assert_eq!(batches(path(&setup)).len(), made.len());
    assert!(
        setup
            .database
            .read(|reader| reader.connections_to_poll())
            .blocking_recv()
            .unwrap()
            .unwrap()
            .is_empty(),
        "polling stops"
    );
}

#[test]
fn removing_a_connection_ends_its_waiting_repair_so_a_connect_can_start() {
    let setup = setup();
    let new = |kind| crate::storage::NewSignIn {
        kind,
        link_token: crate::secret::Secret::new("sentinel-link-token".to_owned()),
        url: crate::secret::Secret::new("https://hosted.plaid.example/link/1".to_owned()),
        expires_at: now(30),
        now: now(0),
    };
    let (repair, made) = setup
        .database
        .start_sign_in(new(crate::storage::SignInKind::Repair(setup.connection)))
        .blocking_recv()
        .unwrap()
        .unwrap();
    assert!(made);
    assert!(
        setup
            .database
            .remove_connection(setup.connection, now(1))
            .blocking_recv()
            .unwrap()
            .unwrap()
    );
    let read = setup
        .database
        .read(move |reader| reader.sign_in(repair.id))
        .blocking_recv()
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(read.state, crate::storage::SignInState::Cancelled);
    let (_, made) = setup
        .database
        .start_sign_in(new(crate::storage::SignInKind::Connect))
        .blocking_recv()
        .unwrap()
        .unwrap();
    assert!(made, "no open sign-in blocks a connect");
}

#[test]
fn removing_a_connection_that_does_not_exist_is_refused_and_saves_nothing() {
    let setup = setup();
    let error = setup
        .database
        .remove_connection(ConnectionId(99), now(1))
        .blocking_recv()
        .unwrap()
        .unwrap_err();
    assert!(
        matches!(error, crate::storage::StorageError::ConnectionNotFound),
        "{error}"
    );
    assert_eq!(batches(path(&setup)).len(), 1);
}

#[test]
fn recording_an_error_or_a_repair_of_a_connection_that_does_not_exist_is_refused() {
    let setup = setup();
    let missing = ConnectionId(99);
    let error = setup
        .database
        .record_sync_error(missing, "item_error".to_owned(), now(1));
    let repair =
        setup
            .database
            .record_repair_needed(missing, "ITEM_LOGIN_REQUIRED".to_owned(), now(1));
    for recorded in [error, repair] {
        let refused = recorded.blocking_recv().unwrap().unwrap_err();
        assert!(
            matches!(refused, crate::storage::StorageError::Internal(_)),
            "{refused}"
        );
    }
}

#[test]
fn a_connection_s_token_is_read_with_whether_it_was_removed() {
    let setup = setup();
    let read = |id: ConnectionId| {
        setup
            .database
            .read(move |reader| reader.connection_token(id))
            .blocking_recv()
            .unwrap()
            .unwrap()
    };
    let held = read(setup.connection).unwrap();
    assert_eq!(held.access_token.expose(), TOKEN);
    assert!(!held.removed);
    assert!(!format!("{held:?}").contains("sentinel"));
    setup
        .database
        .remove_gone_connection(setup.connection, now(1))
        .blocking_recv()
        .unwrap()
        .unwrap();
    assert!(read(setup.connection).unwrap().removed);
    assert!(read(ConnectionId(99)).is_none());
}

#[test]
fn an_update_fetched_before_the_owner_removed_the_connection_saves_nothing() {
    let setup = setup();
    setup.apply(
        update(
            vec![posted("t-1", 100, "2026-12-01", "A")],
            vec![],
            &[],
            "c1",
        ),
        0,
    );
    // The poll fetched from "c1"; the owner removes the connection before the update is saved.
    assert!(
        setup
            .database
            .remove_connection(setup.connection, now(1))
            .blocking_recv()
            .unwrap()
            .unwrap()
    );
    let before = batches(path(&setup)).len();
    let fetched = [
        update(
            vec![posted("t-2", 200, "2026-12-02", "B")],
            vec![],
            &[],
            "c2",
        ),
        update(vec![], vec![], &[], "c2"),
    ];
    for changes in fetched {
        let error = setup.apply_from("c1", changes, 2).unwrap_err();
        assert!(
            matches!(error, crate::storage::StorageError::ConnectionRemoved),
            "{error}"
        );
    }
    assert_eq!(batches(path(&setup)).len(), before);
    assert_eq!(transactions(path(&setup)).len(), 1);
    let stored = connection(path(&setup), setup.connection);
    assert_eq!(stored.cursor, "c1");
    assert_eq!(stored.last_ok_at, Some(now(0).as_millisecond()));
    assert_eq!(stored.removed_at, Some(now(1).as_millisecond()));
}

#[test]
fn a_connection_the_provider_no_longer_knows_ends_its_waiting_repair() {
    let setup = setup();
    let new = |kind| crate::storage::NewSignIn {
        kind,
        link_token: crate::secret::Secret::new("sentinel-link-token".to_owned()),
        url: crate::secret::Secret::new("https://hosted.plaid.example/link/1".to_owned()),
        expires_at: now(30),
        now: now(0),
    };
    let (repair, made) = setup
        .database
        .start_sign_in(new(crate::storage::SignInKind::Repair(setup.connection)))
        .blocking_recv()
        .unwrap()
        .unwrap();
    assert!(made);
    setup
        .database
        .remove_gone_connection(setup.connection, now(1))
        .blocking_recv()
        .unwrap()
        .unwrap();
    let read = setup
        .database
        .read(move |reader| reader.sign_in(repair.id))
        .blocking_recv()
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(read.state, crate::storage::SignInState::Cancelled);
    let ended_at: Option<i64> = setup
        .raw()
        .query_row(
            "SELECT ended_at FROM sign_in_sessions WHERE id = ?1",
            [repair.id.0],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(ended_at, Some(now(1).as_millisecond()));
    let (_, made) = setup
        .database
        .start_sign_in(new(crate::storage::SignInKind::Connect))
        .blocking_recv()
        .unwrap()
        .unwrap();
    assert!(made, "no open sign-in blocks a connect");
}

/// An identifier that starts with a NUL character is still text: the refusal keeps it whole, so the update is not refused and the bookmark still moves.
#[test]
fn a_refusal_whose_identifier_starts_with_a_nul_character_is_kept_with_its_identifier() {
    let setup = setup();
    let mut changes = update(vec![], vec![], &[], "c1");
    changes.refused = vec![refusal(
        Some("\u{0}abc"),
        Refused::Unreadable,
        List::Added,
        0,
    )];
    assert_kept(
        &setup,
        changes,
        "c1",
        StoredRefusal {
            id: 1,
            connection: setup.connection.0,
            identifier: Some("\u{0}abc".to_owned()),
            account: Some("account-checking-1".to_owned()),
            amount_text: Some("12.345".to_owned()),
            posted_date: Some("2026-12-01".to_owned()),
            reason: "unreadable".to_owned(),
            resolution: None,
        },
    );
}

/// An account that starts with a NUL character is still text: the refusal for the unknown account keeps it whole, and the bookmark still moves.
#[test]
fn a_transaction_for_an_account_that_starts_with_a_nul_character_is_kept_with_its_account() {
    let setup = setup();
    let mut unknown = posted("t-1", 100, "2026-12-01", "A");
    unknown.account_id = "\u{0}x".to_owned();
    assert_kept(
        &setup,
        update(vec![unknown], vec![], &[], "c1"),
        "c1",
        StoredRefusal {
            id: 1,
            connection: setup.connection.0,
            identifier: Some("t-1".to_owned()),
            account: Some("\u{0}x".to_owned()),
            amount_text: Some("1.00".to_owned()),
            posted_date: Some("2026-12-01".to_owned()),
            reason: "unknown_account".to_owned(),
            resolution: None,
        },
    );
}

// Links name their feed (issue #325): one connection and the provider's identifier for one account.

const FIRST_FEED: &str = "account-checking-1";
const NEW_FEED: &str = "account-checking-2";

impl Setup {
    /// Gives the account's row the provider's new identifier for it on the same connection: its first feed has ended, and `NEW_FEED` is the live one.
    fn replace_feed(&self) {
        self.raw()
            .execute(
                "UPDATE accounts SET provider_account = ?1 WHERE id = ?2",
                rusqlite::params![NEW_FEED, self.account.0],
            )
            .unwrap();
    }

    /// Every provider link as its transaction, the provider's identifier for the account of its feed, its identifier, and whether it ended, in the order stored.
    fn feed_links(&self) -> Vec<(i64, String, String, bool)> {
        let conn = self.raw();
        let mut statement = conn
            .prepare(
                "SELECT transaction_id, provider_account, source_identifier, removed_at IS NOT NULL
                 FROM transaction_links WHERE provider_connection_id IS NOT NULL ORDER BY id",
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

    /// The amounts of the counted transactions, in the order stored.
    fn counted_amounts(&self) -> Vec<i64> {
        transactions(&self.path)
            .into_iter()
            .filter(|transaction| transaction.counted)
            .map(|transaction| transaction.amount)
            .collect()
    }

    /// Imports a file with one purchase on 2026-12-01 of each amount.
    fn import(&self, amounts: &[i64]) {
        self.import_into(self.account, amounts);
    }

    /// Imports a file into `account` with one purchase of each amount on 2026-12-01.
    fn import_into(&self, account: AccountId, amounts: &[i64]) {
        let rows: Vec<ImportedRow> = amounts
            .iter()
            .map(|amount| ImportedRow {
                identifier: None,
                posted: day("2026-12-01"),
                amount: Cents::new(*amount),
                description: BankText::new("SHOP".to_owned()),
            })
            .collect();
        self.owner(Operation::ImportFile, move |journal| {
            journal.import_file(account, "december.csv", Format::Csv, &rows)
        })
        .unwrap();
    }

    /// Runs one saved owner batch of `operation`.
    fn owner<T: Send + 'static>(
        &self,
        operation: Operation,
        work: impl FnOnce(&mut Journal<'_>) -> Result<T, StorageError> + Send + 'static,
    ) -> Result<(Option<BatchId>, T), StorageError> {
        let batch = NewBatch {
            actor: Actor::Owner,
            operation,
            now: now(50),
        };
        self.database
            .write(batch, Mode::Save, work)
            .blocking_recv()
            .unwrap()
    }
}

/// A posted purchase of `amount` on 2026-12-01 from the account's new feed.
fn from_new_feed(id: &str, amount: i64) -> Transaction {
    Transaction {
        account_id: NEW_FEED.to_owned(),
        ..posted(id, amount, "2026-12-01", "SHOP")
    }
}

/// A posted purchase of `amount` on 2026-12-01 from the account's first feed.
fn from_first_feed(id: &str, amount: i64) -> Transaction {
    posted(id, amount, "2026-12-01", "SHOP")
}

/// A setup whose first feed sent `first`, and whose new feed then sent `second`.
fn both_feeds_sent(first: Vec<Transaction>, second: Vec<Transaction>) -> Setup {
    let setup = setup();
    setup.apply(update(first, vec![], &[], "c1"), 0);
    setup.replace_feed();
    setup.apply(update(second, vec![], &[], "c2"), 1);
    setup
}

fn feed_link(transaction: i64, feed: &str, id: &str, ended: bool) -> (i64, String, String, bool) {
    (transaction, feed.to_owned(), id.to_owned(), ended)
}

#[test]
fn a_purchase_sent_again_under_the_account_s_new_identifier_is_counted_once() {
    let setup = both_feeds_sent(
        vec![from_first_feed("t-1", 500)],
        vec![from_new_feed("n-1", 500)],
    );
    assert_eq!(setup.counted_amounts(), [500]);
    assert_eq!(transactions(path(&setup)).len(), 1);
    assert_eq!(
        setup.feed_links(),
        [
            feed_link(1, FIRST_FEED, "t-1", false),
            feed_link(1, NEW_FEED, "n-1", false)
        ]
    );
}

#[test]
fn a_pending_purchase_the_live_feed_posts_under_the_same_identifier_joins_the_ended_feed_s_copy() {
    let pending = Transaction {
        pending: true,
        ..from_new_feed("n-1", 500)
    };
    let setup = both_feeds_sent(vec![from_first_feed("t-1", 500)], vec![pending]);
    assert_eq!(setup.counted_amounts(), [500]);
    setup.apply(
        update(vec![], vec![from_new_feed("n-1", 500)], &[], "c3"),
        2,
    );
    assert_eq!(setup.counted_amounts(), [500]);
    assert_eq!(
        setup.feed_links(),
        [
            feed_link(1, FIRST_FEED, "t-1", false),
            feed_link(2, NEW_FEED, "n-1", true),
            feed_link(1, NEW_FEED, "n-1", false)
        ]
    );
}

#[test]
fn a_link_s_journal_entry_names_its_feed() {
    let setup = setup();
    setup.apply(
        update(vec![from_first_feed("t-1", 500)], vec![], &[], "c1"),
        0,
    );
    let entry = entries(path(&setup)).pop().unwrap();
    assert_eq!(entry.record, ("transaction_link_id", 1));
    let row: serde_json::Value = serde_json::from_str(&entry.new.unwrap()).unwrap();
    assert_eq!(
        row,
        serde_json::json!({
            "transaction": 1,
            "provider_connection": setup.connection.0,
            "provider_account": FIRST_FEED,
            "source_identifier": "t-1",
        })
    );
}

#[test]
fn two_equal_purchases_stay_two_within_one_feed_and_across_an_ended_and_a_live_feed() {
    let setup = both_feeds_sent(
        vec![from_first_feed("t-1", 500), from_first_feed("t-2", 500)],
        vec![from_new_feed("n-1", 500)],
    );
    assert_eq!(setup.counted_amounts(), [500, 500]);
    setup.apply(
        update(vec![from_new_feed("n-2", 500)], vec![], &[], "c3"),
        2,
    );
    assert_eq!(setup.counted_amounts(), [500, 500]);
    setup.apply(
        update(vec![from_new_feed("n-3", 500)], vec![], &[], "c4"),
        3,
    );
    assert_eq!(
        setup.counted_amounts(),
        [500, 500, 500],
        "the live feed reports three"
    );
}

#[test]
fn a_withdrawal_for_an_ended_feed_ends_only_that_feed_s_link() {
    let setup = both_feeds_sent(
        vec![from_first_feed("t-1", 500)],
        vec![from_new_feed("n-1", 500)],
    );
    let applied = setup.apply(update(vec![], vec![], &["t-1"], "c3"), 2);
    assert_eq!(applied.removed, 1);
    assert_eq!(
        setup.feed_links(),
        [
            feed_link(1, FIRST_FEED, "t-1", true),
            feed_link(1, NEW_FEED, "n-1", false)
        ]
    );
    assert_eq!(setup.counted_amounts(), [500]);
}

#[test]
fn a_withdrawal_for_an_ended_feed_leaves_a_removed_connection_s_link() {
    let setup = both_feeds_sent(
        vec![from_first_feed("t-1", 500)],
        vec![from_new_feed("n-1", 500)],
    );
    let earlier = add_connection(path(&setup), "item-0", "sentinel-earlier-token");
    setup
        .raw()
        .execute_batch(&format!(
            "INSERT INTO transaction_links (transaction_id, provider_connection_id, provider_account, source_identifier)
                 VALUES (1, {0}, 'account-earlier', 'e-1');
             UPDATE provider_connections SET removed_at = 1 WHERE id = {0};",
            earlier.0
        ))
        .unwrap();
    setup.apply(update(vec![], vec![], &["t-1"], "c3"), 2);
    let ended: Vec<bool> = setup.feed_links().into_iter().map(|link| link.3).collect();
    assert_eq!(ended, [true, false, false]);
    setup.apply(update(vec![], vec![], &["n-1"], "c4"), 3);
    let ended: Vec<bool> = setup.feed_links().into_iter().map(|link| link.3).collect();
    assert_eq!(ended, [true, true, true]);
}

#[test]
fn a_withdrawal_for_the_live_feed_ends_the_ended_feed_s_link_too() {
    let setup = both_feeds_sent(
        vec![from_first_feed("t-1", 500)],
        vec![from_new_feed("n-1", 500)],
    );
    setup.apply(update(vec![], vec![], &["n-1"], "c3"), 2);
    assert_eq!(
        setup.feed_links(),
        [
            feed_link(1, FIRST_FEED, "t-1", true),
            feed_link(1, NEW_FEED, "n-1", true)
        ]
    );
    assert_eq!(setup.counted_amounts(), Vec::<i64>::new());
}

#[test]
fn a_correction_by_the_live_feed_leaves_the_ended_feed_s_copy_uncounted_and_as_it_was() {
    let setup = both_feeds_sent(
        vec![from_first_feed("t-1", 500)],
        vec![from_new_feed("n-1", 500)],
    );
    setup.apply(
        update(vec![], vec![from_new_feed("n-1", 600)], &[], "c3"),
        2,
    );
    let amounts: Vec<(i64, bool)> = transactions(path(&setup))
        .into_iter()
        .map(|transaction| (transaction.amount, transaction.counted))
        .collect();
    assert_eq!(amounts, [(500, false), (600, true)]);
}

#[test]
fn a_purchase_the_new_feed_sends_under_its_old_identifier_is_linked_by_both_feeds() {
    let setup = both_feeds_sent(
        vec![from_first_feed("t-1", 500)],
        vec![from_new_feed("t-1", 500)],
    );
    assert_eq!(
        setup.feed_links(),
        [
            feed_link(1, FIRST_FEED, "t-1", false),
            feed_link(1, NEW_FEED, "t-1", false)
        ]
    );
    setup.apply(
        update(vec![from_new_feed("n-2", 500)], vec![], &[], "c3"),
        2,
    );
    assert_eq!(
        setup.counted_amounts(),
        [500, 500],
        "a second purchase of the new feed is not matched to the first"
    );
}

#[test]
fn a_withdrawal_of_an_identifier_both_feeds_hold_ends_both_links() {
    let setup = both_feeds_sent(
        vec![from_first_feed("t-1", 500)],
        vec![from_new_feed("t-1", 500)],
    );
    let applied = setup.apply(update(vec![], vec![], &["t-1"], "c3"), 2);
    assert_eq!(applied.removed, 1);
    assert_eq!(setup.counted_amounts(), Vec::<i64>::new());
}

#[test]
fn a_purchase_the_new_feed_corrects_under_its_old_identifier_is_counted_once_and_keeps_its_category()
 {
    let setup = setup();
    setup.apply(
        update(vec![from_first_feed("t-1", 500)], vec![], &[], "c1"),
        0,
    );
    let category = add_spending_category(path(&setup), "Test shopping");
    classify(path(&setup), TransactionId(1), category);
    setup.replace_feed();
    setup.apply(
        update(vec![], vec![from_new_feed("t-1", 600)], &[], "c2"),
        1,
    );
    assert_eq!(setup.counted_amounts(), [600]);
    assert_eq!(
        setup.feed_links(),
        [
            feed_link(1, FIRST_FEED, "t-1", true),
            feed_link(1, NEW_FEED, "t-1", false)
        ]
    );
    assert_eq!(transactions(path(&setup))[0].category, Some(category));
}

#[test]
fn a_pending_purchase_the_new_feed_posts_under_its_old_identifier_is_no_longer_pending() {
    let pending = Transaction {
        pending: true,
        ..from_first_feed("t-1", 500)
    };
    let setup = both_feeds_sent(vec![pending], vec![from_new_feed("t-1", 500)]);
    assert_eq!(setup.counted_amounts(), [500]);
    assert_eq!(pending_line(&setup), 0);
}

#[test]
fn a_purchase_marked_as_a_duplicate_stays_marked_when_the_new_feed_sends_its_old_identifier() {
    let setup = setup();
    setup.apply(
        update(
            vec![from_first_feed("t-1", 500), from_first_feed("t-2", 600)],
            vec![],
            &[],
            "c1",
        ),
        0,
    );
    setup
        .owner(Operation::MarkDuplicate, |journal| {
            journal.mark_duplicate(TransactionId(1), TransactionId(2))
        })
        .unwrap();
    setup.replace_feed();
    setup.apply(
        update(vec![from_new_feed("t-1", 500)], vec![], &[], "c2"),
        1,
    );
    assert_eq!(setup.counted_amounts(), [600]);
}

/// The report of the marked purchase can take a copy that is still counted; the last report then takes the marked copy, in any order.
#[test]
fn a_mark_between_equal_purchases_holds_when_the_new_feed_sends_their_old_identifiers() {
    let marked = |sent: &[&str]| {
        let setup = setup();
        let first = ["t-1", "t-2", "t-3"].map(|id| from_first_feed(id, 500));
        setup.apply(update(Vec::from(first), vec![], &[], "c1"), 0);
        setup
            .owner(Operation::MarkDuplicate, |journal| {
                journal.mark_duplicate(TransactionId(1), TransactionId(2))
            })
            .unwrap();
        setup.replace_feed();
        let again = sent.iter().map(|id| from_new_feed(id, 500)).collect();
        setup.apply(update(again, vec![], &[], "c2"), 1);
        setup.counted_amounts()
    };
    for sent in [
        ["t-1", "t-2", "t-3"],
        ["t-2", "t-1", "t-3"],
        ["t-3", "t-2", "t-1"],
    ] {
        assert_eq!(marked(&sent), [500, 500], "sent as {sent:?}");
    }
    // A purchase the ended feed never sent is outside the mark, so it is counted too.
    for sent in [
        ["t-1", "t-2", "t-3", "n-1"],
        ["t-1", "n-1", "t-2", "t-3"],
        ["n-1", "t-1", "t-2", "t-3"],
    ] {
        assert_eq!(marked(&sent), [500, 500, 500], "sent as {sent:?}");
    }
    assert_eq!(marked(&["n-1", "t-2", "t-3"]), [500, 500, 500]);
}

#[test]
fn a_withdrawn_purchase_the_new_feed_sends_again_under_its_old_identifier_is_live_from_that_feed() {
    let setup = setup();
    setup.apply(
        update(vec![from_first_feed("t-1", 500)], vec![], &[], "c1"),
        0,
    );
    setup.apply(update(vec![], vec![], &["t-1"], "c2"), 1);
    setup.replace_feed();
    setup.apply(
        update(vec![from_new_feed("t-1", 500)], vec![], &[], "c3"),
        2,
    );
    assert_eq!(
        setup.feed_links(),
        [
            feed_link(1, FIRST_FEED, "t-1", true),
            feed_link(1, NEW_FEED, "t-1", false)
        ]
    );
    assert_eq!(setup.counted_amounts(), [500]);
}

#[test]
fn an_old_identifier_the_new_feed_sends_beside_its_own_copy_is_a_second_purchase() {
    let setup = both_feeds_sent(
        vec![from_first_feed("t-1", 500)],
        vec![from_new_feed("n-1", 500)],
    );
    let owned = add_spending_category(path(&setup), "Test gifts");
    classify(path(&setup), TransactionId(1), owned);
    let ruled = add_spending_category(path(&setup), "Test shopping");
    add_rule(path(&setup), "shop", ruled);
    setup.apply(
        update(vec![], vec![from_new_feed("t-1", 500)], &[], "c3"),
        2,
    );
    assert_eq!(setup.counted_amounts(), [500, 500]);
    assert_eq!(
        setup.feed_links(),
        [
            feed_link(1, FIRST_FEED, "t-1", false),
            feed_link(1, NEW_FEED, "n-1", false),
            feed_link(2, NEW_FEED, "t-1", false)
        ]
    );
    let stored = transactions(path(&setup));
    assert_eq!(
        (stored[0].category, stored[1].category),
        (Some(owned), Some(ruled)),
        "a second purchase takes the rule's category, never the first one's"
    );
}

#[test]
fn a_mark_between_two_purchases_is_undone_after_the_new_feed_sends_one_old_identifier() {
    let setup = both_feeds_sent(
        vec![from_first_feed("t-1", 500), from_first_feed("t-2", 500)],
        vec![from_new_feed("t-1", 500)],
    );
    assert_eq!(setup.counted_amounts(), [500, 500]);
    let (batch, _) = setup
        .owner(Operation::MarkDuplicate, |journal| {
            journal.mark_duplicate(TransactionId(2), TransactionId(1))
        })
        .unwrap();
    assert_eq!(setup.counted_amounts(), [500]);
    let mark = batch.unwrap();
    setup
        .owner(Operation::Undo, move |journal| {
            journal.owner_undo_with_marks(mark)
        })
        .unwrap();
    assert_eq!(setup.counted_amounts(), [500, 500]);
}

/// The provider's identifier for a second account of the connection.
const SAVINGS: &str = "account-savings-1";

/// A posted purchase of `amount` on 2026-12-01 from the provider's `account`.
fn sent_by(account: &str, id: &str, amount: i64) -> Transaction {
    Transaction {
        account_id: account.to_owned(),
        ..from_first_feed(id, amount)
    }
}

/// How the engine holds the purchase that the provider reports again.
#[derive(Clone, Copy, Debug, PartialEq)]
enum HeldAs {
    Posted,
    MarkedAsADuplicate,
    Pending,
}

/// Every way a purchase of 5.00 comes back with another account identifier: the account's row has a new feed, the purchase moved to another account of the connection, or both; under its own identifier or a new one; at its own amount or another; still reported or withdrawn before. Its own identifier makes it the same purchase: the same row, mark and category, counted once. Under a new identifier it joins the unmarked row of its account, amount and date, and is otherwise a purchase of its own, so the total is never below what the bank reported. A later correction and a withdrawal follow the same rule.
#[test]
fn a_purchase_sent_again_with_another_account_identifier_is_counted_once_and_never_lost() {
    for (replaced, account) in [(true, NEW_FEED), (false, SAVINGS), (true, SAVINGS)] {
        for held in [HeldAs::Posted, HeldAs::MarkedAsADuplicate, HeldAs::Pending] {
            for (id, amount, withdrawn) in [
                ("t-1", 500, false),
                ("t-1", 500, true),
                ("t-1", 600, false),
                ("t-1", 600, true),
                ("n-1", 500, false),
                ("n-1", 500, true),
                ("n-1", 600, false),
                ("n-1", 600, true),
            ] {
                let case = format!(
                    "{held:?}, sent by {account} as {id} at {amount}, row's feed replaced: {replaced}, withdrawn before: {withdrawn}"
                );
                let setup = setup();
                let first = Transaction {
                    pending: held == HeldAs::Pending,
                    ..from_first_feed("t-1", 500)
                };
                setup.apply(
                    update(vec![first, from_first_feed("t-0", 700)], vec![], &[], "c1"),
                    0,
                );
                let category = add_spending_category(path(&setup), "Test shopping");
                classify(path(&setup), TransactionId(1), category);
                if held == HeldAs::MarkedAsADuplicate {
                    setup
                        .owner(Operation::MarkDuplicate, |journal| {
                            journal.mark_duplicate(TransactionId(1), TransactionId(2))
                        })
                        .unwrap();
                }
                if withdrawn {
                    setup.apply(update(vec![], vec![], &["t-1"], "c2"), 1);
                }
                if replaced {
                    setup.replace_feed();
                }
                if account == SAVINGS {
                    add_account(path(&setup), setup.connection, SAVINGS);
                }

                let known = id == "t-1";
                let joined =
                    known || (held == HeldAs::Posted && amount == 500 && account == NEW_FEED);
                let earlier = !joined && held == HeldAs::Posted && !withdrawn;
                let counted = |amount: Option<i64>| {
                    let again = amount.filter(|_| !known || held != HeldAs::MarkedAsADuplicate);
                    let mut amounts = vec![700];
                    amounts.extend(earlier.then_some(500));
                    amounts.extend(again);
                    amounts.sort_unstable();
                    amounts
                };
                let check = |step: &str, amount: Option<i64>| {
                    let mut amounts = setup.counted_amounts();
                    amounts.sort_unstable();
                    assert_eq!(amounts, counted(amount), "{step}: {case}");
                    let stored = transactions(path(&setup));
                    if known {
                        assert_eq!(stored.len(), 2, "{step}, stored again: {case}");
                        assert_eq!(stored[0].category, Some(category), "{step}: {case}");
                        assert_eq!(pending_line(&setup), 0, "{step}: {case}");
                    }
                    if let (true, Some(amount)) = (joined, amount) {
                        let kept = stored
                            .iter()
                            .filter(|row| row.amount == amount)
                            .all(|row| row.category == Some(category));
                        assert!(kept, "{step}, category lost: {case}");
                    }
                };
                setup.apply(
                    update(vec![sent_by(account, id, amount)], vec![], &[], "c3"),
                    2,
                );
                check("sent again", Some(amount));
                setup.apply(
                    update(vec![], vec![sent_by(account, id, 650)], &[], "c4"),
                    3,
                );
                check("corrected", Some(650));
                setup.apply(update(vec![], vec![], &[id], "c5"), 4);
                check("withdrawn", None);
            }
        }
    }
}

/// The purchase goes to the other account and comes back, each time under its own identifier.
#[test]
fn a_marked_purchase_that_moves_to_another_account_and_back_stays_marked() {
    let setup = setup();
    add_account(path(&setup), setup.connection, SAVINGS);
    let sent = vec![from_first_feed("t-1", 500), from_first_feed("t-2", 500)];
    setup.apply(update(sent, vec![], &[], "c1"), 0);
    setup
        .owner(Operation::MarkDuplicate, |journal| {
            journal.mark_duplicate(TransactionId(1), TransactionId(2))
        })
        .unwrap();
    for (minute, account) in [(1, SAVINGS), (2, FIRST_FEED), (3, SAVINGS)] {
        let moved = vec![sent_by(account, "t-1", 500)];
        setup.apply(update(vec![], moved, &[], &format!("m{minute}")), minute);
        assert_eq!(setup.counted_amounts(), [500], "moved to {account}");
    }
    let live: Vec<_> = setup
        .feed_links()
        .into_iter()
        .filter(|link| !link.3)
        .collect();
    assert_eq!(
        live,
        [
            feed_link(2, FIRST_FEED, "t-2", false),
            feed_link(1, SAVINGS, "t-1", false)
        ]
    );
}

/// The new feed sends the old identifier of the second of two equal purchases first. It joins that purchase, so what the bank does to it later leaves the other one as it is.
#[test]
fn an_old_identifier_the_new_feed_sends_joins_its_own_purchase_and_not_an_equal_one() {
    for corrected in [None, Some(600)] {
        let setup = both_feeds_sent(
            vec![from_first_feed("t-1", 500), from_first_feed("t-2", 500)],
            vec![from_new_feed("t-2", 500)],
        );
        let category = add_spending_category(path(&setup), "Test shopping");
        classify(path(&setup), TransactionId(1), category);
        let modified = corrected.map(|amount| from_new_feed("t-2", amount));
        let removed: &[&str] = if corrected.is_some() { &[] } else { &["t-2"] };
        let modified = modified.into_iter().collect();
        setup.apply(update(vec![], modified, removed, "c3"), 2);
        let mut expected = vec![500];
        expected.extend(corrected);
        assert_eq!(setup.counted_amounts(), expected);
        let stored = transactions(path(&setup));
        assert_eq!(
            (stored[0].amount, stored[0].category),
            (500, Some(category))
        );
        assert_eq!(stored[1].category, None);
    }
}

#[test]
fn a_marked_purchase_the_new_feed_sends_and_withdraws_leaves_an_equal_one_counted() {
    let setup = setup();
    let sent = [("t-0", 700), ("t-1", 500), ("t-2", 500)];
    let sent = sent.map(|(id, amount)| from_first_feed(id, amount));
    setup.apply(update(Vec::from(sent), vec![], &[], "c1"), 0);
    setup
        .owner(Operation::MarkDuplicate, |journal| {
            journal.mark_duplicate(TransactionId(2), TransactionId(1))
        })
        .unwrap();
    setup.replace_feed();
    setup.apply(
        update(vec![from_new_feed("t-1", 500)], vec![], &[], "c2"),
        1,
    );
    setup.apply(update(vec![], vec![], &["t-1"], "c3"), 2);
    let mut amounts = setup.counted_amounts();
    amounts.sort_unstable();
    assert_eq!(amounts, [500, 700]);
}

/// The bank gave the purchase a new identifier, so the old one that another account sends later is a second purchase.
#[test]
fn a_purchase_under_a_replaced_identifier_that_another_account_sends_is_counted_besides_it() {
    let setup = setup();
    add_account(path(&setup), setup.connection, SAVINGS);
    setup.apply(
        update(vec![from_first_feed("t-1", 500)], vec![], &[], "c1"),
        0,
    );
    let renamed = vec![from_first_feed("n-1", 500)];
    setup.apply(update(renamed, vec![], &["t-1"], "c2"), 1);
    let moved = vec![sent_by(SAVINGS, "t-1", 500)];
    setup.apply(update(vec![], moved, &[], "c3"), 2);
    assert_eq!(setup.counted_amounts(), [500, 500]);
}

/// An identifier the bank replaced is history of the same purchase, not another source of it. So the purchase stays one row, and keeps the owner's mark, when the bank then moves it to another account or a new feed sends it, and when the bank corrects it there.
#[test]
fn a_purchase_with_a_replaced_identifier_keeps_its_row_and_mark_when_its_account_changes() {
    type Sent = (&'static str, &'static str, &'static [&'static str], i64);
    let cases: [(&[Sent], &[Sent]); 3] = [
        (
            &[(FIRST_FEED, "n-1", &["t-1"], 500)],
            &[(SAVINGS, "n-1", &[], 500), (SAVINGS, "n-1", &[], 650)],
        ),
        (
            &[(SAVINGS, "t-1", &[], 500), (SAVINGS, "n-1", &["t-1"], 500)],
            &[(SAVINGS, "n-1", &[], 650), (FIRST_FEED, "n-1", &[], 650)],
        ),
        (
            &[(FIRST_FEED, "n-1", &["t-1"], 500)],
            &[(NEW_FEED, "n-1", &[], 500), (NEW_FEED, "n-1", &[], 650)],
        ),
    ];
    for (before, after) in cases {
        for (marked, kept) in [(1, 2), (2, 1)] {
            let setup = setup();
            add_account(path(&setup), setup.connection, SAVINGS);
            let sent = vec![from_first_feed("t-1", 500), from_first_feed("t-2", 500)];
            setup.apply(update(sent, vec![], &[], "c0"), 0);
            let mut minute = 0;
            let mut send = |&(account, id, removed, amount): &Sent| {
                minute += 1;
                let sent = vec![sent_by(account, id, amount)];
                setup.apply(update(sent, vec![], removed, &format!("m{minute}")), minute);
                assert_eq!(
                    transactions(path(&setup)).len(),
                    2,
                    "{account} {id} {amount}, marked {marked}"
                );
            };
            before.iter().for_each(&mut send);
            setup
                .owner(Operation::MarkDuplicate, move |journal| {
                    journal.mark_duplicate(TransactionId(marked), TransactionId(kept))
                })
                .unwrap();
            if after[0].0 == NEW_FEED {
                setup.replace_feed();
            }
            for step in after {
                send(step);
                let counted = if marked == 1 { 500 } else { step.3 };
                assert_eq!(
                    setup.counted_amounts(),
                    [counted],
                    "{step:?}, marked {marked}"
                );
            }
        }
    }
}

/// Both feeds hold the identifier, and the ended feed's link is the later one: the new feed's report still goes to its own link.
#[test]
fn a_report_of_an_identifier_both_feeds_hold_goes_to_the_reporting_feed_s_own_link() {
    let both = ["t-1", "t-2"];
    let setup = both_feeds_sent(
        Vec::from(both.map(|id| from_first_feed(id, 500))),
        Vec::from(both.map(|id| from_new_feed(id, 500))),
    );
    setup.import(&[500]);
    setup.apply(update(vec![], vec![], &["t-1"], "c3"), 2);
    let again = Transaction {
        description: BankText::new("NEW WORDS".to_owned()),
        ..from_new_feed("t-2", 500)
    };
    setup.apply(update(vec![], vec![again], &[], "c4"), 3);
    assert_eq!(setup.counted_amounts(), [500]);
}

/// The ended feed's link is an earlier report of the purchase, so a new description from the new feed updates the row both feeds link.
#[test]
fn a_new_description_from_the_new_feed_updates_the_purchase_the_ended_feed_also_links() {
    let setup = both_feeds_sent(
        vec![from_first_feed("t-1", 500)],
        vec![from_new_feed("n-1", 500)],
    );
    let links = setup.feed_links();
    let again = Transaction {
        description: BankText::new("NEW WORDS".to_owned()),
        ..from_new_feed("n-1", 500)
    };
    setup.apply(update(vec![], vec![again], &[], "c3"), 2);
    let stored = transactions(path(&setup));
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].description, "NEW WORDS");
    assert_eq!(setup.feed_links(), links);
}

/// A live file still reports the purchase in the account it left, so that account's total keeps it (ADR-0006 decision 14).
#[test]
fn a_purchase_a_file_reports_stays_in_its_account_when_the_bank_moves_it_to_another() {
    let setup = setup();
    let savings = add_account(path(&setup), setup.connection, SAVINGS);
    setup.import(&[500]);
    setup.apply(
        update(vec![from_first_feed("t-1", 500)], vec![], &[], "c1"),
        0,
    );
    let moved = vec![sent_by(SAVINGS, "t-1", 500)];
    setup.apply(update(vec![], moved, &[], "c2"), 1);
    assert_eq!(setup.counted_amounts(), [500, 500]);
    let accounts: Vec<_> = transactions(path(&setup))
        .iter()
        .map(|row| row.account)
        .collect();
    assert_eq!(accounts, [setup.account, savings]);
}

#[test]
fn a_purchase_a_file_reports_stays_counted_when_the_new_feed_sends_it_as_pending() {
    let setup = setup();
    setup.import(&[500]);
    setup.apply(
        update(vec![from_first_feed("t-1", 500)], vec![], &[], "c1"),
        0,
    );
    setup.replace_feed();
    let pending = Transaction {
        pending: true,
        ..from_new_feed("t-1", 500)
    };
    setup.apply(update(vec![pending], vec![], &[], "c2"), 1);
    assert_eq!(setup.counted_amounts(), [500]);
}

/// The new feed reports the kept row under an identifier of its own, so the old identifier that another account sends is a second purchase.
#[test]
fn a_purchase_that_leaves_a_row_the_new_feed_reports_under_another_identifier_is_counted_besides_it()
 {
    let setup = both_feeds_sent(
        vec![from_first_feed("t-1", 500)],
        vec![from_new_feed("n-1", 500)],
    );
    add_account(path(&setup), setup.connection, SAVINGS);
    let moved = vec![sent_by(SAVINGS, "t-1", 500)];
    setup.apply(update(vec![], moved, &[], "c3"), 2);
    assert_eq!(setup.counted_amounts(), [500, 500]);
}

/// The marked row keeps an ended link of an identifier whose purchase a correction moved to a row of its own, so that identifier no longer speaks for the marked row.
#[test]
fn a_purchase_never_joins_a_marked_one_through_a_link_that_a_later_one_replaced() {
    let setup = setup();
    setup.import(&[500]);
    let first = vec![from_first_feed("t-0", 700), from_first_feed("t-1", 500)];
    setup.apply(update(first, vec![], &[], "c1"), 0);
    setup
        .owner(Operation::MarkDuplicate, |journal| {
            journal.mark_duplicate(TransactionId(1), TransactionId(2))
        })
        .unwrap();
    for (minute, amount) in [(1, 600), (2, 500)] {
        let corrected = vec![from_first_feed("t-1", amount)];
        setup.apply(
            update(vec![], corrected, &[], &format!("m{minute}")),
            minute,
        );
    }
    setup.apply(
        update(vec![from_first_feed("t-2", 500)], vec![], &[], "c2"),
        3,
    );
    setup.replace_feed();
    let again = ["n-1", "t-1", "t-2"].map(|id| from_new_feed(id, 500));
    setup.apply(update(Vec::from(again), vec![], &[], "c3"), 4);
    let mut amounts = setup.counted_amounts();
    amounts.sort_unstable();
    assert_eq!(amounts, [500, 500, 500, 700]);
}

/// The moved purchase is matched in the account it moved to, as a corrected one is, so it joins the copy a file reports there.
#[test]
fn a_purchase_that_moves_to_an_account_where_a_file_reports_it_is_counted_once() {
    let setup = setup();
    let savings = add_account(path(&setup), setup.connection, SAVINGS);
    setup.import_into(savings, &[500]);
    setup.apply(
        update(vec![from_first_feed("t-1", 500)], vec![], &[], "c1"),
        0,
    );
    assert_eq!(setup.counted_amounts(), [500, 500]);
    setup.apply(
        update(vec![], vec![sent_by(SAVINGS, "t-1", 500)], &[], "c2"),
        1,
    );
    assert_eq!(setup.counted_amounts(), [500]);
}

/// A new identifier says nothing of the purchase it names, so the mark does not carry to it (ADR-0006 decisions 2 and 4): both reports of the new feed are counted, never fewer than the bank reports, and the owner marks the visible duplicate again.
#[test]
fn a_marked_purchase_sent_under_a_new_identifier_is_a_visible_duplicate_the_owner_marks_again() {
    let setup = setup();
    let sent = vec![from_first_feed("t-1", 500), from_first_feed("t-2", 500)];
    setup.apply(update(sent, vec![], &[], "c1"), 0);
    let mark = |marked, kept| {
        setup
            .owner(Operation::MarkDuplicate, move |journal| {
                journal.mark_duplicate(TransactionId(marked), TransactionId(kept))
            })
            .unwrap();
    };
    mark(2, 1);
    setup.replace_feed();
    let again = vec![from_new_feed("n-1", 500), from_new_feed("n-2", 500)];
    setup.apply(update(again, vec![], &[], "c2"), 1);
    assert_eq!(setup.counted_amounts(), [500, 500]);
    mark(3, 1);
    assert_eq!(setup.counted_amounts(), [500]);
}

/// A file the owner excluded also links the kept purchase, so the new feed's correction is stored beside it. The mark follows the identifier to that copy, whichever feed sent it.
#[test]
fn the_undo_of_a_mark_follows_the_kept_purchase_to_the_new_feed_s_copy() {
    let setup = setup();
    let sent = vec![from_first_feed("t-1", 500), from_first_feed("t-2", 700)];
    setup.apply(update(sent, vec![], &[], "c1"), 0);
    setup.import(&[500]);
    setup
        .owner(Operation::ExcludeImport, |journal| {
            journal.exclude_import(ImportId(1))
        })
        .unwrap();
    let (batch, _) = setup
        .owner(Operation::MarkDuplicate, |journal| {
            journal.mark_duplicate(TransactionId(2), TransactionId(1))
        })
        .unwrap();
    setup.replace_feed();
    setup.apply(
        update(vec![from_new_feed("t-1", 600)], vec![], &[], "c2"),
        1,
    );
    assert_eq!(setup.counted_amounts(), [600]);
    let mark = batch.unwrap();
    let undone = setup.owner(Operation::Undo, move |journal| {
        journal.owner_undo_with_marks(mark)
    });
    assert!(matches!(
        undone,
        Err(StorageError::UndoWouldCountTwice { .. })
    ));
}

/// Two equal purchases that both feeds report, the first of them also in a file.
fn two_purchases_of_both_feeds_and_one_in_a_file() -> Setup {
    let setup = both_feeds_sent(
        vec![from_first_feed("t-1", 500), from_first_feed("t-2", 500)],
        vec![from_new_feed("n-1", 500), from_new_feed("n-2", 500)],
    );
    setup.import(&[500]);
    assert_eq!(setup.counted_amounts(), [500, 500]);
    setup
}

#[test]
fn a_withdrawal_of_one_of_two_purchases_a_file_also_holds_leaves_one_counted() {
    let setup = two_purchases_of_both_feeds_and_one_in_a_file();
    setup.apply(update(vec![], vec![], &["n-1"], "c3"), 2);
    assert_eq!(setup.counted_amounts(), [500]);
}

#[test]
fn a_correction_of_one_of_two_purchases_a_file_also_holds_leaves_the_other_counted_once() {
    let setup = two_purchases_of_both_feeds_and_one_in_a_file();
    setup.apply(
        update(vec![], vec![from_new_feed("n-1", 600)], &[], "c3"),
        2,
    );
    assert_eq!(setup.counted_amounts(), [500, 600]);
}

#[test]
fn the_undo_of_a_mark_across_an_ended_and_a_live_feed_is_refused_when_it_would_count_one_purchase_twice()
 {
    let setup = both_feeds_sent(
        vec![from_first_feed("t-1", 500)],
        vec![from_new_feed("n-1", 600)],
    );
    let (batch, _) = setup
        .owner(Operation::MarkDuplicate, |journal| {
            journal.mark_duplicate(TransactionId(1), TransactionId(2))
        })
        .unwrap();
    setup.apply(
        update(vec![], vec![from_new_feed("n-1", 500)], &[], "c3"),
        2,
    );
    assert_eq!(setup.counted_amounts(), [500]);
    let mark = batch.unwrap();
    let undone = setup.owner(Operation::Undo, move |journal| {
        journal.owner_undo_with_marks(mark)
    });
    assert!(
        matches!(undone, Err(StorageError::UndoWouldCountTwice { .. })),
        "each feed reports one purchase of 5.00"
    );
    assert_eq!(setup.counted_amounts(), [500]);
}

#[test]
fn the_undo_of_a_mark_on_a_copy_whose_link_moved_to_the_ended_feed_s_purchase_counts_it_once() {
    let setup = both_feeds_sent(
        vec![from_first_feed("t-1", 500)],
        vec![from_new_feed("n-1", 600)],
    );
    let (batch, _) = setup
        .owner(Operation::MarkDuplicate, |journal| {
            journal.mark_duplicate(TransactionId(2), TransactionId(1))
        })
        .unwrap();
    setup.apply(
        update(vec![], vec![from_new_feed("n-1", 500)], &[], "c3"),
        2,
    );
    assert_eq!(setup.counted_amounts(), [500]);
    let mark = batch.unwrap();
    setup
        .owner(Operation::Undo, move |journal| {
            journal.owner_undo_with_marks(mark)
        })
        .unwrap();
    assert_eq!(setup.counted_amounts(), [500]);
}

#[test]
fn the_database_refuses_a_provider_link_without_a_feed_and_a_second_live_link_of_one_feed() {
    let setup = both_feeds_sent(
        vec![from_first_feed("t-1", 500)],
        vec![from_new_feed("n-1", 500)],
    );
    let conn = setup.raw();
    let insert = |feed: Option<&str>, identifier: &str| {
        conn.execute(
            "INSERT INTO transaction_links (transaction_id, provider_connection_id, provider_account, source_identifier)
             VALUES (1, 1, ?1, ?2)",
            rusqlite::params![feed, identifier],
        )
    };
    assert!(insert(None, "x-1").is_err());
    assert!(insert(Some(FIRST_FEED), "x-2").is_err());
    assert!(insert(Some(NEW_FEED), "x-3").is_err());
    insert(Some("account-checking-3"), "x-4").unwrap();
    refused(
        &conn,
        "UPDATE transaction_links SET provider_account = NULL WHERE id = 1",
    );
    refused(
        &conn,
        "UPDATE transaction_links SET provider_account = 'account-checking-4' WHERE id = 1",
    );
    conn.execute_batch(
        "INSERT INTO file_imports (id, account_id, file_name, format, imported_at) VALUES (1, 1, 'a.ofx', 'ofx', 2)",
    )
    .unwrap();
    refused(
        &conn,
        "INSERT INTO transaction_links (transaction_id, file_import_id, provider_account, source_identifier) VALUES (1, 1, 'account-checking-1', 'F-1')",
    );
    conn.execute_batch(
        "INSERT INTO transaction_links (transaction_id, file_import_id, source_identifier) VALUES (1, 1, 'F-1')",
    )
    .unwrap();
    refused(
        &conn,
        "UPDATE transaction_links SET provider_account = 'account-checking-1' WHERE file_import_id = 1",
    );
}

/// The row names its live feed, so it holds one at most: half a feed, and a feed another row holds, are refused.
#[test]
fn an_account_row_holds_one_live_feed_and_a_live_feed_belongs_to_one_row() {
    let setup = setup();
    let second = add_account(path(&setup), setup.connection, NEW_FEED);
    let conn = setup.raw();
    refused(
        &conn,
        "INSERT INTO accounts (name, provider_connection_id, provider_account) VALUES ('Copy', 1, 'account-checking-1')",
    );
    let take = |feed: Option<&str>| {
        conn.execute(
            "UPDATE accounts SET provider_account = ?1 WHERE id = ?2",
            rusqlite::params![feed, second.0],
        )
    };
    assert!(take(Some(FIRST_FEED)).is_err());
    assert!(take(None).is_err());
}

/// A setup whose first feed sent three purchases of 5.00, `t-0` to `t-2`, and whose account then has its new feed.
fn three_equal_purchases_before_the_new_feed() -> Setup {
    let setup = setup();
    let sent = ["t-0", "t-1", "t-2"].map(|id| from_first_feed(id, 500));
    setup.apply(update(sent.into(), vec![], &[], "c0"), 0);
    setup.replace_feed();
    setup
}

#[test]
fn a_correction_leaves_equal_purchases_counted_as_the_source_that_reports_the_most() {
    let setup = three_equal_purchases_before_the_new_feed();
    setup.import(&[500, 500]);
    setup.apply(
        update(vec![from_new_feed("t-2", 500)], vec![], &[], "c1"),
        1,
    );
    setup.apply(
        update(vec![from_new_feed("t-0", 600)], vec![], &[], "c2"),
        2,
    );
    let mut counted = setup.counted_amounts();
    counted.sort_unstable();
    assert_eq!(
        counted,
        [500, 500, 600],
        "the first feed and the file each report two purchases of 5.00"
    );
}

#[test]
fn a_withdrawal_leaves_equal_purchases_counted_as_the_source_that_reports_the_most() {
    let setup = three_equal_purchases_before_the_new_feed();
    setup.apply(
        update(vec![from_new_feed("n-0", 500)], vec![], &[], "c1"),
        1,
    );
    setup.apply(
        update(vec![from_new_feed("n-0", 600)], vec![], &[], "c2"),
        2,
    );
    setup.import(&[500]);
    setup.apply(
        update(vec![from_new_feed("t-2", 500)], vec![], &[], "c3"),
        3,
    );
    setup.apply(update(vec![], vec![], &["t-1"], "c4"), 4);
    let mut counted = setup.counted_amounts();
    counted.sort_unstable();
    assert_eq!(
        counted,
        [500, 600],
        "each source reports at most one purchase of 5.00"
    );
}

/// One feed reported two purchases of 20.00 on one day, and a later feed of the same account reports one of them, then withdraws or changes it, and then reports it as before.
#[test]
fn a_purchase_reported_again_goes_back_to_the_purchase_it_was_withdrawn_from() {
    let mut totals = Vec::new();
    for reconnect in [false, true] {
        for second_first in [false, true] {
            for changed in [false, true] {
                let setup = setup();
                let old = vec![from_first_feed("o-1", 2_000), from_first_feed("o-2", 2_000)];
                setup.apply(update(old, vec![], &[], "c1"), 0);
                let connection = if reconnect {
                    setup
                        .database
                        .remove_connection(setup.connection, now(1))
                        .blocking_recv()
                        .unwrap()
                        .unwrap();
                    let again = add_connection(&setup.path, "item-2", "sentinel-access-token-2");
                    setup
                        .raw()
                        .execute(
                            "UPDATE accounts SET closed = 0, provider_connection_id = ?1, provider_account = ?2 WHERE id = ?3",
                            rusqlite::params![again.0, NEW_FEED, setup.account.0],
                        )
                        .unwrap();
                    again
                } else {
                    setup.replace_feed();
                    setup.connection
                };
                let item = if reconnect { "item-2" } else { "item-1" };
                let send = |changes, minute| {
                    let from = crate::storage::testing::connection(&setup.path, connection).cursor;
                    setup
                        .database
                        .apply_changes(connection, item.to_owned(), from, changes, now(minute))
                        .blocking_recv()
                        .unwrap()
                        .unwrap();
                    setup.counted_amounts().iter().sum::<i64>()
                };
                let mut first = vec![from_new_feed("n-1", 2_000)];
                if second_first {
                    first.push(from_new_feed("n-2", 2_000));
                }
                send(update(first, vec![], &[], "d1"), 2);
                if changed {
                    send(
                        update(vec![], vec![from_new_feed("n-1", 2_300)], &[], "d2"),
                        3,
                    );
                } else {
                    send(update(vec![], vec![], &["n-1"], "d2"), 3);
                }
                let total = send(
                    update(vec![from_new_feed("n-1", 2_000)], vec![], &[], "d3"),
                    4,
                );
                totals.push(((reconnect, second_first, changed), total));
            }
        }
    }
    let wrong: Vec<_> = totals.iter().filter(|(_, total)| *total != 4_000).collect();
    assert!(
        wrong.is_empty(),
        "(reconnect, both copies first, changed), total: {wrong:?}"
    );
}

/// One step of the feeds property. A purchase of the new feed has one of the first feed's identifiers or one of its own.
#[derive(Clone, Debug)]
enum FeedStep {
    Report(&'static str, i64),
    Withdraw(&'static str),
    Import(Vec<i64>),
}

fn feed_step() -> impl Strategy<Value = FeedStep> {
    let amount = || prop_oneof![3 => Just(500_i64), 1 => Just(600)];
    let identifier = || prop::sample::select(vec!["t-0", "t-1", "t-2", "n-0", "n-1", "n-2"]);
    prop_oneof![
        4 => (identifier(), amount()).prop_map(|(id, amount)| FeedStep::Report(id, amount)),
        2 => identifier().prop_map(FeedStep::Withdraw),
        1 => prop::collection::vec(amount(), 1..3).prop_map(FeedStep::Import),
    ]
}

impl Setup {
    /// The most purchases of `amount` that any one live source reports.
    fn most_reported(&self, amount: i64) -> usize {
        let most: i64 = self
            .raw()
            .query_row(
                "SELECT coalesce(max(copies), 0) FROM (
                     SELECT count(*) AS copies FROM live_transaction_links AS live
                     JOIN transaction_links AS links ON links.id = live.id
                     JOIN transactions ON transactions.id = links.transaction_id
                     WHERE transactions.amount = ?1
                     GROUP BY links.provider_connection_id, links.provider_account, links.file_import_id
                 )",
                [amount],
                |row| row.get(0),
            )
            .unwrap();
        usize::try_from(most).unwrap()
    }
}

proptest! {
    #![proptest_config(crate::proptest_cases::config(48))]

    /// Equal purchases from an ended feed, a live feed and files of one row, reported, corrected and withdrawn in any order, are counted as often as the live source that reports the most of them, and the live feed links each purchase it reports once.
    #[test]
    fn equal_purchases_of_two_feeds_and_files_are_counted_as_the_source_that_reports_the_most(first in 0_usize..4, steps in prop::collection::vec(feed_step(), 1..12)) {
        let setup = setup();
        let sent = (0..first).map(|id| from_first_feed(&format!("t-{id}"), 500)).collect();
        setup.apply(update(sent, vec![], &[], "c"), 0);
        setup.replace_feed();
        let mut reported = BTreeMap::new();
        for (minute, step) in (1_i64..).zip(steps) {
            let cursor = format!("c{minute}");
            match step {
                FeedStep::Report(id, amount) => {
                    reported.insert(id, amount);
                    setup.apply(update(vec![from_new_feed(id, amount)], vec![], &[], &cursor), minute);
                }
                FeedStep::Withdraw(id) => {
                    reported.remove(id);
                    setup.apply(update(vec![], vec![], &[id], &cursor), minute);
                }
                FeedStep::Import(amounts) => setup.import(&amounts),
            }
            let live = setup.feed_links().into_iter().filter(|link| link.1 == NEW_FEED && !link.3).count();
            prop_assert_eq!(live, reported.len());
            for amount in [500, 600] {
                let counted = setup.counted_amounts().into_iter().filter(|counted| *counted == amount).count();
                let sent = reported.values().filter(|sent| **sent == amount).count();
                prop_assert!(counted >= sent);
                prop_assert_eq!(counted, setup.most_reported(amount));
            }
        }
    }
}
