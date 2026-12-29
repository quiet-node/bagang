use super::{Applied, ConnectionId, TransactionId};
use crate::bank_text::BankText;
use crate::money::Cents;
use crate::plaid::{Changes, History, Refusal, Refused, Removed, Skipped, Transaction};
use crate::storage::testing::{
    StoredLink, StoredRefusal, account_closed, add_account, add_connection, add_rule,
    add_spending_category, batches, classify, connection, entries, fail_links_to, links, refusals,
    repair_times, stop_failing_links, transactions, undo_rule,
};
use crate::storage::{
    AccountId, Actor, BatchId, CategoryId, DATABASE_FILE, Database, Format, ImportId, ImportedRow,
    Journal, KeyKind, Mode, NewBatch, Opened, Operation, StorageError, open,
};
use crate::testing::exempt_until_fixed;
use jiff::Timestamp;
use jiff::civil::Date;
use proptest::prelude::*;
use rusqlite::Connection;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

mod correct;
mod cost;
mod reachable;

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

/// A refusal the client read from the update.
fn refusal(id: Option<&str>, reason: Refused) -> Refusal {
    Refusal {
        transaction_id: id.map(str::to_owned),
        account_id: Some("account-checking-1".to_owned()),
        amount_text: Some("12.345".to_owned()),
        date: Some(day("2026-12-01")),
        reason,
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
        refusal(Some("t-cents"), Refused::MoreThanTwoDecimals),
        Refusal {
            transaction_id: None,
            account_id: None,
            amount_text: None,
            date: None,
            ..refusal(None, Refused::Unreadable)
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
        ..refusal(Some("t-1"), Refused::MoreThanTwoDecimals)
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
        ..refusal(Some("t-1"), Refused::MoreThanTwoDecimals)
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
        ..refusal(Some(""), Refused::Unreadable)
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
        refusal(Some("t-1"), Refused::MoreThanTwoDecimals),
        refusal(Some("t-2"), Refused::MoreThanTwoDecimals),
        refusal(Some("t-3"), Refused::Unreadable),
    ];
    setup.apply(first, 0);
    let entries_before = entries(path(&setup)).len();

    let mut second = update(
        vec![],
        vec![posted("t-1", 1234, "2026-12-01", "SHOP")],
        &["t-2"],
        "c2",
    );
    second.refused = vec![refusal(Some("t-3"), Refused::MoreThanTwoDecimals)];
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

/// An update that only refuses writes a batch for its refusals; an update that resolves nothing and refuses nothing writes none.
#[test]
fn an_update_that_only_refuses_still_writes_its_batch() {
    let setup = setup();
    let mut changes = update(vec![], vec![], &[], "c1");
    changes.refused = vec![refusal(Some("t-1"), Refused::Unreadable)];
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
    let link = ("transaction_link_id", 1);
    let written: Vec<_> = journal[journal.len() - 2..]
        .iter()
        .map(|entry| (entry.record, entry.field.as_deref(), entry.new.clone()))
        .collect();
    assert_eq!(
        written,
        [
            (
                link,
                Some("removed_at"),
                Some(now(1).as_millisecond().to_string())
            ),
            (link, Some("ended_by"), Some("1".to_owned())),
        ]
    );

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

/// The row of each transaction, keyed by transaction, every link in the order stored, and each link that names the withdrawn link that ended it.
type Replayed = (
    BTreeMap<i64, serde_json::Value>,
    Vec<StoredLink>,
    BTreeMap<i64, i64>,
);

/// What replaying the journal gives.
fn replay(path: &Path) -> Replayed {
    let mut rows = BTreeMap::new();
    let mut links = BTreeMap::new();
    let mut endings = BTreeMap::new();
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
            (("transaction_link_id", link), Some("ended_by")) => {
                if let Some(withdrawn) = new {
                    endings.insert(link, withdrawn.as_i64().unwrap());
                } else {
                    endings.remove(&link);
                }
            }
            (("account_id" | "provider_connection_id", _), _) => {}
            other => panic!("unexpected entry {other:?}"),
        }
    }
    (rows, links.into_values().collect(), endings)
}

/// What is stored.
fn stored(path: &Path) -> Replayed {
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
    (rows, links(path), endings(path).into_iter().collect())
}

/// Each link that names the withdrawn link that ended it, as both of them.
fn endings(path: &Path) -> Vec<(i64, i64)> {
    let conn = Connection::open(path).unwrap();
    let mut statement = conn
        .prepare(
            "SELECT id, ended_by_link_id FROM transaction_links WHERE ended_by_link_id IS NOT NULL ORDER BY id",
        )
        .unwrap();
    statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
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
fn removing_a_connection_that_does_not_exist_or_is_another_one_is_refused_and_saves_nothing() {
    let setup = setup();
    for connection in [ConnectionId(99), setup.connection] {
        let error = setup
            .database
            .remove_item(connection, "item-another".to_owned(), now(1))
            .blocking_recv()
            .unwrap()
            .unwrap_err();
        assert!(
            matches!(error, crate::storage::StorageError::ConnectionReplaced),
            "{error}"
        );
    }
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
fn what_a_removal_would_end_is_read_with_its_bank_its_open_accounts_and_when_it_was_made() {
    let setup = setup();
    let path = setup.database.path().to_path_buf();
    let read = |id: ConnectionId| {
        setup
            .database
            .read(move |reader| reader.removable_connection(id))
            .blocking_recv()
            .unwrap()
            .unwrap()
    };
    let add = |item: &str, institution, accounts, connected_at| {
        crate::storage::testing::add_bank(&path, item, institution, accounts, connected_at)
    };
    let named = add(
        "item-named",
        Some("First Platypus Bank"),
        2,
        1_765_000_000_001,
    );
    let empty = add("item-empty", None, 0, 1_765_000_000_002);
    let expected = |institution: Option<&str>, open_accounts, connected_at, removed| {
        Some(crate::storage::RemovableConnection {
            institution: institution.map(str::to_owned),
            open_accounts,
            connected_at: Timestamp::from_millisecond(connected_at).unwrap(),
            removed,
        })
    };
    let bank = Some("First Platypus Bank");
    assert_eq!(read(named), expected(bank, 2, 1_765_000_000_001, false));
    assert_eq!(read(empty), expected(None, 0, 1_765_000_000_002, false));
    assert_eq!(read(ConnectionId(99)), None);
    setup
        .database
        .remove_gone_connection(named, now(1))
        .blocking_recv()
        .unwrap()
        .unwrap();
    assert_eq!(read(named), expected(bank, 0, 1_765_000_000_001, true));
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
    changes.refused = vec![refusal(Some("\u{0}abc"), Refused::Unreadable)];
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
        self.start_feed(NEW_FEED);
    }

    /// Ends the account's feed and makes `feed`, the provider's identifier for the account, the live one on the same connection.
    fn start_feed(&self, feed: &str) {
        self.raw()
            .execute(
                "UPDATE accounts SET provider_account = ?1 WHERE id = ?2",
                rusqlite::params![feed, self.account.0],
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
        self.by(Actor::Owner, operation, work)
    }

    fn by<T: Send + 'static>(
        &self,
        actor: Actor,
        operation: Operation,
        work: impl FnOnce(&mut Journal<'_>) -> Result<T, StorageError> + Send + 'static,
    ) -> Result<(Option<BatchId>, T), StorageError> {
        let batch = NewBatch {
            actor,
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
fn one_of_two_equal_purchases_that_moves_to_another_account_and_back_is_counted_where_the_bank_reports_it()
 {
    let setup = setup();
    let savings = add_account(path(&setup), setup.connection, SAVINGS);
    let sent = vec![from_first_feed("t-1", 500), from_first_feed("t-2", 500)];
    setup.apply(update(sent, vec![], &[], "c1"), 0);
    let counted = || {
        let mut counted: Vec<_> = transactions(path(&setup))
            .into_iter()
            .filter(|row| row.counted)
            .map(|row| (row.account.0, row.amount))
            .collect();
        counted.sort_unstable();
        counted
    };
    for (minute, feed, account) in [
        (1, SAVINGS, savings),
        (2, FIRST_FEED, setup.account),
        (3, SAVINGS, savings),
    ] {
        let moved = vec![sent_by(feed, "t-1", 500)];
        setup.apply(update(vec![], moved, &[], &format!("m{minute}")), minute);
        let mut expected = vec![(setup.account.0, 500), (account.0, 500)];
        expected.sort_unstable();
        assert_eq!(counted(), expected, "moved to {feed}");
    }
    setup.apply(update(vec![], vec![], &["t-1"], "c2"), 4);
    assert_eq!(counted(), [(setup.account.0, 500)], "only t-2 is left");
    assert_journal_explains(&setup);
}

#[test]
fn a_correction_by_the_new_feed_of_a_purchase_an_excluded_file_reports_leaves_the_file_s_amount() {
    let setup = setup();
    let sent = vec![from_first_feed("t-1", 500), from_first_feed("t-2", 700)];
    setup.apply(update(sent, vec![], &[], "c1"), 0);
    setup.import(&[500]);
    let (exclusion, _) = setup
        .owner(Operation::ExcludeImport, |journal| {
            journal.exclude_import(ImportId(1))
        })
        .unwrap();
    setup.replace_feed();
    setup.apply(
        update(vec![from_new_feed("t-1", 600)], vec![], &[], "c2"),
        1,
    );
    let counted = || {
        let mut amounts = setup.counted_amounts();
        amounts.sort_unstable();
        amounts
    };
    assert_eq!(counted(), [600, 700], "only the provider reports");

    let exclusion = exclusion.unwrap();
    setup
        .owner(Operation::Undo, move |journal| {
            journal.owner_undo(exclusion)
        })
        .unwrap();

    assert_eq!(
        counted(),
        [500, 600, 700],
        "the file reports a purchase at 500"
    );
    assert_journal_explains(&setup);
}

#[test]
fn a_purchase_of_the_new_feed_corrected_to_equal_the_ended_feed_s_purchase_is_counted_once() {
    let setup = both_feeds_sent(
        vec![from_first_feed("t-1", 500)],
        vec![from_new_feed("n-1", 600)],
    );
    assert_eq!(setup.counted_amounts(), [500, 600]);
    let corrected = vec![from_new_feed("n-1", 500)];
    setup.apply(update(vec![], corrected, &[], "c3"), 2);
    assert_eq!(
        setup.counted_amounts(),
        [500],
        "each feed reports one at 500"
    );
    assert_journal_explains(&setup);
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
    assert_eq!(setup.counted_amounts(), [500]);
    setup.replace_feed();
    setup.apply(
        update(vec![], vec![from_new_feed("t-1", 600)], &[], "c2"),
        1,
    );
    assert_eq!(setup.counted_amounts(), [600]);
    assert_eq!(
        setup.feed_links(),
        [
            feed_link(1, FIRST_FEED, "t-1", false),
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
    assert_eq!(setup.counted_amounts(), [500]);
    setup.apply(update(vec![], vec![], &["t-1"], "c2"), 1);
    assert_eq!(setup.counted_amounts(), [0; 0]);
    setup.replace_feed();
    assert_eq!(setup.counted_amounts(), [0; 0]);
    setup.apply(
        update(vec![from_new_feed("t-1", 500)], vec![], &[], "c3"),
        2,
    );
    assert_eq!(
        setup.feed_links(),
        [
            feed_link(1, FIRST_FEED, "t-1", true),
            feed_link(1, NEW_FEED, "t-1", false),
            feed_link(1, FIRST_FEED, "t-1", false)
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
            feed_link(1, FIRST_FEED, "t-1", true),
            feed_link(1, NEW_FEED, "n-1", false),
            feed_link(2, NEW_FEED, "t-1", false),
            feed_link(2, FIRST_FEED, "t-1", false)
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

/// Withdraws the purchase `id` of 20.00, or corrects it to 23.00 when `corrected`, and then reports it as before, each in one update that `send` applies and answers the total of. The total is 40.00, then `between`, then 40.00 again, and every provider link is live on the transaction where it was live before.
fn assert_reported_again(
    setup: &Setup,
    variant: &str,
    purchase: fn(&str, i64) -> Transaction,
    id: &str,
    corrected: bool,
    between: i64,
    send: impl Fn(Changes, i64) -> i64,
) {
    let total = || setup.counted_amounts().iter().sum::<i64>();
    let live = || {
        let mut live = setup.feed_links();
        live.retain(|link| !link.3);
        live.sort_unstable();
        live
    };
    let before = live();
    assert_eq!(total(), 4_000, "{variant}: before");
    let (gone, again) = if corrected {
        (
            update(vec![], vec![purchase(id, 2_300)], &[], "d2"),
            update(vec![], vec![purchase(id, 2_000)], &[], "d3"),
        )
    } else {
        (
            update(vec![], vec![], &[id], "d2"),
            update(vec![purchase(id, 2_000)], vec![], &[], "d3"),
        )
    };
    assert_eq!(send(gone, 3), between, "{variant}: between");
    assert_eq!(send(again, 4), 4_000, "{variant}: reported again");
    assert_eq!(live(), before, "{variant}: live links");
}

/// One feed reported two purchases of 20.00 on one day, and a later feed of the same account reports one of them, then withdraws or changes it, and then reports it as before.
#[test]
fn a_purchase_reported_again_goes_back_to_the_purchase_it_was_withdrawn_from() {
    for reconnect in [false, true] {
        for second_first in [false, true] {
            for corrected in [false, true] {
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
                let sent = first.len();
                send(update(first, vec![], &[], "d1"), 2);
                let live = setup.feed_links().iter().filter(|link| !link.3).count();
                assert_eq!(
                    live,
                    2 + sent,
                    "the older links are live beside the new ones"
                );
                assert_reported_again(
                    &setup,
                    &format!(
                        "reconnect {reconnect}, both copies first {second_first}, corrected {corrected}"
                    ),
                    from_new_feed,
                    "n-1",
                    corrected,
                    if corrected { 4_300 } else { 2_000 },
                    send,
                );
            }
        }
    }
}

#[test]
fn one_of_two_equal_purchases_reported_again_by_the_only_feed_goes_back_to_its_purchase() {
    for corrected in [false, true] {
        let setup = setup();
        let sent = vec![from_first_feed("t-1", 2_000), from_first_feed("t-2", 2_000)];
        setup.apply(update(sent, vec![], &[], "d1"), 0);
        assert_reported_again(
            &setup,
            &format!("corrected {corrected}"),
            from_first_feed,
            "t-1",
            corrected,
            if corrected { 4_300 } else { 2_000 },
            |changes, minute| {
                setup.apply(changes, minute);
                setup.counted_amounts().iter().sum()
            },
        );
    }
}

/// The file reports both purchases throughout, so both stay counted while the bank has withdrawn or corrected one.
#[test]
fn one_of_two_equal_purchases_reported_again_beside_a_file_of_both_goes_back_to_its_purchase() {
    for corrected in [false, true] {
        let setup = both_feeds_sent(
            vec![from_first_feed("o-1", 2_000), from_first_feed("o-2", 2_000)],
            vec![from_new_feed("n-1", 2_000)],
        );
        setup.import(&[2_000, 2_000]);
        assert_reported_again(
            &setup,
            &format!("corrected {corrected}"),
            from_new_feed,
            "n-1",
            corrected,
            if corrected { 6_300 } else { 4_000 },
            |changes, minute| {
                setup.apply(changes, minute);
                setup.counted_amounts().iter().sum()
            },
        );
    }
}

/// One step of the feeds property. A purchase of the new feed has one of the first feed's identifiers or one of its own.
#[derive(Clone, Debug)]
enum FeedStep {
    /// One update: each identifier with the amount it is reported at, or none when it is withdrawn.
    Update(Vec<(&'static str, Option<i64>)>),
    Import(Vec<i64>),
}

fn feed_step() -> impl Strategy<Value = FeedStep> {
    let amount = || prop_oneof![3 => Just(500_i64), 1 => Just(600)];
    let identifiers = vec!["t-0", "t-1", "t-2", "n-0", "n-1", "n-2"];
    let reports = (
        prop::sample::subsequence(identifiers, 1..5).prop_shuffle(),
        prop::collection::vec(prop::option::weighted(0.7, amount()), 4),
    );
    prop_oneof![
        6 => reports.prop_map(|(ids, amounts)| FeedStep::Update(ids.into_iter().zip(amounts).collect())),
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
                FeedStep::Update(purchases) => {
                    let mut sent = Vec::new();
                    let mut withdrawn = Vec::new();
                    for (id, amount) in purchases {
                        if let Some(amount) = amount {
                            reported.insert(id, amount);
                            sent.push(from_new_feed(id, amount));
                        } else {
                            reported.remove(id);
                            withdrawn.push(id);
                        }
                    }
                    setup.apply(update(sent, vec![], &withdrawn, &cursor), minute);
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

/// The category of each counted transaction with its amount, in order of amount and category.
fn counted_categories(setup: &Setup) -> Vec<(i64, Option<i64>)> {
    let mut counted: Vec<_> = transactions(path(setup))
        .into_iter()
        .filter(|transaction| transaction.counted)
        .map(|transaction| (transaction.amount, transaction.category))
        .collect();
    counted.sort_unstable();
    counted
}

#[test]
fn a_correction_by_the_live_feed_keeps_the_category_on_the_corrected_purchase() {
    let setup = both_feeds_sent(
        vec![from_first_feed("t-1", 500)],
        vec![from_new_feed("n-1", 500)],
    );
    let coffee = add_spending_category(path(&setup), "Test coffee");
    let books = add_spending_category(path(&setup), "Test books");
    classify(path(&setup), TransactionId(1), coffee);
    add_rule(path(&setup), "SHOP", books);
    setup.apply(
        update(vec![], vec![from_new_feed("n-1", 600)], &[], "c3"),
        2,
    );
    assert_eq!(counted_categories(&setup), [(600, Some(coffee))]);
}

#[test]
fn two_purchases_that_become_equal_and_different_again_keep_their_categories() {
    let setup = setup();
    let old = vec![from_first_feed("t-1", 500), from_first_feed("t-2", 600)];
    setup.apply(update(old, vec![], &[], "c1"), 0);
    let coffee = add_spending_category(path(&setup), "Test coffee");
    let books = add_spending_category(path(&setup), "Test books");
    classify(path(&setup), TransactionId(1), coffee);
    classify(path(&setup), TransactionId(2), books);
    setup.replace_feed();
    let send = |amount, cursor, minute| {
        setup.apply(
            update(vec![], vec![from_new_feed("n-1", amount)], &[], cursor),
            minute,
        );
        counted_categories(&setup)
    };
    assert_eq!(
        send(500, "c2", 1),
        [(500, Some(coffee)), (600, Some(books))]
    );
    assert_eq!(
        send(600, "c3", 2),
        [(600, Some(coffee)), (600, Some(books))]
    );
    assert_eq!(
        send(500, "c4", 3),
        [(500, Some(coffee)), (600, Some(books))]
    );
}

#[test]
fn a_new_purchase_never_takes_the_category_of_an_equal_one_the_same_update_reports() {
    for newer_first in [false, true] {
        let setup = setup();
        setup.apply(
            update(vec![from_first_feed("t-1", 500)], vec![], &[], "c1"),
            0,
        );
        let coffee = add_spending_category(path(&setup), "Test coffee");
        classify(path(&setup), TransactionId(1), coffee);
        setup.replace_feed();
        let mut sent = vec![from_new_feed("t-1", 500), from_new_feed("n-1", 500)];
        if newer_first {
            sent.reverse();
        }
        setup.apply(update(sent, vec![], &[], "c2"), 1);
        setup.apply(
            update(vec![], vec![from_new_feed("n-1", 700)], &[], "c3"),
            2,
        );
        assert_eq!(
            counted_categories(&setup),
            [(500, Some(coffee)), (700, None)],
            "the new purchase first in its update: {newer_first}"
        );
    }
}

#[test]
fn a_correction_beside_a_file_leaves_the_file_s_copy_and_moves_the_ended_feed_s_report() {
    let setup = both_feeds_sent(
        vec![from_first_feed("t-1", 500)],
        vec![from_new_feed("n-1", 500)],
    );
    setup.import(&[500]);
    let before = entries(path(&setup)).len();
    let applied = setup.apply(
        update(vec![], vec![from_new_feed("n-1", 600)], &[], "c3"),
        2,
    );
    let mut counted = setup.counted_amounts();
    counted.sort_unstable();
    assert_eq!(counted, [500, 600]);
    let batch = applied.batch.unwrap().0;
    let written = entries(path(&setup)).split_off(before);
    assert!(written.iter().all(|entry| entry.batch == batch));
    assert_journal_explains(&setup);
    let live: Vec<_> = setup
        .feed_links()
        .into_iter()
        .filter(|link| !link.3)
        .collect();
    assert_eq!(live.len(), 2);
    assert!(
        live.iter().all(|link| link.0 == live[0].0),
        "both feeds report the corrected purchase"
    );
}

/// Asserts that the journal alone gives each provider link's transaction and state, and each transaction's amount and posted date, as stored.
fn assert_journal_explains(setup: &Setup) {
    let mut links = BTreeMap::new();
    let mut facts = BTreeMap::new();
    for entry in entries(path(setup)) {
        let new: serde_json::Value =
            serde_json::from_str(entry.new.as_deref().unwrap_or("null")).unwrap();
        match (entry.record, entry.field.as_deref()) {
            (("transaction_link_id", id), None) => {
                links.insert(id, (new["transaction"].clone(), false));
            }
            (("transaction_link_id", id), Some("removed_at")) => {
                links.get_mut(&id).unwrap().1 = !new.is_null();
            }
            (("transaction_id", id), None) => {
                facts.insert(id, (new["amount"].clone(), new["posted_date"].clone()));
            }
            (("transaction_id", id), Some("amount")) => facts.get_mut(&id).unwrap().0 = new,
            (("transaction_id", id), Some("posted_date")) => facts.get_mut(&id).unwrap().1 = new,
            _ => {}
        }
    }
    for transaction in transactions(path(setup)) {
        let (amount, date) = &facts[&transaction.id.0];
        assert_eq!(*amount, transaction.amount, "{:?}", transaction.id);
        assert_eq!(*date, transaction.posted_date, "{:?}", transaction.id);
    }
    let conn = setup.raw();
    let mut statement = conn
        .prepare("SELECT id, transaction_id, removed_at IS NOT NULL FROM transaction_links")
        .unwrap();
    let stored = statement
        .query_map([], |row| Ok((row.get(0)?, (row.get(1)?, row.get(2)?))))
        .unwrap()
        .collect::<Result<BTreeMap<i64, (i64, bool)>, _>>()
        .unwrap();
    assert_eq!(links.len(), stored.len());
    for (id, (transaction, ended)) in links {
        assert_eq!(
            (transaction, ended),
            (stored[&id].0.into(), stored[&id].1),
            "link {id}"
        );
    }
}

/// What a bank does with one purchase in one update to the live feed.
#[derive(Clone, Copy, Debug)]
enum BankStep {
    /// Reports it when the live feed has not sent it yet.
    Send,
    /// Leaves it out of the update.
    Hold,
    /// Buys it, buys it again after a withdrawal, or corrects it to this amount.
    Set(i64),
    Withdraw,
    /// Withdraws it and reports it under a new identifier.
    Rename,
}

fn bank_step() -> impl Strategy<Value = BankStep> {
    prop_oneof![
        3 => Just(BankStep::Send),
        1 => Just(BankStep::Hold),
        2 => Just(BankStep::Set(500)),
        1 => Just(BankStep::Set(600)),
        1 => Just(BankStep::Withdraw),
        1 => Just(BankStep::Rename),
    ]
}

/// One purchase as a bank holds it: its amount while it exists, how often it was renamed, and whether the live feed reports it.
#[derive(Clone, Copy, Default)]
struct BankPurchase {
    amount: Option<i64>,
    renamed: u32,
    sent: bool,
}

impl BankPurchase {
    /// Takes `step`, and returns the identifiers the update reports and withdraws, as `name` gives them.
    fn take(
        &mut self,
        step: BankStep,
        name: impl Fn(u32) -> String,
    ) -> (Option<(String, i64)>, Option<String>) {
        let held = name(self.renamed);
        match (step, self.amount) {
            (BankStep::Set(amount), None) => self.amount = Some(amount),
            (BankStep::Set(amount), Some(_)) if self.sent => self.amount = Some(amount),
            (BankStep::Withdraw, Some(_)) if self.sent => {
                *self = Self {
                    amount: None,
                    sent: false,
                    ..*self
                };
                return (None, Some(held));
            }
            (BankStep::Rename, Some(amount)) if self.sent => {
                self.renamed += 1;
                return (Some((name(self.renamed), amount)), Some(held));
            }
            (BankStep::Hold, _) | (_, None) => return (None, None),
            (_, Some(_)) if self.sent => return (None, None),
            _ => {}
        }
        self.sent = true;
        (self.amount.map(|amount| (held, amount)), None)
    }
}

proptest! {
    #![proptest_config(crate::proptest_cases::config(48))]

    /// A bank buys, corrects, withdraws and renames equal purchases while its feed is replaced, with the identifiers kept or not. Whenever the live feed has reported every purchase, the engine counts exactly the bank's purchases, and the journal explains each link and fact.
    #[test]
    fn a_bank_s_purchases_are_counted_as_the_bank_holds_them_through_each_new_feed(
        keeps in any::<bool>(),
        feeds in prop::collection::vec(prop::collection::vec(prop::array::uniform4(bank_step()), 1..5), 1..4),
    ) {
        let setup = setup();
        let mut bank = [BankPurchase::default(); 4];
        let mut minute = 0;
        for (feed, updates) in feeds.into_iter().enumerate() {
            let account = format!("account-of-feed-{feed}");
            setup
                .raw()
                .execute("UPDATE accounts SET provider_account = ?1 WHERE id = ?2", rusqlite::params![account, setup.account.0])
                .unwrap();
            for purchase in &mut bank {
                purchase.sent = false;
            }
            for steps in updates.into_iter().chain([[BankStep::Send; 4]]) {
                let mut sent = Vec::new();
                let mut withdrawn = Vec::new();
                for (number, (purchase, step)) in bank.iter_mut().zip(steps).enumerate() {
                    let name = |renamed| if keeps { format!("p{number}-{renamed}") } else { format!("f{feed}-p{number}-{renamed}") };
                    let (reports, withdraws) = purchase.take(step, name);
                    withdrawn.extend(withdraws);
                    sent.extend(reports.map(|(id, amount)| Transaction {
                        account_id: account.clone(),
                        ..posted(&id, amount, "2026-12-01", "SHOP")
                    }));
                }
                minute += 1;
                let withdrawn: Vec<&str> = withdrawn.iter().map(String::as_str).collect();
                setup.apply(update(sent, vec![], &withdrawn, &format!("c{minute}")), minute);
                if bank.iter().all(|purchase| purchase.sent || purchase.amount.is_none()) {
                    let mut held: Vec<i64> = bank.iter().filter_map(|purchase| purchase.amount).collect();
                    held.sort_unstable();
                    let mut counted = setup.counted_amounts();
                    counted.sort_unstable();
                    prop_assert_eq!(counted, held);
                }
            }
        }
        assert_journal_explains(&setup);
    }
}

/// The transactions in the work queue.
fn waiting(setup: &Setup) -> Vec<i64> {
    let conn = setup.raw();
    let mut statement = conn
        .prepare("SELECT id FROM work_queue ORDER BY id")
        .unwrap();
    statement
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

/// Sets `category` on `transaction` in one journaled batch.
fn categorize(setup: &Setup, transaction: i64, category: i64) -> BatchId {
    setup
        .owner(Operation::Classify, move |journal| {
            journal.classify(TransactionId(transaction), CategoryId(category), None)
        })
        .unwrap()
        .0
        .unwrap()
}

/// Two equal purchases of the new feed cannot be told apart, so the first one that arrives takes the category. The purchase left without it is asked for again (ADR-0006 decision 11).
#[test]
fn a_purchase_that_loses_its_category_to_an_equal_one_waits_in_the_work_queue() {
    let setup = both_feeds_sent(vec![from_first_feed("lunch", 500)], vec![]);
    let food = add_spending_category(path(&setup), "Test food");
    categorize(&setup, 1, food);
    let send = |added, removed: &[&str], cursor, minute| {
        setup.apply(update(added, vec![], removed, cursor), minute);
        assert_journal_explains(&setup);
        (counted_categories(&setup), waiting(&setup))
    };
    assert_eq!(
        send(vec![from_new_feed("book", 500)], &[], "c3", 2),
        (vec![(500, Some(food))], vec![])
    );
    assert_eq!(
        send(vec![from_new_feed("lunch", 500)], &[], "c4", 3),
        (vec![(500, None), (500, Some(food))], vec![2])
    );
    assert_eq!(
        send(vec![], &["book"], "c5", 4),
        (vec![(500, None)], vec![2])
    );
}

#[test]
fn an_undone_category_leaves_the_corrected_purchase_too() {
    for changed_since in [false, true] {
        let setup = both_feeds_sent(
            vec![from_first_feed("t-1", 500)],
            vec![from_new_feed("n-1", 500)],
        );
        setup.import(&[500]);
        let coffee = add_spending_category(path(&setup), "Test coffee");
        let food = add_spending_category(path(&setup), "Test food");
        let (_, agent) = setup
            .owner(Operation::CreateKey, |journal| {
                journal.create_key("claude", KeyKind::Full, &[1; 32])
            })
            .unwrap();
        let (batch, _) = setup
            .by(Actor::Agent(agent), Operation::Classify, move |journal| {
                journal.classify(TransactionId(1), CategoryId(coffee), None)
            })
            .unwrap();
        let batch = batch.unwrap();
        setup.apply(
            update(vec![], vec![from_new_feed("n-1", 600)], &[], "c3"),
            2,
        );
        assert_eq!(
            counted_categories(&setup),
            [(500, Some(coffee)), (600, Some(coffee))]
        );
        if changed_since {
            setup
                .owner(Operation::Correct, move |journal| {
                    journal.correct_transaction(
                        TransactionId(2),
                        CategoryId(coffee),
                        CategoryId(food),
                    )
                })
                .unwrap();
        }
        setup
            .by(Actor::Agent(agent), Operation::Undo, move |journal| {
                journal.undo(batch)
            })
            .unwrap();
        let corrected = changed_since.then_some(food);
        assert_eq!(counted_categories(&setup), [(500, None), (600, corrected)]);
    }
}

#[test]
fn a_purchase_removed_and_sent_again_under_a_new_identifier_keeps_its_category() {
    for one_update in [true, false] {
        let setup = both_feeds_sent(
            vec![from_first_feed("t-1", 500)],
            vec![from_new_feed("n-1", 500)],
        );
        let coffee = add_spending_category(path(&setup), "Test coffee");
        categorize(&setup, 1, coffee);
        let again = vec![from_new_feed("n-2", 500)];
        if one_update {
            setup.apply(update(again, vec![], &["n-1"], "c3"), 2);
        } else {
            setup.apply(update(vec![], vec![], &["n-1"], "c3"), 2);
            assert!(setup.counted_amounts().is_empty());
            setup.apply(update(again, vec![], &[], "c4"), 3);
        }
        assert_eq!(counted_categories(&setup), [(500, Some(coffee))]);
        assert!(waiting(&setup).is_empty());
        assert_journal_explains(&setup);
    }
}

#[test]
fn a_purchase_the_bank_moves_to_another_account_takes_its_older_report_and_category_along() {
    let setup = both_feeds_sent(
        vec![from_first_feed("t-1", 500)],
        vec![from_new_feed("n-1", 500)],
    );
    let savings = add_account(path(&setup), setup.connection, SAVINGS);
    let coffee = add_spending_category(path(&setup), "Test coffee");
    categorize(&setup, 1, coffee);
    let moved = vec![sent_by(SAVINGS, "n-1", 500)];
    setup.apply(update(vec![], moved, &[], "c3"), 2);
    let counted: Vec<_> = transactions(path(&setup))
        .into_iter()
        .filter(|row| row.counted)
        .map(|row| (row.account, row.amount, row.category))
        .collect();
    assert_eq!(counted, [(savings, 500, Some(coffee))]);
    assert_journal_explains(&setup);
}

#[test]
fn a_posted_purchase_sent_again_as_pending_leaves_only_the_file_s_copy_counted() {
    for file in [false, true] {
        let setup = both_feeds_sent(
            vec![from_first_feed("t-1", 500)],
            vec![from_new_feed("n-1", 500)],
        );
        if file {
            setup.import(&[500]);
        }
        let again = Transaction {
            pending: true,
            ..from_new_feed("n-1", 500)
        };
        setup.apply(update(vec![], vec![again], &[], "c3"), 2);
        assert_eq!(setup.counted_amounts(), vec![500; usize::from(file)]);
        assert_eq!(pending_line(&setup), 1);
        assert_journal_explains(&setup);
    }
}

#[test]
fn the_same_purchases_sent_again_change_no_link_and_no_transaction() {
    let setup = three_equal_purchases_before_the_new_feed();
    let send = |cursor, minute| {
        let sent = vec![
            from_new_feed("n-1", 500),
            from_new_feed("n-2", 500),
            from_new_feed("n-3", 500),
        ];
        setup.apply(update(sent, vec![], &[], cursor), minute);
        (setup.feed_links(), transactions(path(&setup)))
    };
    let first = send("c8", 8);
    assert_eq!(send("c9", 9), first);
}

#[test]
fn a_new_feed_that_corrects_one_purchase_to_equal_another_leaves_both_counted() {
    let setup = both_feeds_sent(
        vec![from_first_feed("t-1", 400), from_first_feed("t-2", 450)],
        vec![],
    );
    let corrected = vec![from_new_feed("t-1", 450)];
    setup.apply(update(vec![], corrected, &[], "c3"), 2);
    assert_eq!(
        setup.counted_amounts(),
        [450, 450],
        "the bank has two at 450"
    );
}

#[test]
fn a_withdrawn_purchase_the_new_feed_sends_again_beside_an_equal_one_leaves_both_counted() {
    let setup = setup();
    let first = vec![from_first_feed("t-1", 500), from_first_feed("t-2", 500)];
    setup.apply(update(first, vec![], &[], "c1"), 0);
    setup.apply(update(vec![], vec![], &["t-1"], "c2"), 1);
    setup.replace_feed();
    setup.apply(
        update(vec![from_new_feed("t-1", 500)], vec![], &[], "c3"),
        2,
    );
    assert_eq!(
        setup.counted_amounts(),
        [500, 500],
        "the bank has two at 500"
    );
}

#[test]
fn a_purchase_the_new_feed_moved_off_a_shared_copy_leaves_no_report_behind() {
    let setup = both_feeds_sent(
        vec![from_first_feed("t-1", 600)],
        vec![from_new_feed("n-1", 600)],
    );
    setup.apply(
        update(vec![], vec![from_new_feed("t-1", 600)], &[], "c3"),
        2,
    );
    assert_eq!(setup.counted_amounts(), [600, 600]);
    setup.apply(
        update(
            vec![from_new_feed("t-3", 500)],
            vec![from_new_feed("t-1", 500)],
            &["n-1"],
            "c4",
        ),
        3,
    );
    assert_eq!(
        setup.counted_amounts(),
        [500, 500],
        "the bank has two at 500 and none at 600"
    );
}

/// One update of a feed: each identifier with its amount, or `None` for a removal.
type FeedUpdate<'a> = &'a [(&'a str, Option<i64>)];

/// What each feed in turn sends for the account: per update, each identifier with its amount, or none when it is withdrawn. Returns the counted total after each update.
fn totals_of_feeds(feeds: &[&[FeedUpdate<'_>]]) -> Vec<i64> {
    let setup = setup();
    let mut totals = Vec::new();
    for (place, updates) in feeds.iter().enumerate() {
        let feed = format!("account-checking-{place}");
        setup.start_feed(&feed);
        for changes in *updates {
            let sent = changes
                .iter()
                .filter_map(|&(id, amount)| Some(sent_by(&feed, id, amount?)))
                .collect();
            let withdrawn: Vec<&str> = changes
                .iter()
                .filter(|(_, amount)| amount.is_none())
                .map(|&(id, _)| id)
                .collect();
            let minute = i64::try_from(totals.len()).unwrap();
            setup.apply(
                update(sent, vec![], &withdrawn, &format!("c{minute}")),
                minute,
            );
            totals.push(setup.counted_amounts().iter().sum());
        }
    }
    totals
}

#[test]
fn an_old_identifier_a_later_feed_sends_again_leaves_the_purchase_between_them_counted() {
    let first: &[&[_]] = &[&[("t-1", Some(600))]];
    assert_eq!(
        totals_of_feeds(&[
            first,
            &[&[("t-2", Some(600))], &[("t-2", Some(500))]],
            &[&[("t-1", Some(600))]],
        ]),
        [600, 600, 500, 1100],
        "t-1 is reported before and after t-2, so t-2 at 500 is another purchase"
    );
    assert_eq!(
        totals_of_feeds(&[
            first,
            &[&[("t-2", Some(600))]],
            &[&[("t-1", Some(600))], &[("t-1", Some(700))]],
        ]),
        [600, 600, 600, 1300],
        "the correction of t-1 leaves t-2 at 600"
    );
    assert_eq!(
        totals_of_feeds(&[
            first,
            &[&[("t-2", Some(600))]],
            &[&[("t-1", Some(600))], &[("t-1", None)]],
        ]),
        [600, 600, 600, 600],
        "the withdrawal of t-1 leaves t-2 at 600"
    );
}

#[test]
fn a_purchase_sent_again_brings_no_report_of_a_purchase_the_bank_withdrew() {
    assert_eq!(
        totals_of_feeds(&[
            &[&[("t-2", Some(500))]],
            &[&[("t-3", Some(500))]],
            &[
                &[("t-3", Some(500))],
                &[("t-2", Some(500)), ("t-3", None)],
                &[("t-2", Some(600))],
            ],
        ]),
        [500, 500, 500, 500, 600],
        "the bank has t-2 only"
    );
}

#[test]
fn a_correction_takes_along_the_report_of_its_purchase_that_an_equal_copy_holds() {
    assert_eq!(
        totals_of_feeds(&[
            &[&[("t-2", Some(500)), ("t-0", Some(600))]],
            &[&[("t-3", Some(500))], &[("t-0", Some(500))]],
            &[
                &[("t-3", Some(500)), ("t-2", Some(500))],
                &[("t-0", None)],
                &[("t-2", Some(600)), ("t-3", None)],
            ],
        ]),
        [1100, 1100, 1000, 1000, 1000, 600],
        "the bank has t-2 only, at 600"
    );
}

#[test]
fn a_purchase_sent_after_its_equal_was_settled_brings_the_category_of_the_dropped_copy_back() {
    let setup = setup();
    setup.apply(
        update(vec![from_first_feed("t-1", 700)], vec![], &[], "c1"),
        0,
    );
    let lunch = add_spending_category(path(&setup), "Test lunch");
    let books = add_spending_category(path(&setup), "Test books");
    classify(path(&setup), TransactionId(1), lunch);
    setup.replace_feed();
    setup.apply(
        update(vec![from_new_feed("n-2", 600)], vec![], &[], "c2"),
        1,
    );
    classify(path(&setup), TransactionId(2), books);
    setup.apply(
        update(vec![], vec![from_new_feed("n-2", 700)], &[], "c3"),
        2,
    );
    assert_eq!(
        counted_categories(&setup),
        [(700, Some(lunch))],
        "each feed reports one purchase at 700"
    );

    setup.apply(
        update(vec![from_new_feed("n-1", 700)], vec![], &[], "c4"),
        3,
    );

    assert_eq!(
        counted_categories(&setup),
        [(700, Some(lunch)), (700, Some(books))],
        "the new feed reports two purchases, and both categories are counted"
    );
}

/// The bank of one account, which gets a new feed or a new connection between its steps, one step a minute.
struct Sender {
    setup: Setup,
    connection: usize,
    feed: usize,
    minute: i64,
    /// The last exclusion of a file.
    exclusion: Option<BatchId>,
}

impl Sender {
    fn new() -> Self {
        let sender = Self {
            setup: setup(),
            connection: 1,
            feed: 0,
            minute: 0,
            exclusion: None,
        };
        sender.setup.start_feed(&sender.account());
        sender
    }

    /// The provider's identifier for the account.
    fn account(&self) -> String {
        format!("account-{}-{}", self.connection, self.feed)
    }

    /// Gives the account a new identifier on the same connection.
    fn replace_feed(&mut self) {
        self.minute += 1;
        self.feed += 1;
        self.setup.start_feed(&self.account());
    }

    /// Removes the connection and connects the bank again.
    fn connect_again(&mut self) {
        self.minute += 1;
        self.setup
            .database
            .remove_connection(self.setup.connection, now(self.minute))
            .blocking_recv()
            .unwrap()
            .unwrap();
        (self.connection, self.feed) = (self.connection + 1, 0);
        self.setup.connection = add_connection(
            &self.setup.path,
            &format!("item-{}", self.connection),
            &format!("sentinel-access-token-{}", self.connection),
        );
        self.setup
            .raw()
            .execute(
                "UPDATE accounts SET closed = 0, provider_connection_id = ?1, provider_account = ?2 WHERE id = ?3",
                rusqlite::params![self.setup.connection.0, self.account(), self.setup.account.0],
            )
            .unwrap();
    }

    /// A sender with a copy of the database as it is now.
    fn copy(&self) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(DATABASE_FILE);
        self.setup
            .raw()
            .execute("VACUUM INTO ?1", [path.to_str().unwrap()])
            .unwrap();
        let Opened::Ready(database) = open(&path).unwrap() else {
            panic!("a copy is never newer");
        };
        Self {
            setup: Setup {
                _dir: dir,
                path,
                database,
                ..self.setup
            },
            ..*self
        }
    }

    /// A sender whose bank and feeds are named, so that a correction can move a feed.
    fn named() -> Self {
        let sender = Self::new();
        sender.name_feed();
        sender
    }

    /// Names the bank, and journals the feed that sends from now.
    fn name_feed(&self) {
        let setup = &self.setup;
        setup
            .raw()
            .execute(
                "UPDATE provider_connections SET provider_institution = 'bank-1'",
                [],
            )
            .unwrap();
        crate::storage::testing::journal_feed(
            &setup.path,
            setup.account,
            setup.connection,
            &self.account(),
        );
    }

    /// Plays `history`, and journals each feed that it starts.
    fn play_named(&mut self, history: &str) {
        for step in history.split(" | ") {
            self.play(step);
            if matches!(step, "NEW" | "REMOVE") {
                self.name_feed();
            }
        }
    }

    /// Moves the feed that sent as number `place` of the live connection to a new account, and returns the counted amounts.
    fn move_feed(&self, place: usize) -> Vec<i64> {
        let (connection, account) = (self.setup.connection, self.setup.account);
        let feed = format!("account-{}-{place}", self.connection);
        self.correct(connection, &feed, account, None);
        self.amounts()
    }

    /// Moves `feed` of `connection` from the account `from` to `to`, or to a new one, and returns that account.
    fn correct(
        &self,
        connection: ConnectionId,
        feed: &str,
        from: AccountId,
        to: Option<AccountId>,
    ) -> AccountId {
        let feed = feed.to_owned();
        let (_, corrected) = self
            .setup
            .owner(Operation::CorrectAccount, move |journal| {
                journal.correct_account(connection, &feed, from, to)
            })
            .unwrap();
        corrected.account
    }

    /// Applies one update of the live feed.
    fn send(&mut self, sent: &[(&str, i64)], withdrawn: &[&str]) {
        self.minute += 1;
        let account = self.account();
        let sent = sent
            .iter()
            .map(|(id, amount)| sent_by(&account, id, *amount))
            .collect();
        let from = connection(&self.setup.path, self.setup.connection).cursor;
        let changes = update(sent, vec![], withdrawn, &format!("c{}", self.minute));
        self.setup
            .apply_as(
                &format!("item-{}", self.connection),
                &from,
                changes,
                self.minute,
            )
            .unwrap();
    }

    /// Applies one update of two pages of the live feed.
    fn send_pages(&mut self, first: &str, second: &str) {
        self.minute += 1;
        let (account, minute) = (self.account(), self.minute);
        let page = |text: &str| {
            let (withdrawn, sent): (Vec<_>, Vec<_>) =
                text.split(", ").partition(|part| part.starts_with("x "));
            let withdrawn: Vec<&str> = withdrawn.iter().map(|part| &part[2..]).collect();
            let sent = sent
                .iter()
                .map(|part| part.split_once('@').unwrap_or((part, "500")))
                .map(|(id, amount)| sent_by(&account, id, amount.parse().unwrap()))
                .collect();
            update(sent, vec![], &withdrawn, &format!("c{minute}"))
        };
        let pages = crate::plaid::Update::from(page(first)).then(page(second));
        let from = connection(&self.setup.path, self.setup.connection).cursor;
        self.setup
            .database
            .apply_update(
                self.setup.connection,
                format!("item-{}", self.connection),
                from,
                pages,
                now(minute),
            )
            .blocking_recv()
            .unwrap()
            .unwrap();
    }

    /// Plays `history` and returns how many purchases are counted after each step that is no new feed or connection. `|` ends a step. `NEW` is a new feed and `REMOVE` a new connection. `FILE n` imports a file of `n` rows, `EXCLUDE n` excludes the file `n`, and `UNDO` takes the last exclusion back. `&` stands between two pages of one update. Any other step is an update: `x` withdraws an identifier, and an amount is 5.00 unless `@` names another.
    fn play(&mut self, history: &str) -> Vec<usize> {
        let mut counted = Vec::new();
        for step in history.split('|').map(str::trim) {
            if step == "NEW" {
                self.replace_feed();
                continue;
            } else if step == "REMOVE" {
                self.connect_again();
                continue;
            } else if let Some(rows) = step.strip_prefix("FILE ") {
                self.setup.import(&vec![500; rows.parse().unwrap()]);
            } else if let Some(file) = step.strip_prefix("EXCLUDE ") {
                let file = ImportId(file.parse().unwrap());
                let (batch, _) = self
                    .setup
                    .owner(Operation::ExcludeImport, move |journal| {
                        journal.exclude_import(file)
                    })
                    .unwrap();
                self.exclusion = batch;
            } else if step == "UNDO" {
                let batch = self.exclusion.unwrap();
                self.setup
                    .owner(Operation::Undo, move |journal| journal.owner_undo(batch))
                    .unwrap();
            } else if let Some((first, second)) = step.split_once(" & ") {
                self.send_pages(first, second);
            } else {
                let mut sent = Vec::new();
                let mut withdrawn = Vec::new();
                for part in step.split(',').map(str::trim) {
                    if let Some(identifier) = part.strip_prefix("x ") {
                        withdrawn.push(identifier);
                    } else {
                        let (identifier, amount) = part.split_once('@').unwrap_or((part, "500"));
                        sent.push((identifier, amount.parse().unwrap()));
                    }
                }
                self.send(&sent, &withdrawn);
            }
            counted.push(self.setup.counted_amounts().len());
        }
        counted
    }

    /// The counted amounts, in order.
    fn amounts(&self) -> Vec<i64> {
        let mut amounts = self.setup.counted_amounts();
        amounts.sort_unstable();
        amounts
    }

    /// How many journal entries, batches with such an entry, links and purchases are stored. The entry that only repeats the withdrawal of a report that had ended does not count until issue #550 is solved: it changes no report.
    fn written(&self) -> [i64; 4] {
        let conn = self.setup.raw();
        [
            "SELECT count(*) FROM journal_entries WHERE field IS NOT 'withdrawn'",
            "SELECT count(DISTINCT batch_id) FROM journal_entries WHERE field IS NOT 'withdrawn'",
            "SELECT count(*) FROM transaction_links",
            "SELECT count(*) FROM transactions",
        ]
        .map(|count| conn.query_row(count, [], |row| row.get(0)).unwrap())
    }

    /// Applies one update of the live feed, on one page, or on two of which the second one withdraws.
    fn send_on(&mut self, pages: usize, sent: &[(&str, i64)], withdrawn: &[&str]) {
        if pages == 1 {
            return self.send(sent, withdrawn);
        }
        let sent: Vec<String> = sent
            .iter()
            .map(|(id, amount)| format!("{id}@{amount}"))
            .collect();
        let withdrawn: Vec<String> = withdrawn.iter().map(|id| format!("x {id}")).collect();
        self.send_pages(&sent.join(", "), &withdrawn.join(", "));
    }

    /// Each live report of a feed as `account identifier`, in order.
    fn live_reports(&self) -> Vec<String> {
        let links = self.setup.feed_links();
        let live = links.iter().filter(|(.., ended)| !ended);
        let mut live: Vec<String> = live
            .map(|(_, account, identifier, _)| format!("{account} {identifier}"))
            .collect();
        live.sort_unstable();
        live
    }
}

/// Checks how many purchases are counted after each step of `history`, and returns its sender.
#[track_caller]
fn assert_counted(history: &str, counted: &[usize]) -> Sender {
    let mut sender = Sender::new();
    assert_eq!(
        sender.play(history),
        counted,
        "{history}: {:?}",
        sender.live_reports()
    );
    sender
}

/// One step of the properties of feeds that send a part: an update of the live feed, as in [`FeedStep::Update`], the start of a new feed, or a new connection.
#[derive(Clone, Debug)]
enum PartStep {
    Update(Vec<(&'static str, Option<i64>)>),
    NewFeed,
    NewConnection,
}

/// What one update says of an identifier: it is sent, as often as `sent` of 100 times, sent and withdrawn at once, as often as `both` of them, or else withdrawn.
fn said(
    sent: u32,
    both: u32,
    amount: impl Strategy<Value = i64> + Clone,
) -> impl Strategy<Value = Vec<Option<i64>>> {
    prop_oneof![
        sent => amount.clone().prop_map(|amount| vec![Some(amount)]),
        100 - sent - both => Just(vec![None]),
        both => amount.prop_map(|amount| vec![Some(amount), None]),
    ]
}

/// The update that says `said` of each of `ids`.
fn said_of(ids: Vec<&'static str>, said: Vec<Vec<Option<i64>>>) -> PartStep {
    let words = ids.into_iter().zip(said);
    PartStep::Update(
        words
            .flat_map(|(id, said)| said.into_iter().map(move |amount| (id, amount)))
            .collect(),
    )
}

fn part_step() -> impl Strategy<Value = PartStep> {
    let amount = prop_oneof![3 => Just(500_i64), 1 => Just(600)];
    let reports = (
        prop::sample::subsequence(vec!["t-0", "t-1", "t-2", "t-3"], 1..4).prop_shuffle(),
        prop::collection::vec(said(75, 10, amount), 3),
    );
    prop_oneof![
        3 => reports.prop_map(|(ids, said)| said_of(ids, said)),
        1 => Just(PartStep::NewFeed),
    ]
}

/// As [`part_step`], with purchases of one amount only, more withdrawals and new connections.
fn equal_part_step() -> impl Strategy<Value = PartStep> {
    let reports = (
        prop::sample::subsequence(vec!["t-0", "t-1", "t-2", "t-3"], 1..4).prop_shuffle(),
        prop::collection::vec(said(60, 10, Just(500_i64)), 3),
    );
    prop_oneof![
        8 => reports.prop_map(|(ids, said)| said_of(ids, said)),
        3 => Just(PartStep::NewFeed),
        1 => Just(PartStep::NewConnection),
    ]
}

/// As [`equal_part_step`], of three identifiers that the bank often sends and withdraws at once.
fn sent_and_withdrawn_step() -> impl Strategy<Value = PartStep> {
    let ids = prop::sample::subsequence(vec!["t-0", "t-1", "t-2"], 1..=3);
    let reports = (ids, prop::collection::vec(said(60, 30, Just(500_i64)), 3));
    prop_oneof![
        5 => reports.prop_map(|(ids, said)| said_of(ids, said)),
        2 => Just(PartStep::NewFeed),
        1 => Just(PartStep::NewConnection),
    ]
}

/// What the bank said about an identifier: its latest word, each amount it had, and the feeds that sent it, each as its connection and its place there.
#[derive(Clone, Default)]
struct Told {
    latest: Option<i64>,
    amounts: std::collections::BTreeSet<i64>,
    feeds: std::collections::BTreeSet<(usize, usize)>,
    /// Whether a feed that never sent the identifier withdrew it.
    withdrawn_later: bool,
}

impl Told {
    fn connection(&self) -> usize {
        self.feeds.first().unwrap().0
    }
}

/// The least number of purchases of `amount` that the bank holds, by what it `told`: the most that one feed sent and that are two for certain. Each identifier of a later connection that left this amount can have taken one of them along. Only the identifiers for which `here` is true count, and one for which it is false can have taken one along too.
fn least(told: &BTreeMap<String, Told>, amount: i64, here: impl Fn(&Told) -> bool) -> usize {
    let renamed = |one: &Told| {
        told.values().any(|other| {
            other.connection() == one.connection() && other.feeds.first() > one.feeds.last()
        })
    };
    let feeds = told.values().flat_map(|one| &one.feeds);
    let least = feeds.map(|feed| {
        let sent = told.values().filter(|one| {
            one.latest == Some(amount) && here(one) && one.feeds.contains(feed) && !renamed(one)
        });
        let left = told.values().filter(|one| {
            one.connection() > feed.0
                && one.amounts.contains(&amount)
                && !(one.latest == Some(amount) && here(one))
        });
        sent.count().saturating_sub(left.count())
    });
    least.max().unwrap_or_default()
}

/// The history of issue #534: `t-2` takes `t-0` along to another amount, and the feed after it withdraws `t-2`.
fn renamed_and_withdrawn() -> Vec<PartStep> {
    let two = vec![vec![Some(500)]; 2];
    vec![
        said_of(vec!["t-0", "t-1"], two),
        PartStep::NewFeed,
        said_of(vec!["t-2"], vec![vec![Some(500)]]),
        said_of(vec!["t-2"], vec![vec![Some(600)]]),
        PartStep::NewFeed,
        said_of(vec!["t-2"], vec![vec![None]]),
    ]
}

/// Up to `most` [`renaming_step`]s, in half of the histories after [`renamed_and_withdrawn`].
fn renaming_steps(most: usize) -> impl Strategy<Value = Vec<PartStep>> {
    let steps = prop::collection::vec(renaming_step(), 4..=most);
    (any::<bool>(), steps).prop_map(|(withdrawn, steps)| {
        let mut history = Vec::new();
        if withdrawn {
            history = renamed_and_withdrawn();
        }
        history.extend(steps);
        history
    })
}

/// As [`part_step`], of three identifiers at three amounts, each in an update of its own or with one other, with more new feeds and withdrawals, so that a later name often takes an earlier one to another amount and is withdrawn by a feed that never sent it. No connection is removed: a report that a removed one left can stay at the amount of a withdrawn purchase (issue #544).
fn renaming_step() -> impl Strategy<Value = PartStep> {
    let amount = prop::sample::select(vec![500_i64, 600, 700]);
    let reports = (
        prop::sample::subsequence(vec!["t-0", "t-1", "t-2"], 1..=2),
        prop::collection::vec(said(68, 4, amount), 2),
    );
    prop_oneof![
        12 => reports.prop_map(|(ids, said)| said_of(ids, said)),
        5 => Just(PartStep::NewFeed),
    ]
}

/// The live reports at an amount that is not the last word of the bank on them, and not on the transaction of a later name at its last word either (issue #534), each as its account and identifier.
fn at_a_strange_amount(sender: &Sender, told: &BTreeMap<String, Told>) -> Vec<(String, String)> {
    let stored = transactions(path(&sender.setup));
    let links = sender.setup.feed_links();
    let live = || links.iter().filter(|(.., ended)| !ended);
    let last_word = |transaction: i64, one: &Told| {
        let row = usize::try_from(transaction - 1).unwrap();
        one.latest == Some(stored[row].amount)
    };
    live()
        .filter(|(transaction, _, id, _)| {
            !last_word(*transaction, &told[id])
                && !live().any(|(beside, _, other, _)| {
                    beside == transaction
                        && told[other].feeds.first() > told[id].feeds.last()
                        && last_word(*transaction, &told[other])
                })
        })
        .map(|(_, account, id, _)| (account.clone(), id.clone()))
        .collect()
}

/// What a history of [`PartStep`]s leaves: the sender, what the bank said of each identifier, and what the live feed reports.
type Played = (Sender, BTreeMap<String, Told>, BTreeMap<String, i64>);

/// The most purchases of `amount` that the bank can hold, by what it `told`: one for each identifier that it did not withdraw or change.
fn most(told: &BTreeMap<String, Told>, amount: i64) -> usize {
    let latest = told.values().filter(|one| one.latest == Some(amount));
    latest.count()
}

/// Whether an update that withdraws a purchase and does not send it made a report of it live, by the live reports `before` and `after` it (issue #562). The report is of an identifier that the account had before `account`, on the same connection.
fn brought_back(
    account: &str,
    before: &[String],
    after: &[String],
    sent: &[(&str, i64)],
    withdrawn: &[&str],
) -> bool {
    let only_withdrawn = |report: &String| {
        let (of, id) = report.split_once(' ').unwrap();
        of != account && withdrawn.contains(&id) && sent.iter().all(|(of, _)| *of != id)
    };
    after
        .iter()
        .any(|report| !before.contains(report) && only_withdrawn(report))
}

/// Plays `steps` and checks after each update that no purchase is lost, none is counted too often, and no old report stays. An update that is the last step, or that sends and withdraws a purchase at once, comes again and must write nothing.
fn play_parts(steps: Vec<PartStep>) -> Result<Played, TestCaseError> {
    let mut sender = Sender::named();
    let mut told: BTreeMap<String, Told> = BTreeMap::new();
    let mut live: BTreeMap<String, Option<i64>> = BTreeMap::new();
    let count = steps.len();
    for (place, step) in steps.into_iter().enumerate() {
        let changes = match step {
            PartStep::NewFeed => {
                live.clear();
                sender.replace_feed();
                sender.name_feed();
                continue;
            }
            PartStep::NewConnection => {
                live.clear();
                sender.connect_again();
                sender.name_feed();
                continue;
            }
            PartStep::Update(changes) => changes,
        };
        let changes: Vec<(String, Option<i64>)> = changes
            .into_iter()
            .map(|(id, amount)| (format!("{}-{id}", sender.connection), amount))
            .collect();
        let mut sent = Vec::new();
        let mut withdrawn = Vec::new();
        for (id, amount) in &changes {
            if let Some(amount) = *amount {
                let one = told.entry(id.clone()).or_default();
                one.latest = Some(amount);
                one.amounts.insert(amount);
                one.feeds.insert((sender.connection, sender.feed));
                live.insert(id.clone(), Some(amount));
                sent.push((id.as_str(), amount));
            } else {
                if let Some(one) = told.get_mut(id) {
                    one.latest = None;
                    one.withdrawn_later |= !one.feeds.contains(&(sender.connection, sender.feed));
                }
                if let Some(entry) = live.get_mut(id) {
                    *entry = None;
                }
                withdrawn.push(id.as_str());
            }
        }
        // An update that sends and withdraws a purchase at once can come on one page or on two.
        let at_once = sent.iter().any(|(id, _)| withdrawn.contains(id));
        let pages = if at_once { 1 + sent.len() % 2 } else { 1 };
        let before = sender.live_reports();
        sender.send_on(pages, &sent, &withdrawn);
        let first = (sender.written(), sender.live_reports());
        let ends_the_second_time = exempt_until_fixed(
            562,
            "a later name that comes back brings along an earlier one that the same update withdraws",
            brought_back(&sender.account(), &before, &first.1, &sent, &withdrawn),
        );
        let again: &[usize] = match (at_once, place + 1 == count) {
            (true, _) => &[1, 2],
            (false, true) => &[1],
            (false, false) => &[],
        };
        for pages in again {
            sender.send_on(*pages, &sent, &withdrawn);
            if !ends_the_second_time {
                prop_assert_eq!(
                    &(sender.written(), sender.live_reports()),
                    &first,
                    "sent again: {:?}",
                    changes
                );
            }
        }
        let setup = &sender.setup;
        let stored = transactions(path(setup));
        let links = setup.feed_links();
        for (transaction, _, id, ended) in &links {
            let row = usize::try_from(transaction - 1).unwrap();
            if let (false, Some(latest)) = (ended, live.get(id)) {
                prop_assert_eq!(Some(stored[row].amount), *latest, "{}", id);
            }
        }
        for (id, _) in &changes {
            let reports = links.iter().filter(|(_, _, of, _)| of == id);
            let latest: BTreeMap<&str, bool> = reports
                .map(|(_, account, _, ended)| (account.as_str(), *ended))
                .collect();
            let ended = latest.values().filter(|ended| **ended).count();
            prop_assert!(
                ended == 0 || ended == latest.len(),
                "a part of the reports of {} ended: {:?}",
                id,
                latest
            );
        }
        let strange = at_a_strange_amount(&sender, &told);
        prop_assert!(
            strange.is_empty(),
            "at the amount of another: {:?}",
            strange
        );
        for amount in [500, 600, 700] {
            let amounts = setup.counted_amounts();
            let counted = amounts.into_iter().filter(|one| *one == amount).count();
            let least = least(&told, amount, |_| true);
            prop_assert!(
                counted >= least,
                "{} counted at {}, the bank holds {}",
                counted,
                amount,
                least
            );
            prop_assert_eq!(counted, setup.most_reported(amount));
            let most = most(&told, amount);
            prop_assert!(
                counted <= most,
                "{} counted at {}, the bank holds {} at most",
                counted,
                amount,
                most
            );
        }
    }
    let live = live
        .into_iter()
        .filter_map(|(id, amount)| Some((id, amount?)))
        .collect();
    Ok((sender, told, live))
}

/// How many purchases of `amount` count in `holder` only by a report of a removed connection whose feed belongs to the other account (issue #544). Each went along with a later name, and a feed that never sent that name withdrew it. `here` tells whether a feed belongs to `holder`.
fn left_by_a_removed_connection(
    sender: &Sender,
    told: &BTreeMap<String, Told>,
    (holder, amount): (AccountId, i64),
    here: impl Fn(&(usize, usize)) -> bool,
) -> usize {
    let links = sender.setup.feed_links();
    let went_along = |id: &str| {
        let on = |id: &str| -> std::collections::BTreeSet<i64> {
            let of = links.iter().filter(|(_, _, of, _)| of == id);
            of.map(|(on, ..)| *on).collect()
        };
        told.iter().any(|(later, one)| {
            one.latest.is_none()
                && one.withdrawn_later
                && one.connection() > told[id].connection()
                && !on(later).is_disjoint(&on(id))
        })
    };
    let left = |transaction: TransactionId| {
        let on = links.iter().filter(|(on, ..)| *on == transaction.0);
        let live: Vec<&String> = on
            .filter(|(.., ended)| !ended)
            .map(|(_, _, id, _)| id)
            .collect();
        let elsewhere = |id: &String| !told[id].feeds.iter().any(&here);
        !live.is_empty() && live.iter().all(|id| elsewhere(id) && went_along(id))
    };
    let stored = transactions(path(&sender.setup)).into_iter();
    stored
        .filter(|row| row.counted && row.account == holder && row.amount == amount)
        .filter(|row| left(row.id))
        .count()
}

/// The feed at `place` of those that sent the purchases `told`.
fn sending_feed(told: &BTreeMap<String, Told>, place: prop::sample::Index) -> (usize, usize) {
    let sent: std::collections::BTreeSet<_> =
        told.values().flat_map(|one| one.feeds.clone()).collect();
    *place.get(&sent.into_iter().collect::<Vec<_>>())
}

/// Moves the feed `moved`, one of those that sent the purchases `told`, to a new account, and checks what the two accounts count then: together at least what the bank holds for certain, and each what only its own feeds sent, as `a_moved_feed_that_sent_only_a_part_loses_no_purchase_and_adds_none` says.
fn check_moved(
    sender: &Sender,
    told: &BTreeMap<String, Told>,
    moved: (usize, usize),
) -> Result<(), TestCaseError> {
    let account = sender.setup.account;
    let first = sender.setup.connection.0 + 1 - i64::try_from(sender.connection).unwrap();
    let connection = ConnectionId(first + i64::try_from(moved.0).unwrap() - 1);
    let feed = format!("account-{}-{}", moved.0, moved.1);
    let new = sender.correct(connection, &feed, account, None);
    if new == account {
        return Ok(());
    }
    let first = (sender.written(), sender.live_reports());
    prop_assert_eq!(sender.correct(connection, &feed, new, Some(new)), new);
    let second = (sender.written(), sender.live_reports());
    prop_assert_eq!(second, first, "the same correction again");
    let strange = at_a_strange_amount(sender, told);
    prop_assert!(
        strange.is_empty(),
        "at the amount of another: {:?}",
        strange
    );
    let stored = transactions(path(&sender.setup));
    for amount in [500, 600, 700] {
        let counted = |holder: AccountId| {
            let counted = stored.iter().filter(|transaction| {
                transaction.counted && transaction.account == holder && transaction.amount == amount
            });
            counted.count()
        };
        let all = counted(account) + counted(new);
        prop_assert!(
            all >= least(told, amount, |_| true),
            "{} counted at {} in both accounts",
            all,
            amount
        );
        for (holder, here) in [(account, false), (new, true)] {
            let ours = |feed: &(usize, usize)| (*feed == moved) == here;
            let least = least(told, amount, |one| one.feeds.iter().all(ours));
            let sent = told.iter().filter(|(_, one)| one.feeds.iter().any(ours));
            let sent = sent.map(|(id, one)| (id.clone(), one.clone())).collect();
            let left = left_by_a_removed_connection(sender, told, (holder, amount), ours);
            let mut most = most(&sent, amount);
            if exempt_until_fixed(
                544,
                "a report of a removed connection stays where a withdrawn purchase took it",
                left > 0,
            ) {
                most += left;
            }
            prop_assert!(
                (least..=most).contains(&counted(holder)),
                "{} counted at {}, the feeds sent {} to {}: {:?}",
                counted(holder),
                amount,
                least,
                most,
                sender.live_reports()
            );
        }
    }
    Ok(())
}

/// A step in the life of the purchase that `one_purchase_keeps_the_category_that_was_set_last` follows.
#[derive(Clone, Copy, Debug)]
enum OnlyStep {
    /// The live feed sends the purchase, also at an amount that it never had. A feed that did not send it yet can give it a new name, and then sends it as it is.
    Send {
        renamed: bool,
        changed: bool,
    },
    Withdraw,
    /// The account gets a new identifier, which can withdraw the purchase before it sends anything, or its bank is removed and connected again.
    New {
        withdraws: bool,
    },
    /// The owner sets the category at this place of the list.
    Set(usize),
}

/// The purchase gets a category, a new name and another amount, and then anything can happen to it.
fn only_steps() -> impl Strategy<Value = Vec<OnlyStep>> {
    let send = (any::<bool>(), prop::bool::weighted(0.4));
    let step = prop_oneof![
        5 => send.prop_map(|(renamed, changed)| OnlyStep::Send { renamed, changed }),
        3 => Just(OnlyStep::Withdraw),
        3 => any::<bool>().prop_map(|withdraws| OnlyStep::New { withdraws }),
        2 => (0_usize..3).prop_map(OnlyStep::Set),
    ];
    prop::collection::vec(step, 4..=14).prop_map(|steps| {
        let send = |renamed, changed| OnlyStep::Send { renamed, changed };
        let first = [
            OnlyStep::Set(0),
            OnlyStep::New { withdraws: false },
            send(true, false),
            send(false, true),
        ];
        first.into_iter().chain(steps).collect()
    })
}

proptest! {
    #![proptest_config(crate::proptest_cases::config(48))]

    /// A new feed may send only some of the purchases, under the identifiers they had. Two identifiers name two purchases for certain unless every feed that sent the one is older than every feed that sent the other. So no purchase that no later identifier can have renamed is lost, whichever feed sent it, and no report the live feed corrected or withdrew stays as it was. The reports of an identifier end together and come back together.
    #[test]
    fn feeds_that_send_only_a_part_lose_no_purchase_and_leave_no_old_report(
        steps in prop::collection::vec(part_step(), 2..14),
        equal in prop::collection::vec(equal_part_step(), 8..=20),
        again in prop::collection::vec(any::<bool>(), 4),
    ) {
        play_parts(steps)?;
        // The same holds for equal purchases through new connections, and purchases that the bank withdraws and sends again unchanged leave every report and the total as they were.
        let (mut sender, _, live) = play_parts(equal)?;
        let again: Vec<(&str, i64)> = live
            .iter()
            .zip(again)
            .filter(|(_, again)| *again)
            .map(|((id, amount), _)| (id.as_str(), *amount))
            .collect();
        let before = (sender.live_reports(), sender.amounts());
        let withdrawn: Vec<&str> = again.iter().map(|(id, _)| *id).collect();
        sender.send(&[], &withdrawn);
        sender.send(&again, &[]);
        prop_assert_eq!((sender.live_reports(), sender.amounts()), before);
    }

    /// The bank holds one purchase, and in some histories an equal one beside it that it never changes. The first one is withdrawn, sent again and changed any number of times, over several feeds or several connections, and the owner sets its category in between. No update is refused, and each purchase is counted once. Alone, the purchase has the category that was set last; two equal purchases cannot be told apart, so either can have it.
    ///
    /// The bank never returns to an earlier amount by a change, because the purchase then shows the category that it had there (issue #491, ADR-0006 decision 14). A withdrawal can lead back to one.
    #[test]
    fn one_purchase_keeps_the_category_that_was_set_last(
        connects in prop::bool::weighted(0.2),
        beside in prop::bool::weighted(0.3),
        steps in only_steps(),
    ) {
        let mut sender = Sender::new();
        let categories = ["Test food", "Test rent", "Test books"]
            .map(|name| add_spending_category(path(&sender.setup), name));
        sender.play(if beside { "n-0, equal" } else { "n-0" });
        // The amount of each counted purchase but the equal one.
        let followed = |sender: &Sender| {
            let mut amounts = sender.amounts();
            if beside {
                let equal = amounts.iter().position(|amount| *amount == 500);
                amounts.remove(equal.unwrap());
            }
            amounts
        };
        let (mut name, mut known, mut sent) = (0, true, true);
        let (mut last, mut apart) = (None, false);
        let (mut amount, mut highest) = (500, 500);
        for step in steps {
            let now = followed(&sender).first().copied();
            match step {
                OnlyStep::Send { renamed, changed } => {
                    match now {
                        Some(now) if !known || (renamed && !sent) => {
                            name += 1;
                            amount = now;
                        }
                        None if !known => continue,
                        Some(now) if apart => amount = now,
                        _ if changed => {
                            highest += 100;
                            amount = highest;
                        }
                        _ => {}
                    }
                    sender.play(&format!("n-{name}@{amount}"));
                    (known, sent, apart) = (true, true, false);
                    prop_assert_eq!(followed(&sender), [amount]);
                }
                OnlyStep::Withdraw => {}
                OnlyStep::New { .. } if connects => {
                    sender.connect_again();
                    (known, sent, apart) = (false, false, false);
                }
                OnlyStep::New { .. } => {
                    sender.replace_feed();
                    sent = false;
                }
                OnlyStep::Set(place) => {
                    let Some(now) = now else { continue };
                    let transaction = counted_at(&sender, now);
                    let stored = transactions(path(&sender.setup));
                    let row = stored.iter().find(|row| row.id == transaction).unwrap();
                    let set = categories[place];
                    match row.category {
                        None => {
                            categorize(&sender.setup, transaction.0, set);
                        }
                        Some(held) if held != set => {
                            recategorize(&sender, Actor::Owner, now, held, set);
                        }
                        Some(_) => {}
                    }
                    last = Some(set);
                }
            }
            let withdraws = matches!(step, OnlyStep::Withdraw | OnlyStep::New { withdraws: true });
            if withdraws && known {
                sender.play(&format!("x n-{name}"));
                // A feed that never sent the last name leaves an earlier one that did not go along, because it can be another purchase.
                apart |= !sent && now.is_some() && followed(&sender).first().copied() == now;
            }
            prop_assert!(followed(&sender).len() <= 1, "{:?}", sender.amounts());
            if !beside {
                for (_, category) in counted_categories(&sender.setup) {
                    prop_assert_eq!(category, last);
                }
            }
        }
    }

    /// A later name takes an earlier one along to other amounts, over several feeds. The earlier one is then at the amount of a later name that the bank still reports, or at its own ([`play_parts`] checks it after each update). When a new feed withdraws a purchase and then sends it unchanged, the total is as if it had only sent it.
    #[test]
    fn an_earlier_name_is_at_the_amount_of_a_later_one_or_at_its_own(
        steps in renaming_steps(12),
        again in any::<prop::sample::Index>(),
    ) {
        let (mut sender, told, _) = play_parts(steps)?;
        let held: Vec<(&str, i64)> = told
            .iter()
            .filter_map(|(id, one)| Some((id.as_str(), one.latest?)))
            .collect();
        if held.is_empty() {
            return Ok(());
        }
        let again = *again.get(&held);
        let mut other = sender.copy();
        for sender in [&mut sender, &mut other] {
            sender.replace_feed();
        }
        sender.send(&[again], &[]);
        other.send(&[], &[again.0]);
        other.send(&[again], &[]);
        prop_assert_eq!(other.amounts(), sender.amounts(), "{:?} again", again);
    }

    /// The bank sends `t-0` and `t-1` and withdraws `t-0` at once, on the first connection or the second one, a new feed sends `t-0`, and other updates come before and after it. The live feed can send and withdraw `t-0` at last, and once more after the correction, which changes nothing then. A correction moves one feed to a new account. Both accounts together then count at least what the bank holds for certain. Each account counts at least the purchases that only its own feeds sent and that are two for certain, and at most one for each identifier that its feeds sent and that the bank did not withdraw. A purchase that a feed of the other account sent later, under its identifier or a later one, can belong there.
    #[test]
    fn a_moved_feed_that_sent_only_a_part_loses_no_purchase_and_adds_none(
        again in any::<bool>(),
        between in prop::collection::vec(sent_and_withdrawn_step(), 0..=1),
        steps in prop::collection::vec(sent_and_withdrawn_step(), 0..=4),
        last in any::<bool>(),
        place in any::<prop::sample::Index>(),
    ) {
        let sent = vec![Some(500)];
        let first = said_of(vec!["t-0", "t-1"], vec![vec![Some(500), None], sent.clone()]);
        let mut history = Vec::new();
        if again {
            history.extend([said_of(vec!["t-2"], vec![sent.clone()]), PartStep::NewConnection]);
        }
        history.push(first);
        history.extend(between);
        history.extend([PartStep::NewFeed, said_of(vec!["t-0"], vec![sent])]);
        history.extend(steps);
        if last {
            history.push(said_of(vec!["t-0"], vec![vec![Some(500), None]]));
        }
        let (mut sender, told, _) = play_parts(history)?;
        check_moved(&sender, &told, sending_feed(&told, place))?;
        // The live feed says its last word again, which the correction said again too.
        if last {
            let name = format!("{}-t-0", sender.connection);
            let first = (sender.written(), sender.live_reports());
            for pages in [1, 2] {
                sender.send_on(pages, &[(&name, 500)], &[&name]);
                prop_assert_eq!(&(sender.written(), sender.live_reports()), &first);
            }
        }
    }

    /// As [`an_earlier_name_is_at_the_amount_of_a_later_one_or_at_its_own`], with a correction that says again what the feeds said and moves one of them to a new account.
    #[test]
    fn an_earlier_name_is_at_its_own_amount_after_a_correction(
        steps in renaming_steps(12),
        place in any::<prop::sample::Index>(),
    ) {
        let (sender, told, _) = play_parts(steps)?;
        if !told.is_empty() {
            check_moved(&sender, &told, sending_feed(&told, place))?;
        }
    }
}

/// `t-2` of a removed connection went along with `t-1`, which a later feed withdrew, so it stays counted (issue #544), also in the account that a correction gives the feed that sent `t-1`. Nothing else is exempt: when the account had one identifier only, or the feed that sent `t-1` withdraws it, a report that comes back wrongly is one too many.
#[test]
fn only_a_report_that_issue_544_leaves_is_exempt_from_the_most_that_an_account_counts() {
    let sent = |id| said_of(vec![id], vec![vec![Some(500)]]);
    let at_once = |id| said_of(vec![id], vec![vec![Some(500), None]]);
    let withdrawn = |id| said_of(vec![id], vec![vec![None]]);
    let left = [
        sent("t-2"),
        PartStep::NewConnection,
        said_of(
            vec!["t-0", "t-1"],
            vec![vec![Some(500), None], vec![Some(500)]],
        ),
        PartStep::NewFeed,
        sent("t-0"),
        sent("t-1"),
        PartStep::NewFeed,
        withdrawn("t-1"),
        at_once("t-0"),
    ];
    for moved in [(1, 0), (2, 0), (2, 1), (2, 2)] {
        let (sender, told, _) = play_parts(left.to_vec()).unwrap();
        check_moved(&sender, &told, moved).unwrap();
    }
    for (later, exempt) in [(false, 0), (true, 1)] {
        let mut history = vec![sent("t-2"), PartStep::NewConnection, sent("t-1")];
        if later {
            history.push(PartStep::NewFeed);
        }
        history.push(withdrawn("t-1"));
        let (sender, told, _) = play_parts(history).unwrap();
        // Without a later feed the report of `t-2` ended, and it is made live again by hand.
        let conn = sender.setup.raw();
        conn.execute(
            "UPDATE transaction_links SET removed_at = NULL, ended_by_link_id = NULL WHERE source_identifier = '1-t-2'",
            [],
        )
        .unwrap();
        assert_eq!(sender.amounts(), [500]);
        let place = (sender.setup.account, 500);
        let counted = left_by_a_removed_connection(&sender, &told, place, |feed| feed.0 == 2);
        assert_eq!(counted, exempt, "a later feed: {later}");
    }
}

/// Only a report that the update itself brings back and withdraws is exempt from the check that the same update writes nothing the second time (issue #562).
#[test]
fn only_a_report_that_issue_562_brings_back_is_exempt_from_the_second_update() {
    let one = |id, amount| PartStep::Update(vec![(id, amount)]);
    let history = vec![
        one("t-1", Some(500)),
        PartStep::NewFeed,
        one("t-0", Some(500)),
        one("t-0", None),
        PartStep::Update(vec![("t-0", Some(500)), ("t-1", None)]),
    ];
    play_parts(history).unwrap();
    let after = ["account-1-0 1-t-1", "account-1-1 1-t-0"].map(String::from);
    let (earlier, later) = (("1-t-1", 500), ("1-t-0", 500));
    for (now, before, sent, withdrawn, exempt) in [
        ("account-1-1", &[][..], &[later][..], "1-t-1", true),
        // The account still has the identifier that the report is of.
        ("account-1-0", &[], &[later], "1-t-1", false),
        // A report that was live before is one that the withdrawal had to end.
        ("account-1-1", &after[..1], &[later], "1-t-1", false),
        ("account-1-1", &[], &[later, earlier], "1-t-1", false),
        ("account-1-1", &[], &[later], "1-t-2", false),
    ] {
        let back = brought_back(now, before, &after, sent, &[withdrawn]);
        assert_eq!(back, exempt, "{now} {before:?} {sent:?} {withdrawn}");
    }
}

/// Two purchases that one feed sent together stay two when a later feed withdraws one of them and sends it again (issue #471). `t-2` and `t-3` come from the first feed at once, so they are two purchases for certain, whatever the identifiers of the later feeds stand for.
#[test]
fn a_purchase_sent_again_stays_apart_from_one_that_an_earlier_feed_sent_with_it() {
    assert_counted(
        "t-2, t-3 | NEW | t-0 | t-3 | NEW | t-0, t-2 | x t-2, x t-0 | t-2",
        &[2, 2, 2, 2, 1, 2],
    );
}

/// `t-3`, an earlier name of `t-2`, has its reports on two copies, and the withdrawal of `t-2` ends both.
#[test]
fn a_purchase_under_an_earlier_name_with_reports_on_two_copies_is_counted_when_it_comes_back() {
    let sender = assert_counted(
        "t-1, t-3 | NEW | t-0, t-1 | NEW | t-0, t-3 | NEW | t-1, t-0@600, t-2 | t-0, t-1, x t-2 | NEW | x t-0 | t-3",
        &[2, 2, 2, 3, 2, 1, 2],
    );
    assert_eq!(sender.amounts(), [500; 2]);
}

#[test]
fn a_purchase_of_a_removed_connection_comes_back_with_the_report_that_ended_on_another_copy() {
    let sender = assert_counted(
        "p0, p1, p2, p3 | REMOVE | t-0@600, t-1, t-2 | NEW | t-0, t-3, t-4 | x t-0 | t-0",
        &[4, 5, 4, 3, 4],
    );
    assert_eq!(sender.amounts(), [500; 4]);
    let sender = assert_counted(
        "p0, p1, p2, p3 | REMOVE | t-0@600, t-1, t-2 | NEW | t-3 | t-4 | x t-3 | t-0 | t-3 | x t-0, x t-4 | t-0, t-4",
        &[4, 5, 5, 5, 4, 3, 4, 2, 4],
    );
    assert_eq!(sender.amounts(), [500; 4]);
}

#[test]
fn a_purchase_sent_again_brings_back_the_report_of_an_earlier_name_on_another_copy() {
    let sender = assert_counted(
        "t-3, t-0 | NEW | t-1@600, t-2 | NEW | t-1, t-0 | x t-1 | t-1",
        &[2, 3, 2, 1, 2],
    );
    assert_eq!(sender.amounts(), [500; 2]);
    let live = sender.live_reports();
    assert!(live.contains(&"account-1-0 t-3".to_owned()), "{live:?}");
}

/// `t1` was sent before and after `t2`, so they are two purchases, and `t3` can be a new name of one of them only.
#[test]
fn a_withdrawal_ends_one_of_two_purchases_that_share_a_copy() {
    assert_counted(
        "t1 | NEW | t2 | NEW | t1 | NEW | t3 | x t3",
        &[1, 1, 1, 1, 1],
    );
    let sender = assert_counted("a | NEW | b | NEW | a | NEW | x | x@600", &[1, 1, 1, 1, 2]);
    assert_eq!(sender.amounts(), [500, 600]);
}

/// The first feed sent `C` and `A` together, so both are counted once `C` is back.
#[test]
fn a_withdrawal_ends_every_report_of_an_earlier_name() {
    let sender = assert_counted(
        "C, A | NEW | B, A | NEW | B, C | NEW | B@600, A, X | x X | NEW | C",
        &[2, 2, 2, 3, 2, 3],
    );
    assert_eq!(sender.amounts(), [500, 500, 600]);
}

#[test]
fn a_purchase_sent_again_brings_back_the_reports_that_ended_with_it() {
    assert_counted("A, A2 | NEW | B | NEW | X | x X | B", &[2, 2, 2, 1, 2]);
    assert_counted("A, A2 | NEW | B | x B | B", &[2, 2, 1, 2]);
}

/// A withdrawal that the engine applied before upgrade step 24 stored on no report what ended it. Those that ended at the same time on the same copy come back, and those under the identifier itself on any copy.
#[test]
fn a_purchase_withdrawn_before_the_upgrade_comes_back_with_what_ended_at_the_same_time() {
    for (withdrawn, again, counted) in [
        ("A, A2 | NEW | B | x B", "B", 2),
        (
            "t-2, t-3 | NEW | t-0 | t-3 | NEW | t-0, t-2 | x t-2, x t-0",
            "t-2",
            2,
        ),
        (
            "C, A | NEW | B, A | NEW | B, C | NEW | B@600, A, X | x X | NEW",
            "C",
            3,
        ),
        // Two reports of one feed ended at the same time: one of them comes back, because a copy holds one live report of each feed.
        (
            "p1, p2 | NEW | p0 | NEW | x p1 | REMOVE | t1 | x t1",
            "t1",
            1,
        ),
        ("p2 | NEW | p0 | p2, x p0, p1 | REMOVE | t1 | x t1", "t1", 2),
    ] {
        let mut sender = Sender::new();
        sender.play(withdrawn);
        sender
            .setup
            .raw()
            .execute("UPDATE transaction_links SET ended_by_link_id = NULL", [])
            .unwrap();
        assert_eq!(sender.play(again), [counted], "{withdrawn} | {again}");
    }
}

/// The withdrawal of `B` ends `A2`, an earlier name of it, and stores the link of `B` on both. `B` is live again on its own link, which names nothing any more, and `A2` on a new one.
#[test]
fn a_withdrawal_stores_what_ended_each_report_and_the_return_empties_it() {
    let mut sender = Sender::new();
    sender.play("A, A2 | NEW | B | x B");
    let links = sender.setup.feed_links();
    let place = |name: &str| {
        let place = links
            .iter()
            .position(|(.., identifier, _)| identifier == name);
        i64::try_from(place.unwrap()).unwrap() + 1
    };
    let withdrawn = place("B");
    let ended = endings(path(&sender.setup));
    assert_eq!(ended.len(), 2, "{links:?}");
    assert!(ended.contains(&(withdrawn, withdrawn)), "{ended:?}");
    assert!(ended.iter().all(|(_, by)| *by == withdrawn), "{ended:?}");
    let journaled = |sender: &Sender| -> Vec<(i64, Option<String>, Option<String>)> {
        let conn = sender.setup.raw();
        let mut statement = conn
            .prepare(
                "SELECT transaction_link_id, old_value, new_value FROM journal_entries WHERE field = 'ended_by' ORDER BY id",
            )
            .unwrap();
        statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    };
    let mut stored = journaled(&sender);
    stored.sort_unstable();
    let by = Some(withdrawn.to_string());
    let expected: Vec<_> = ended
        .iter()
        .map(|(link, _)| (*link, None, by.clone()))
        .collect();
    assert_eq!(stored, expected);

    sender.play("B");
    let other = ended.iter().filter(|(link, _)| *link != withdrawn);
    assert_eq!(
        endings(path(&sender.setup)),
        other.copied().collect::<Vec<_>>()
    );
    assert_eq!(journaled(&sender)[2..], [(withdrawn, by, None)]);
}

/// The bank withdraws `c` and `a`, an earlier name of it, in one update. The list has no order that means anything, so `c` comes back with `a` whichever stands first, also when it was withdrawn and sent again before.
#[test]
fn two_names_withdrawn_in_one_update_end_together_in_either_order() {
    for withdrawn in ["x a, x c", "x c, x a"] {
        assert_counted(&format!("a, b | NEW | c | {withdrawn} | c"), &[2, 2, 1, 2]);
        assert_counted(
            &format!("a, b | NEW | c | x c | c | {withdrawn} | c"),
            &[2, 2, 1, 2, 1, 2],
        );
    }
}

/// The third feed withdraws `a` and `c`, which it never sent, so each withdrawal ends only its own report. `c` comes back without `a`, and no feed reports more than one purchase then. `b`, sent by the third feed too, makes them two again.
#[test]
fn two_names_that_a_new_feed_withdraws_unsent_end_each_on_its_own() {
    for (withdrawn, counted) in [
        ("x a, x c", &[1][..]),
        ("x c, x a", &[1]),
        ("x a | x c", &[1, 1]),
        ("x c | x a", &[2, 1]),
    ] {
        let expected = [&[2, 2], counted, &[1, 2]].concat();
        assert_counted(
            &format!("a, b | NEW | c | NEW | {withdrawn} | c | b"),
            &expected,
        );
    }
}

/// `a` is taken for a new name of `b` and takes it along to 6.00, an amount the bank never reported for `b` (issue #534).
#[test]
fn an_earlier_name_does_not_keep_the_amount_of_a_purchase_that_was_withdrawn() {
    let mut sender = Sender::new();
    sender.play("b, d | NEW | a | a@600 | NEW | x a | a");
    assert_eq!(sender.amounts(), [500, 500]);
}

/// `a` never took `b` to another amount in the first history. In the second one the feed that sent `a` withdraws it, so its earlier name ends with it.
#[test]
fn an_earlier_name_at_its_own_amount_stays_and_one_a_live_feed_withdraws_ends() {
    assert_counted("b, d | NEW | a | NEW | x a", &[2, 2, 2]);
    let sender = assert_counted("b, d | NEW | a | a@600 | x a", &[2, 2, 2, 1]);
    assert_eq!(sender.amounts(), [500]);
}

#[test]
fn an_earlier_name_goes_back_to_what_the_bank_said_of_it_last() {
    for (history, amounts) in [
        ("b, d | NEW | a | a@600 | NEW | x a", &[500, 500][..]),
        ("b, d | NEW | a | a@600 | a@700 | NEW | x a", &[500, 500]),
        ("b | b@550 | NEW | a@550 | a@600 | NEW | x a", &[550]),
        // Each name of a chain goes back to its own amount, and an earlier one goes with a later one that stays.
        ("b | NEW | a | NEW | c | c@600 | NEW | x c", &[500]),
        (
            "b | NEW | a | a@600 | NEW | c@600 | c@700 | NEW | x c",
            &[600],
        ),
        (
            "b | NEW | a | a@600 | NEW | c@600 | c@700 | NEW | x c | x a",
            &[500],
        ),
        (
            "b | NEW | a | a@600 | NEW | c@600 | c@700 | NEW | x a",
            &[700],
        ),
        (
            "b | NEW | a | a@600 | NEW | c@600 | c@700 | NEW | x a, x c",
            &[500],
        ),
        // `a` took `b` away from `z`, which came to its amount later.
        (
            "b | NEW | a | NEW | z | a@600 | z@700 | NEW | x a",
            &[500, 700],
        ),
        // `z` came to the place that `b` left, and the bank changed its amount there.
        ("b | NEW | a | a@600 | z | z@550 | NEW | x a", &[500, 550]),
        // `z` has the place that `b` left.
        ("b, d | NEW | a | a@600 | NEW | z | x a", &[500, 500]),
        // The row of a file is the purchase again.
        ("FILE 1 | b | NEW | a | a@600 | NEW | x a", &[500]),
        ("b, d | NEW | a | a@600 | FILE 1 | NEW | x a", &[500, 500]),
        // `b` has reports of two feeds, and each row of the file is a purchase of one of them already.
        (
            "FILE 2 | d, g | b | NEW | b, e | NEW | a, y, w | w@600 | x d | NEW | x w",
            &[500, 500],
        ),
        // The report of the removed connection goes along with `b`.
        ("p | REMOVE | b | NEW | a | a@600 | NEW | x a", &[500]),
        // The bank withdrew the earlier name too, which came back only along with `c`.
        ("a, b | NEW | c | x a, x c | c | NEW | x c", &[500]),
    ] {
        let mut sender = Sender::new();
        sender.play(history);
        assert_eq!(sender.amounts(), amounts, "{history}");
        assert_journal_explains(&sender.setup);
    }
}

/// What the owner did meanwhile is no word of the bank: an import excluded and included again, and a correction, which said again that `b` went along to 6.00.
#[test]
fn an_earlier_name_goes_back_to_the_banks_word_after_the_owner_changed_something() {
    for (before, after, amounts) in [
        (
            "FILE 1 | b | NEW | a | a@600 | EXCLUDE 1",
            "NEW | x a",
            &[500][..],
        ),
        (
            "FILE 1 | b | NEW | a | a@600 | EXCLUDE 1 | UNDO",
            "NEW | x a",
            &[500],
        ),
        (
            "FILE 1 | b | NEW | a | a@600 | NEW | x a | EXCLUDE 1",
            "a@600",
            &[600],
        ),
    ] {
        let mut sender = Sender::new();
        sender.play(before);
        sender.play(after);
        assert_eq!(sender.amounts(), amounts, "{before} | {after}");
        assert_journal_explains(&sender.setup);
    }
    // The correction moves `z`, which the third feed sent, to a new account, before or after the withdrawal.
    for (before, moved, after, amounts) in [
        ("", [500, 600], "x a", &[500, 500][..]),
        ("", [500, 600], "x a | a@600", &[500, 600]),
        ("", [500, 600], "x a | b@550", &[500, 550]),
        (" | x a", [500, 500], "a@600", &[500, 600]),
        (" | x a | a@600", [500, 600], "z", &[500, 600]),
    ] {
        let mut sender = Sender::named();
        sender.play_named(&format!("b | NEW | a | a@600 | NEW | z{before}"));
        assert_eq!(sender.move_feed(2), moved, "{before}");
        sender.play(after);
        assert_eq!(sender.amounts(), amounts, "{before} | {after}");
        assert_journal_explains(&sender.setup);
    }
}

/// The bank sends `a` again, so it is one purchase with `b` again, as if it had not been withdrawn.
#[test]
fn an_earlier_name_goes_along_again_with_a_purchase_that_comes_back() {
    for (history, amounts) in [
        ("b | NEW | a | a@600 | NEW | x a | a@600", &[600][..]),
        ("b | NEW | a | a@600 | NEW | x a | a", &[500]),
        ("b, d | NEW | a | a@600 | NEW | x a | a@600", &[500, 600]),
        ("b, d | NEW | a | a@600 | NEW | x a | a@700", &[500, 700]),
        ("b | NEW | a | NEW | c | c@600 | NEW | x c | c@600", &[600]),
        (
            "p | REMOVE | b | NEW | a | a@600 | NEW | x a | a@600",
            &[600],
        ),
        // `a` came back once, and its second withdrawal gives `b` back too.
        ("b | NEW | a | a@600 | NEW | x a | a@600 | x a", &[]),
        (
            "b | NEW | a | a@600 | NEW | x a | a@600 | NEW | x a",
            &[500],
        ),
        // A name that came meanwhile changes nothing: `z` is the new name of `d` then, or another purchase.
        (
            "b, d | NEW | a | a@600 | NEW | x a | z | a@600",
            &[500, 600],
        ),
        (
            "b | NEW | a | a@600 | NEW | x a | z | z@700 | a@600",
            &[600, 700],
        ),
        // The third feed sent `b` beside `a`, so they are two purchases.
        ("b | NEW | a | a@600 | NEW | x a | b | a@600", &[500, 600]),
        ("b | NEW | a | a@600 | NEW | x a | b | a@600 | x a", &[500]),
    ] {
        let mut sender = Sender::new();
        sender.play(history);
        assert_eq!(sender.amounts(), amounts, "{history}");
        assert_journal_explains(&sender.setup);
    }
}

/// The removed connection called the purchase `p`, and the live one calls another purchase so later. The report of the removed connection goes along with `a` again all the same, so it does not end with that other purchase.
#[test]
fn a_report_of_a_removed_connection_goes_along_again_under_a_name_that_is_used_again() {
    let mut sender = Sender::new();
    sender.play("p | REMOVE | b | NEW | a | a@600 | NEW | x a | p | a@600");
    assert_eq!(sender.amounts(), [500, 600]);
    sender.play("x p");
    assert_eq!(sender.amounts(), [600]);
    let live = sender.live_reports();
    assert!(live.contains(&"account-1-0 p".to_owned()), "{live:?}");
}

/// The bank sends one update twice, as after a sync that did not save its bookmark. The second one finds everything done.
#[test]
fn an_update_that_gives_an_earlier_name_back_writes_nothing_the_second_time() {
    for (history, update, amounts) in [
        ("b, d | NEW | a | a@600 | NEW", "x a", &[500, 500][..]),
        ("b, d | NEW | a | a@600 | NEW", "x a, x b", &[500]),
        ("b, d | NEW | a | a@600 | NEW | x a", "a@600", &[500, 600]),
        ("b | NEW | a | NEW | c | c@600 | NEW", "x c, x a", &[500]),
        ("a, b | NEW | c | x a, x c | c | NEW", "x c", &[500]),
    ] {
        let mut sender = Sender::new();
        sender.play(history);
        sender.play(update);
        assert_eq!(sender.amounts(), amounts, "{history} | {update}");
        let first = (sender.written(), sender.live_reports());
        sender.play(update);
        let second = (sender.written(), sender.live_reports());
        assert_eq!(second, first, "{history} | {update}");
    }
}

/// The bank took `b` to 6.00 and back with `a`, so `b` is at its own amount already, and only the report of `a` ends.
#[test]
fn an_earlier_name_that_is_back_at_its_own_amount_already_stays_as_it_is() {
    let mut sender = Sender::new();
    sender.play("b | NEW | a | a@600 | a@500 | NEW");
    let ([entries, batches, links, purchases], mut live) =
        (sender.written(), sender.live_reports());
    sender.play("x a");
    live.retain(|report| !report.ends_with(" a"));
    assert_eq!(sender.live_reports(), live);
    assert_eq!(
        sender.written(),
        [entries + 2, batches + 1, links, purchases]
    );
}

/// The answer of a sync tells that `b` went back to the transaction it was on.
#[test]
fn the_answer_of_a_sync_counts_an_earlier_name_that_goes_back() {
    let mut sender = Sender::new();
    sender.play("b, d | NEW | a | a@600 | NEW");
    let from = connection(&sender.setup.path, sender.setup.connection).cursor;
    let withdrawn = update(vec![], vec![], &["a"], "withdrawn");
    let applied = sender
        .setup
        .apply_as("item-1", &from, withdrawn, 9)
        .unwrap();
    assert_eq!((applied.removed, applied.added, applied.linked), (1, 0, 1));
}

/// A purchase is withdrawn and sent again several times, so more than one report of its earlier name ended with it. Each update is applied, and the earlier name goes along once.
#[test]
fn a_purchase_that_was_withdrawn_several_times_comes_back_with_its_earlier_name() {
    let sender = assert_counted(
        "b | NEW | a | a@600 | x a | a@600 | x a | a@600 | NEW | x a | a@600",
        &[1, 1, 1, 0, 1, 0, 1, 1, 1],
    );
    assert_eq!(sender.amounts(), [600]);
    assert_eq!(
        sender.live_reports(),
        ["account-1-0 b", "account-1-1 a", "account-1-2 a"]
    );
    assert_counted(
        "c, d | REMOVE | c, a | x c | c | x c | c | NEW | x c | c",
        &[2, 2, 1, 2, 1, 2, 2, 2],
    );
}

/// The category that was set last follows `b` through each amount that `a` had since, also past a transaction with a category from before. The undo of that change gives back the one it replaced.
#[test]
fn an_earlier_name_brings_the_category_that_was_set_last_from_every_amount() {
    for (before, moves) in [
        ("b, d", "a@700"),
        ("b, d", "a@700 | a@800"),
        ("b, d", "x a | a@700"),
        ("b, d, e@700", "a@700"),
    ] {
        let mut sender = Sender::new();
        let [food, rent, books] = ["Test food", "Test rent", "Test books"]
            .map(|name| add_spending_category(path(&sender.setup), name));
        let agent = agent(&sender);
        sender.play(before);
        categorize(&sender.setup, 1, food);
        if before.contains('e') {
            categorize(&sender.setup, 3, books);
            sender.play("x e");
        }
        sender.play("NEW | a | a@600");
        let set = recategorize(&sender, agent, 600, food, rent);
        sender.play(moves);
        sender.play("NEW | x a");
        let now = counted_categories(&sender.setup);
        assert_eq!(now, [(500, None), (500, Some(rent))], "{before} {moves}");
        undo_as(&sender, agent, set);
        let now = counted_categories(&sender.setup);
        assert_eq!(now, [(500, None), (500, Some(food))], "{before} {moves}");
    }
}

/// A category goes along to a transaction that has none, on the way back and with a purchase that comes back, and the same category on both stays.
#[test]
fn an_earlier_name_takes_its_category_to_a_transaction_that_has_none() {
    let mut sender = Sender::new();
    let food = add_spending_category(path(&sender.setup), "Test food");
    let set = |sender: &Sender, amount| {
        categorize(&sender.setup, counted_at(sender, amount).0, food);
    };
    sender.play("b | NEW | a | a@600");
    set(&sender, 600);
    sender.play("NEW | x a");
    assert_eq!(counted_categories(&sender.setup), [(500, Some(food))]);
    sender.play("a@600 | NEW | x a");
    assert_eq!(counted_categories(&sender.setup), [(500, Some(food))]);

    let mut sender = Sender::new();
    let food = add_spending_category(path(&sender.setup), "Test food");
    sender.play("b | NEW | a | a@600 | NEW | x a");
    categorize(&sender.setup, counted_at(&sender, 500).0, food);
    sender.play("a@600");
    assert_eq!(counted_categories(&sender.setup), [(600, Some(food))]);
}

/// `b` came to 6.00 on the transaction of `e`, which the bank had withdrawn and which had a category from before. That one is not the category of `b`, so the transaction `b` goes back to keeps its own.
#[test]
fn an_earlier_name_takes_no_category_back_that_was_there_before_it() {
    let mut sender = Sender::new();
    let [food, rent] =
        ["Test food", "Test rent"].map(|name| add_spending_category(path(&sender.setup), name));
    sender.play("b, e@600");
    categorize(&sender.setup, 1, rent);
    categorize(&sender.setup, 2, food);
    sender.play("x e | NEW | a | a@600");
    assert_eq!(counted_categories(&sender.setup), [(600, Some(food))]);
    sender.play("NEW | x a");
    assert_eq!(counted_categories(&sender.setup), [(500, Some(rent))]);
}

/// The bank withdraws `b` in a later sync than `a`. A correction that says both syncs again ends `b` with its own withdrawal, so `b` does not come back with `a`.
#[test]
fn a_correction_ends_an_earlier_name_only_when_the_bank_withdrew_it() {
    let mut sender = Sender::named();
    sender.play_named("b | NEW | a | a@600 | NEW | z | x a | x b");
    assert_eq!(sender.move_feed(2), [500]);
    sender.play("a@600");
    assert_eq!(sender.amounts(), [500, 600]);
    let live = sender.live_reports();
    assert!(
        !live.iter().any(|report| report.ends_with(" b")),
        "{live:?}"
    );
}

/// `a` takes `b` to another day, or back to a pending purchase, and the withdrawal of `a` gives `b` back its own day and state.
#[test]
fn an_earlier_name_goes_back_to_its_own_day_and_state() {
    for (posted, pending) in [("2026-12-02", false), ("2026-12-01", true)] {
        let mut sender = Sender::new();
        sender.play("b | NEW | a");
        let changed = Transaction {
            date: day(posted),
            pending,
            ..sent_by(&sender.account(), "a", 500)
        };
        let from = connection(&sender.setup.path, sender.setup.connection).cursor;
        sender
            .setup
            .apply_as(
                "item-1",
                &from,
                update(vec![], vec![changed], &[], "changed"),
                5,
            )
            .unwrap();
        sender.minute = 6;
        sender.play("NEW | x a");
        let stored = transactions(path(&sender.setup));
        let counted: Vec<_> = stored.iter().filter(|row| row.counted).collect();
        assert_eq!(counted.len(), 1, "{posted} {pending}");
        assert_eq!(counted[0].id, TransactionId(1), "{posted} {pending}");
    }
}

/// The accounts and amounts of the counted transactions, in order.
fn counted_in(sender: &Sender) -> Vec<(AccountId, i64)> {
    let stored = transactions(path(&sender.setup)).into_iter();
    let mut counted: Vec<_> = stored
        .filter(|row| row.counted)
        .map(|row| (row.account, row.amount))
        .collect();
    counted.sort_unstable();
    counted
}

/// The bank sends `a` for its other account, and `b` goes along there and back.
#[test]
fn an_earlier_name_goes_back_to_its_own_account() {
    let mut sender = Sender::new();
    let (bank, account) = (sender.setup.connection, sender.setup.account);
    let other = add_account(&sender.setup.path, bank, "other-0");
    let feed = |sender: &Sender, feed: &str| {
        crate::storage::testing::journal_feed(&sender.setup.path, other, bank, feed);
    };
    feed(&sender, "other-0");
    sender.play("b | NEW | a");
    let from = connection(&sender.setup.path, bank).cursor;
    let moved = update(vec![], vec![sent_by("other-0", "a", 500)], &[], "moved");
    sender.setup.apply_as("item-1", &from, moved, 5).unwrap();
    assert_eq!(counted_in(&sender), [(other, 500)]);
    sender
        .setup
        .raw()
        .execute(
            "UPDATE accounts SET provider_account = 'other-1' WHERE id = ?1",
            [other.0],
        )
        .unwrap();
    feed(&sender, "other-1");
    sender.minute = 6;
    sender.play("NEW | x a");
    assert_eq!(counted_in(&sender), [(account, 500)]);
}

/// The owner moves the first feed, which sent `b`, to a new account, and a later feed of that account takes `b` along. The withdrawal gives `b` its amount back there, not in the account it was in at first.
#[test]
fn an_earlier_name_goes_back_in_the_account_that_the_owner_gave_its_feed() {
    let mut sender = Sender::named();
    let (bank, account) = (sender.setup.connection, sender.setup.account);
    sender.play_named("b | NEW | a");
    let new = sender.correct(bank, "account-1-0", account, None);
    assert_eq!(counted_in(&sender), [(account, 500), (new, 500)]);
    sender.setup.account = new;
    sender.play_named("NEW | c | c@600");
    assert_eq!(counted_in(&sender), [(account, 500), (new, 600)]);
    sender.play_named("NEW | x c");
    assert_eq!(counted_in(&sender), [(account, 500), (new, 500)]);
}

/// The counted transaction at `amount`.
fn counted_at(sender: &Sender, amount: i64) -> TransactionId {
    let stored = transactions(path(&sender.setup));
    let mut rows = stored.iter();
    let row = rows.find(|row| row.counted && row.amount == amount);
    row.unwrap().id
}

/// Changes the category of the counted transaction at `amount`, as `actor` does.
fn recategorize(sender: &Sender, actor: Actor, amount: i64, from: i64, to: i64) -> BatchId {
    let transaction = counted_at(sender, amount);
    let (batch, _) = sender
        .setup
        .by(actor, Operation::Correct, move |journal| {
            journal.correct_transaction(transaction, CategoryId(from), CategoryId(to))
        })
        .unwrap();
    batch.unwrap()
}

/// An agent with a key of its own, whose changes an agent can undo.
fn agent(sender: &Sender) -> Actor {
    let created = sender.setup.owner(Operation::CreateKey, |journal| {
        journal.create_key("claude", KeyKind::Full, &[1; 32])
    });
    Actor::Agent(created.unwrap().1)
}

/// Undoes `batch` as `actor` does.
fn undo_as(sender: &Sender, actor: Actor, batch: BatchId) {
    let undone = sender
        .setup
        .by(actor, Operation::Undo, move |journal| journal.undo(batch));
    undone.unwrap();
}

/// The category follows `b` to 6.00 and back, and `b` alone has it: one that was set at either amount counts from then on, also on the transaction that `b` was on before.
#[test]
fn an_earlier_name_keeps_its_category_on_the_way_back() {
    let mut sender = Sender::new();
    let agent = agent(&sender);
    let [food, rent, books] = ["Test food", "Test rent", "Test books"]
        .map(|name| add_spending_category(path(&sender.setup), name));

    sender.play("b, d");
    categorize(&sender.setup, 1, food);
    sender.play("NEW | a | a@600");
    assert_eq!(
        counted_categories(&sender.setup),
        [(500, None), (600, Some(food))]
    );
    sender.play("NEW | x a");
    assert_eq!(
        counted_categories(&sender.setup),
        [(500, None), (500, Some(food))]
    );
    sender.play("a@600");
    assert_eq!(
        counted_categories(&sender.setup),
        [(500, None), (600, Some(food))]
    );
    let set = recategorize(&sender, agent, 600, food, rent);
    sender.play("NEW | x a");
    assert_eq!(
        counted_categories(&sender.setup),
        [(500, None), (500, Some(rent))]
    );
    assert_journal_explains(&sender.setup);
    undo_as(&sender, agent, set);
    assert_eq!(
        counted_categories(&sender.setup),
        [(500, None), (500, Some(food))]
    );
    let set = recategorize(&sender, agent, 500, food, books);
    sender.play("a@600");
    assert_eq!(
        counted_categories(&sender.setup),
        [(500, None), (600, Some(books))]
    );
    assert_journal_explains(&sender.setup);
    undo_as(&sender, agent, set);
    assert_eq!(
        counted_categories(&sender.setup),
        [(500, None), (600, Some(food))]
    );
}

/// `z` is another purchase with a category of its own, on the transaction that `b` goes back to.
#[test]
fn an_earlier_name_leaves_the_category_of_the_purchase_that_has_its_place() {
    let mut sender = Sender::new();
    let [food, rent] =
        ["Test food", "Test rent"].map(|name| add_spending_category(path(&sender.setup), name));
    sender.play("b | NEW | a | a@600 | NEW | z");
    categorize(&sender.setup, 1, food);
    categorize(&sender.setup, 2, rent);
    sender.play("x a");
    assert_eq!(counted_categories(&sender.setup), [(500, Some(food))]);
}

/// The second feed reports `t-2` on another copy than the third one, and that report comes back too.
#[test]
fn a_purchase_sent_again_brings_back_its_own_report_on_another_copy() {
    let mut sender = Sender::new();
    let before = sender.play("t-3, t-1 | NEW | t-1, t-2 | NEW | t-3, t-2");
    assert_eq!(before, [2, 2, 2]);
    let live = sender.live_reports();
    assert_eq!(sender.play("x t-2 | t-2"), [2, 2]);
    assert_eq!(sender.live_reports(), live);
}

/// Only what ended with a purchase comes back with it: not a purchase that another withdrawal ended at the same time, and not a later name of it.
#[test]
fn a_purchase_sent_again_brings_back_no_report_that_did_not_end_with_it() {
    for (history, counted, ended) in [
        (
            "p0 | p2 | NEW | p3 | x p2, x p3 | p3",
            &[1, 2, 2, 0, 1][..],
            "p2",
        ),
        ("a | NEW | x | x x | NEW | a", &[1, 1, 0, 1], "x"),
        (
            "FILE 1 | FILE 2 | q0, q2 | x q0 | EXCLUDE 2 | x q2 | UNDO",
            &[1, 2, 2, 2, 1, 1, 2],
            "q2",
        ),
    ] {
        let live = assert_counted(history, counted).live_reports();
        assert!(
            !live.iter().any(|report| report.ends_with(ended)),
            "{history}: {live:?}"
        );
    }
}

/// `X` can be a new name of `B` in the first history and of `C` in the second one, and that purchase has reports on two copies. The withdrawal of `X` ends both, as it ends the only report of an earlier name.
#[test]
fn a_withdrawal_ends_an_earlier_name_on_every_copy() {
    assert_counted(
        "B, A | NEW | C | B | NEW | X | A | C | x X | x A",
        &[2, 2, 2, 2, 2, 3, 2, 1],
    );
    assert_counted(
        "C, A | NEW | B | C | NEW | A, B | X | x B | x X | x A",
        &[2, 2, 2, 2, 3, 2, 1, 0],
    );
}

/// A correction says the withdrawal of `t-0` again. When the bank sends it again, every report and every total is as if it had never been withdrawn.
#[test]
fn a_purchase_withdrawn_before_a_correction_comes_back_with_every_report() {
    let corrected = |last: &str| {
        let mut sender = Sender::named();
        sender.play("p0, p1, p2, p3");
        sender.connect_again();
        sender.name_feed();
        sender.play("t-0@600, t-1, t-2");
        sender.replace_feed();
        sender.name_feed();
        sender.play(last);
        let (connection, feed) = (sender.setup.connection, sender.account());
        let account = sender.setup.account;
        sender.correct(connection, &feed, account, None);
        sender
    };
    let kept = corrected("t-0, t-3, t-4");
    let mut again = corrected("t-0, t-3, t-4 | x t-0");
    assert_ne!(again.live_reports(), kept.live_reports());
    again.play("t-0");
    assert_eq!(
        (again.live_reports(), again.amounts()),
        (kept.live_reports(), kept.amounts())
    );
}

/// `c` is a new name of `a`, and the bank withdrew only `c`, before the feed that a correction moves sent it again. In the account of its own feed, `a` was never withdrawn, so it stays there, and the three purchases of the moved feed are counted beside it.
#[test]
fn a_moved_feed_leaves_a_purchase_that_the_bank_never_withdrew() {
    let mut sender = Sender::named();
    sender.play_named("d, a | REMOVE | b, a | NEW | c | NEW | x c | b, d | c");
    assert_eq!(sender.amounts(), [500, 500, 500]);
    let (connection, feed) = (sender.setup.connection, sender.account());
    let account = sender.setup.account;
    sender.correct(connection, &feed, account, None);
    let live = sender.live_reports();
    assert_eq!(sender.amounts(), [500, 500, 500, 500], "{live:?}");
}

/// A correction stores again which withdrawn link ended each report. The bank withdraws `t-0`, which ends the report of `p0` too, and a correction moves the feed away and back.
#[test]
fn a_correction_stores_what_ended_each_report_again() {
    let mut sender = Sender::named();
    sender.play("p0, p1");
    sender.connect_again();
    sender.name_feed();
    let account = sender.setup.account;
    let (connection, feed) = (sender.setup.connection, sender.account());
    assert_eq!(sender.play("t-0, t-1"), [2]);
    let before = sender.live_reports();
    assert_eq!(sender.play("x t-0"), [1]);
    let new = sender.correct(connection, &feed, account, None);
    sender.correct(connection, &feed, new, Some(account));

    let ended = endings(path(&sender.setup));
    let (_, withdrawn) = *ended.last().unwrap();
    let with_it = ended.iter().filter(|(_, by)| *by == withdrawn);
    assert_eq!(with_it.count(), 2, "{ended:?}");
    assert_eq!(sender.play("t-0"), [2]);
    assert_eq!(sender.live_reports(), before);
}

/// A correction repeats only what the bank itself said. A report that ended or came back along with another purchase is no word of the bank, and the two can stand on two accounts after the correction. `place` is the corrected feed of the connection. Each count is the one of a feed that belonged to the right account from its start.
#[test]
fn a_correction_repeats_only_what_the_bank_said() {
    for (history, place, before, after) in [
        // The withdrawal of `d` ended `c` too. In the right account `d` was never `c`.
        ("c | a | NEW | c | NEW | d | x d", 1, 1, 1),
        // The withdrawal of `d` ended `a`, which the bank never withdrew.
        ("a | NEW | d | x d", 0, 0, 1),
        // The bank withdrew `a` itself, and it only came back along with `c`.
        ("a | NEW | c | x c, x a | c", 0, 1, 1),
        ("a | NEW | c | x a, x c | c", 0, 1, 1),
        // The update that sent `c` again withdrew `a`, which only came back along with it.
        ("a | NEW | c | x c | x a, c", 0, 1, 1),
        ("a | NEW | c | x c | x a, c", 1, 1, 1),
        ("a | NEW | c | x c | x a & c", 0, 1, 1),
        ("a | NEW | c | x c | x a & c", 1, 1, 1),
        ("a | NEW | c | x c | c & x a", 0, 1, 1),
        // Two replaced feeds reported `a`, and the bank withdrew it in the update that sent `c` again.
        ("a | NEW | a | NEW | c | x c | x a, c", 0, 1, 1),
        ("a | NEW | a | NEW | c | x c | x a, c", 1, 1, 1),
        // The withdrawal of `a` ended `c` too, and `c` brought the report of the replaced feed under `a` back.
        ("c | NEW | a | NEW | a | x a, c", 1, 1, 1),
        // The correction withdraws the later name `c` first again, so `a` ends along with it and comes back with it.
        ("a, b | NEW | c | x c, x a | c | NEW | c", 2, 2, 2),
        // The bank withdrew `d` itself after `d` had ended along with `c`.
        ("b, d | NEW | b, c | x c, b | a, x d", 1, 2, 2),
    ] {
        let mut sender = Sender::named();
        sender.play_named(history);
        assert_eq!(sender.amounts().len(), before, "{history}");
        assert_eq!(sender.move_feed(place).len(), after, "{history}");
    }
}

/// A journal from before upgrade step 24 does not tell what ended a report, so a correction repeats it as the bank's word, and also that it came back. `later` is what the feeds say after the upgrade.
#[test]
fn a_correction_repeats_what_an_older_journal_does_not_tell_as_before() {
    for (history, later, place, before, after) in [
        ("a | NEW | d | x d", "", 0, vec![], vec![]),
        (
            "a | NEW | c | x c, x a | c",
            "",
            0,
            vec![500],
            vec![500, 500],
        ),
        // `a` ended along with `c` before the upgrade and came back along with it after a withdrawal that the journal tells about.
        (
            "a, b | NEW | c, e | x c",
            "x e | c",
            0,
            vec![500],
            vec![500, 500, 500],
        ),
        // Two replaced feeds reported `a`, and both reports came back with `c`.
        (
            "a | NEW | a | NEW | c | x c",
            "c",
            1,
            vec![500],
            vec![500, 500],
        ),
        // `a` came back with `c` and then only went along to 6.00, which the journal tells.
        (
            "a | NEW | c | x c",
            "c | c@600",
            0,
            vec![600],
            vec![500, 600],
        ),
    ] {
        let mut sender = Sender::named();
        sender.play_named(history);
        let raw = sender.setup.raw();
        raw.execute_batch(
            "UPDATE transaction_links SET ended_by_link_id = NULL;
             DROP TRIGGER journal_entries_are_never_deleted;
             DELETE FROM journal_entries WHERE field IN ('ended_by', 'withdrawn');",
        )
        .unwrap();
        if !later.is_empty() {
            sender.play_named(later);
        }
        assert_eq!(sender.amounts(), before, "{history} | {later}");
        assert_eq!(sender.move_feed(place), after, "{history} | {later}");
    }
}

/// The history shows the withdrawal of a report that had ended before as an entry of the sync, on the link, and the undo of an agent's batch from before it takes back the category alone.
#[test]
fn a_journaled_withdrawal_is_shown_and_stands_in_no_way_of_an_undo() {
    let mut sender = Sender::new();
    sender.play("a, b");
    let coffee = add_spending_category(path(&sender.setup), "Test coffee");
    let (_, agent) = sender
        .setup
        .owner(Operation::CreateKey, |journal| {
            journal.create_key("claude", KeyKind::Full, &[1; 32])
        })
        .unwrap();
    let (batch, _) = sender
        .setup
        .by(Actor::Agent(agent), Operation::Classify, move |journal| {
            journal.classify(TransactionId(1), CategoryId(coffee), None)
        })
        .unwrap();
    let batch = batch.unwrap();
    sender.play("NEW | c | x c | x a");
    sender
        .setup
        .by(Actor::Agent(agent), Operation::Undo, move |journal| {
            journal.undo(batch)
        })
        .unwrap();
    let category: Option<i64> = sender
        .setup
        .raw()
        .query_row(
            "SELECT category_id FROM transactions WHERE id = 1",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(category, None);

    let history = sender
        .setup
        .database
        .read(|reader| reader.history(&crate::storage::HistoryFilter::default(), None, 100))
        .blocking_recv()
        .unwrap()
        .unwrap();
    let withdrawn: Vec<_> = history
        .iter()
        .filter(|entry| entry.field.as_deref() == Some("withdrawn"))
        .collect();
    assert_eq!(withdrawn.len(), 1);
    let shown = serde_json::to_value(withdrawn[0]).unwrap();
    assert_eq!(shown["operation"], "provider_sync", "{shown}");
    assert_eq!(
        shown["record"],
        serde_json::json!({ "transaction_link": 1 }),
        "{shown}"
    );
    assert_eq!(shown["new"], true, "{shown}");
    assert_eq!(shown["undone_by"], serde_json::Value::Null, "{shown}");
}

/// The bank changes a purchase under its new name, and the report under its earlier name moves with it. A correction does not repeat that change for the earlier name, because the bank never sent it.
#[test]
fn a_change_of_a_purchase_says_nothing_of_its_earlier_name() {
    for (history, place, before, after) in [
        ("a | NEW | b | b@600", 0, vec![600], vec![500, 600]),
        ("a | NEW | b | b@600", 1, vec![600], vec![500, 600]),
        (
            "c | a | NEW | c | NEW | d | d@600",
            1,
            vec![500, 600],
            vec![500, 600],
        ),
    ] {
        let mut sender = Sender::named();
        sender.play_named(history);
        assert_eq!(sender.amounts(), before, "{history}");
        assert_eq!(sender.move_feed(place), after, "{history}, feed {place}");
    }
}

/// The bank sends the new name of a purchase again as pending. In the account of its own feed the purchase stays posted under its earlier name.
#[test]
fn a_purchase_that_is_pending_again_leaves_its_earlier_name_posted() {
    let mut sender = Sender::named();
    sender.play_named("a | NEW | b");
    let sent = Transaction {
        pending: true,
        ..sent_by(&sender.account(), "b", 500)
    };
    let from = connection(path(&sender.setup), sender.setup.connection).cursor;
    let changes = update(vec![sent], vec![], &[], "pending");
    sender
        .setup
        .apply_as("item-1", &from, changes, sender.minute + 1)
        .unwrap();
    assert_eq!(sender.amounts(), Vec::<i64>::new());
    assert_eq!(sender.move_feed(1), [500]);
}

/// The bank withdraws `a` after `a` had ended along with `c`. Nothing changes, and the journal keeps that the bank said so.
#[test]
fn a_withdrawal_of_a_report_that_had_ended_along_with_another_is_journaled() {
    let withdrawals = |history: &str| {
        let mut sender = Sender::new();
        sender.play(history);
        let entries = entries(path(&sender.setup));
        let entries = entries
            .into_iter()
            .filter(|entry| entry.field.as_deref() == Some("withdrawn"));
        entries
            .map(|entry| (entry.record, entry.old, entry.new))
            .collect::<Vec<_>>()
    };
    let link = ("transaction_link_id", 1);
    let entry = vec![(link, None, Some("true".to_owned()))];
    assert_eq!(withdrawals("a, b | NEW | c | x c | x a"), entry);
    assert_eq!(withdrawals("a, b | NEW | c | x a, x c"), entry);
    assert_eq!(withdrawals("a, b | NEW | c | x c"), []);
    assert_eq!(withdrawals("a, b | NEW | c | x a | x c | x a"), []);
}

/// After the bank was removed and connected again, a purchase joins its stored copy only with the same account, amount and posted date, so one the bank now sends a day later is counted as a second purchase. #377 checks whether a real bank shifts dates that way: if it leads to another rule, this test changes with it.
#[test]
fn a_purchase_sent_a_day_later_after_the_bank_is_connected_again_is_counted_as_a_second_one() {
    let setup = setup();
    setup.apply(
        update(
            vec![posted("t-1", 500, "2026-12-01", "SHOP")],
            vec![],
            &[],
            "c1",
        ),
        0,
    );
    setup
        .database
        .remove_connection(setup.connection, now(1))
        .blocking_recv()
        .unwrap()
        .unwrap();
    let again = add_connection(path(&setup), "item-2", "sentinel-access-token-2");
    setup
        .raw()
        .execute(
            "UPDATE accounts SET closed = 0, provider_connection_id = ?1, provider_account = ?2 WHERE id = ?3",
            rusqlite::params![again.0, NEW_FEED, setup.account.0],
        )
        .unwrap();
    let shifted = Transaction {
        account_id: NEW_FEED.to_owned(),
        ..posted("n-1", 500, "2026-12-02", "SHOP")
    };
    setup
        .database
        .apply_changes(
            again,
            "item-2".to_owned(),
            String::new(),
            update(vec![shifted], vec![], &[], "d1"),
            now(2),
        )
        .blocking_recv()
        .unwrap()
        .unwrap();
    let counted: Vec<(AccountId, String, i64)> = transactions(path(&setup))
        .into_iter()
        .filter(|transaction| transaction.counted)
        .map(|transaction| {
            (
                transaction.account,
                transaction.posted_date,
                transaction.amount,
            )
        })
        .collect();
    assert_eq!(
        counted,
        [
            (setup.account, "2026-12-01".to_owned(), 500),
            (setup.account, "2026-12-02".to_owned(), 500),
        ]
    );
    assert_eq!(setup.counted_amounts().iter().sum::<i64>(), 1_000);
}

/// A later page overrules what an earlier one said of an identifier, and what a withdrawal ends or brings back follows from what is left.
#[test]
fn a_later_page_decides_which_withdrawals_end_a_purchase_and_its_earlier_names() {
    for (history, amounts) in [
        // The withdrawal of `c` is overruled, so `a`, its earlier name, stays too.
        ("a, b | NEW | c | x c & c", vec![500, 500]),
        ("a, b | NEW | c | x c & c@600", vec![500, 600]),
        // `c` was sent first and withdrawn later, and ends with `a`.
        ("a, b | NEW | c | c & x c", vec![500]),
        ("a, b | NEW | c | c@600 & x c", vec![500]),
        ("a, b | NEW | c | c & x c | c", vec![500, 500]),
        // `a` and `c` are withdrawn on two pages of one update, in either order.
        ("a, b | NEW | c | x a & x c | c", vec![500, 500]),
        ("a, b | NEW | c | x c & x a | c", vec![500, 500]),
        // Only the withdrawal of `a` is left, so `c` is a name of `b`.
        ("a, b | NEW | c | x a, x c & c", vec![500]),
    ] {
        let mut sender = Sender::new();
        sender.play(history);
        assert_eq!(sender.amounts(), amounts, "{history}");
    }
}

/// The bank sends `b` and `d` and withdraws `b` in one update. It sent both at once, so they are two purchases for certain, and both are counted when `b` comes again under the same identifier from a new feed.
#[test]
fn a_purchase_sent_and_withdrawn_in_one_update_is_counted_when_it_comes_again() {
    let setup = setup();
    let both = vec![from_first_feed("b", 500), from_first_feed("d", 500)];
    setup.apply(update(both, vec![], &["b"], "c1"), 0);
    assert_eq!(setup.counted_amounts(), [500]);
    setup.replace_feed();
    setup.apply(update(vec![from_new_feed("b", 500)], vec![], &[], "c2"), 1);
    assert_eq!(setup.counted_amounts(), [500, 500]);
}

#[test]
fn a_purchase_sent_on_one_page_and_withdrawn_on_a_later_one_is_counted_when_it_comes_again() {
    assert_counted("b, d & x b | NEW | b", &[1, 2]);
}

/// `b` can be the new identifier of `d`, which the removed connection reported, so it is counted once, and its withdrawal in the update that sent it takes `d` away at no time.
#[test]
fn a_purchase_sent_and_withdrawn_in_one_update_ends_no_equal_one_of_a_removed_connection() {
    assert_counted("d | REMOVE | b, x b | b | e", &[1, 1, 1, 2]);
}

/// The new feed sends `b` and `d` at once, so they are two purchases, although the old feed knew `b` before.
#[test]
fn a_purchase_an_earlier_feed_knew_is_counted_after_a_new_one_sent_and_withdrew_it() {
    assert_counted("b | x b | NEW | b, d, x b | NEW | b", &[1, 0, 1, 2]);
    assert_counted("b, e | x b | NEW | b, x b | NEW | b", &[2, 1, 1, 2]);
    // The report of `a` comes back along with `c`, its later name, in the update that sends and withdraws `a`.
    assert_counted("a | NEW | c | x c | c, a, x a | NEW | a", &[1, 1, 0, 1, 2]);
}

/// The update withdraws `b`, whose report by the old feed was live, and nothing else stops counting: `a` and the purchases of a removed connection stay.
#[test]
fn a_purchase_sent_and_withdrawn_in_one_update_ends_no_other_live_report() {
    assert_counted("b | NEW | b, d, x b | NEW | b", &[1, 1, 2]);
    assert_counted("a, b | NEW | b, x b | NEW | b", &[2, 1, 2]);
    assert_counted("a, b | NEW | b, d, x b | NEW | b", &[2, 1, 2]);
    assert_counted("a, b | REMOVE | b, x b | b | NEW | b", &[2, 2, 2, 2]);
    assert_counted("a, b | REMOVE | b, d, x b | NEW | b", &[2, 2, 2]);
    assert_counted(
        "p, q | REMOVE | a, b | NEW | b, d, x b | NEW | b",
        &[2, 2, 2, 2],
    );
}

/// The purchase that one update sent and withdrew is stored, but it is not counted, no feed reports it, and it waits for no category. The same update again changes nothing.
#[test]
fn a_purchase_sent_and_withdrawn_in_one_update_is_stored_once_and_reported_by_nothing() {
    let mut sender = Sender::new();
    for _ in 0..2 {
        assert_eq!(sender.play("b, d, x b"), [1]);
        assert_eq!(sender.live_reports(), ["account-1-0 d"]);
        let stored: Vec<bool> = transactions(path(&sender.setup))
            .into_iter()
            .map(|transaction| transaction.counted)
            .collect();
        assert_eq!(stored, [true, false]);
    }
}

/// The feed that sent `b` and `d` and withdrew `b` belongs to a new account after a correction, or to the first one again after a second one. Both purchases are counted there when `b` comes again, before the corrections or after them.
#[test]
fn a_correction_moves_a_purchase_that_was_sent_and_withdrawn_in_one_update() {
    for sent in ["b, d, x b", "b, d & x b"] {
        for (back, first) in [(false, false), (true, false), (false, true), (true, true)] {
            let mut sender = Sender::named();
            sender.play_named("o@700 | REMOVE");
            sender.play(sent);
            if first {
                sender.play("b");
            }
            let account = sender.setup.account;
            let (connection, feed) = (sender.setup.connection, sender.account());
            let mut holder = sender.correct(connection, &feed, account, None);
            assert_ne!(holder, account);
            if back {
                holder = sender.correct(connection, &feed, holder, Some(account));
            }
            if !first {
                assert_eq!(sender.amounts(), [500, 700], "{sent}, back {back}");
                sender.play("b");
            }
            let mut counted: Vec<_> = transactions(path(&sender.setup))
                .into_iter()
                .filter(|transaction| transaction.counted)
                .map(|transaction| (transaction.amount, transaction.account))
                .collect();
            counted.sort_unstable();
            assert_eq!(
                counted,
                [(500, holder), (500, holder), (700, account)],
                "{sent}, back {back}, first {first}"
            );
        }
    }
}

/// `o` was reported by the removed connection, and a correction moves that account away and back. It says the updates of the new connection again, which sent `b` and `d` at once.
#[test]
fn a_correction_repeats_a_purchase_that_was_sent_and_withdrawn_in_one_update() {
    for (history, before, away) in [
        ("o | REMOVE | b, d, x b | NEW | b", 2, 3),
        ("o | REMOVE | b, d & x b | NEW | b", 2, 3),
        ("o | REMOVE | b | x b | NEW | b, d, x b | NEW | b", 2, 3),
        ("o | REMOVE | b | NEW | b, d, x b | NEW | b", 2, 3),
        ("o | REMOVE | b, x b", 1, 1),
        ("o | REMOVE | b, x b | b", 1, 2),
    ] {
        let mut sender = Sender::named();
        let (connection, feed) = (sender.setup.connection, sender.account());
        let account = sender.setup.account;
        sender.play_named(history);
        assert_eq!(sender.amounts().len(), before, "{history}");
        let new = sender.correct(connection, &feed, account, None);
        assert_eq!(sender.amounts().len(), away, "{history}, away");
        sender.correct(connection, &feed, new, Some(account));
        assert_eq!(sender.amounts().len(), before, "{history}, back");
    }
}

/// `b` is pending when one update sends and withdraws it beside `d`, and posted when a new feed sends it, so both are counted.
#[test]
fn a_pending_purchase_sent_and_withdrawn_in_one_update_is_counted_when_it_is_posted() {
    let setup = setup();
    let waiting = Transaction {
        pending: true,
        ..from_first_feed("b", 500)
    };
    let sent = vec![waiting, from_first_feed("d", 500)];
    let applied = setup.apply(update(sent, vec![], &["b"], "c1"), 0);
    assert_eq!((applied.added, applied.removed), (1, 0));
    assert_eq!(setup.counted_amounts(), [500]);
    setup.replace_feed();
    setup.apply(update(vec![from_new_feed("b", 500)], vec![], &[], "c2"), 1);
    assert_eq!(setup.counted_amounts(), [500, 500]);
}

/// One update sends a pending purchase, withdraws it and sends its posting: the posting is counted once and linked to the pending one it replaced.
#[test]
fn a_pending_purchase_withdrawn_and_posted_in_one_update_is_counted_once() {
    let setup = setup();
    let sent = vec![
        pending("t-p", 2834, "2026-12-02", "COFFEE SHOP"),
        replacing("t-posted", Some("t-p")),
    ];
    let applied = setup.apply(update(sent, vec![], &["t-p"], "c1"), 0);
    assert_eq!(
        (applied.added, applied.removed, applied.replaced_pending),
        (1, 0, 1)
    );
    assert_eq!(setup.counted_amounts(), [2834]);
    assert_eq!(pending_line(&setup), 0);
}

#[test]
fn a_purchase_sent_and_withdrawn_for_an_unknown_account_is_not_stored() {
    let setup = setup();
    let sent = vec![sent_by("account-unknown", "b", 500)];
    setup.apply(update(sent, vec![], &["b"], "c1"), 0);
    assert!(transactions(path(&setup)).is_empty());
}

/// A file reports the purchase too, before the update or after it.
#[test]
fn a_file_counts_beside_a_purchase_sent_and_withdrawn_in_one_update() {
    assert_counted("FILE 1 | b, x b | b | EXCLUDE 1 | UNDO", &[1, 1, 1, 1, 1]);
    assert_counted("FILE 1 | b, x b | EXCLUDE 1 | b", &[1, 1, 0, 1]);
    assert_counted(
        "b, d, x b | FILE 2 | NEW | b | EXCLUDE 1 | UNDO",
        &[1, 2, 2, 2, 2],
    );
}

/// The new feed sends `b` and withdraws it at once, at its old amount or another one, after the old feed had it with a category. `b` has the category again when it comes back.
#[test]
fn a_purchase_sent_and_withdrawn_in_one_update_keeps_its_earlier_category() {
    for (history, amount) in [
        ("x b | NEW | b, x b | NEW | b", 500),
        ("NEW | b, x b | NEW | b", 500),
        ("x b | NEW | b@600, x b | NEW | b@600", 600),
        (
            "FILE 1 | x b | EXCLUDE 1 | NEW | b@600, x b | NEW | b@600",
            600,
        ),
    ] {
        let mut sender = Sender::new();
        sender.play("b");
        let lunch = add_spending_category(path(&sender.setup), "Test lunch");
        classify(path(&sender.setup), TransactionId(1), lunch);
        sender.play(history);
        assert_eq!(
            counted_categories(&sender.setup),
            [(amount, Some(lunch))],
            "{history}"
        );
    }
}

/// The bank sends its last update again. No batch, journal entry, link or purchase is written, also when an older feed or a removed connection reported the purchase before.
#[test]
fn an_update_that_sends_and_withdraws_a_purchase_changes_nothing_the_second_time() {
    for (before, update) in [
        ("", "b, d, x b"),
        ("", "b, d & x b"),
        ("b | NEW", "b, x b"),
        ("b | NEW", "b & x b"),
        ("b | x b | NEW", "b, d, x b"),
        ("b | NEW | b | NEW", "b, d & x b"),
        ("b | NEW | b@600 | x b | NEW", "b, x b"),
        ("b, d | REMOVE | b | NEW", "b, d, x b"),
        ("a | NEW | c | x c", "c, a, x a"),
        ("b | NEW | b | x b", "b, x b"),
    ] {
        let mut sender = Sender::new();
        if !before.is_empty() {
            sender.play(before);
        }
        let counted = sender.play(update);
        let first = (sender.written(), sender.live_reports());
        for _ in 0..2 {
            assert_eq!(sender.play(update), counted, "{before} | {update}");
            assert_eq!(
                (sender.written(), sender.live_reports()),
                first,
                "{before} | {update}"
            );
        }
    }
}
