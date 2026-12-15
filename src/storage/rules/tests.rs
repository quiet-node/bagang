use crate::storage::testing::{add_rule, rules, undo_rule};
use crate::storage::{DATABASE_FILE, Opened, open};
use rusqlite::Connection;

fn refused(conn: &Connection, sql: &str) {
    assert!(conn.execute_batch(sql).is_err(), "accepted: {sql}");
}

fn schema() -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(DATABASE_FILE);
    let Opened::Ready(database) = open(&path).unwrap() else {
        panic!("a new database is never newer");
    };
    drop(database);
    (dir, path)
}

#[test]
fn two_rules_in_force_never_hold_the_same_text_and_an_undone_one_frees_it() {
    let (_dir, path) = schema();
    let first = add_rule(&path, "Starbucks", 2);
    let conn = Connection::open(&path).unwrap();
    refused(
        &conn,
        "INSERT INTO rules (text, folded_text, category_id, created_batch_id) VALUES ('STARBUCKS', 'starbucks', 1, 1)",
    );
    undo_rule(&path, first);
    let second = add_rule(&path, "STARBUCKS", 1);
    let stored = rules(&path);
    assert_eq!(
        stored
            .iter()
            .map(|rule| (rule.id, rule.folded_text.as_str(), rule.in_force))
            .collect::<Vec<_>>(),
        [(first, "starbucks", false), (second, "starbucks", true)]
    );
}

#[test]
fn a_rule_is_kept_with_its_text_and_batch_and_its_undo_is_recorded_once() {
    let (_dir, path) = schema();
    let rule = add_rule(&path, "Starbucks", 2);
    let conn = Connection::open(&path).unwrap();
    refused(&conn, "DELETE FROM rules");
    refused(&conn, "UPDATE rules SET text = 'Costa'");
    refused(&conn, "UPDATE rules SET folded_text = 'costa'");
    refused(&conn, "UPDATE rules SET created_batch_id = 2");
    refused(
        &conn,
        "INSERT INTO rules (text, folded_text, category_id, created_batch_id) VALUES ('ab', 'ab', 1, 1)",
    );
    conn.execute_batch("UPDATE rules SET category_id = 1")
        .unwrap();
    undo_rule(&path, rule);
    refused(&conn, "UPDATE rules SET undone_by_batch_id = NULL");
    refused(&conn, "UPDATE rules SET undone_by_batch_id = 1");
}

// The journal property of ADR-0026 decision 3 for classify and rules: every change has its journal entry, written in the same transaction, and a preview or a refusal writes none.

use crate::storage::testing::{
    StoredEntry, add_account, add_connection, add_transaction, entries, transactions,
};
use crate::storage::{
    Actor, CategoryId, Database, Mode, NewBatch, Operation, StorageError, TransactionId,
};
use proptest::prelude::*;
use std::collections::BTreeMap;

const DESCRIPTIONS: [&str; 6] = [
    "SQ *STARBUCKS 1",
    "starbucks   2",
    "COSTA 3",
    "AIRPORT CAFE",
    "AIR CANADA",
    "BOOK\u{200b}SHOP",
];
const TEXTS: [&str; 6] = [
    "starbucks",
    "COSTA",
    "air",
    "airport cafe",
    "bookshop",
    "zzz",
];

#[derive(Clone, Debug)]
enum Step {
    Direct {
        transaction: usize,
        category: i64,
        preview: bool,
    },
    Merchant {
        transaction: usize,
        category: i64,
        text: usize,
        preview: bool,
    },
    Arrive {
        description: usize,
    },
}

fn step() -> impl Strategy<Value = Step> {
    prop_oneof![
        (0..8usize, 1..4i64, any::<bool>()).prop_map(|(transaction, category, preview)| {
            Step::Direct {
                transaction,
                category,
                preview,
            }
        }),
        (0..8usize, 1..4i64, 0..TEXTS.len(), any::<bool>()).prop_map(
            |(transaction, category, text, preview)| Step::Merchant {
                transaction,
                category,
                text,
                preview
            }
        ),
        (0..DESCRIPTIONS.len()).prop_map(|description| Step::Arrive { description }),
    ]
}

fn write(
    database: &Database,
    operation: Operation,
    mode: Mode,
    change: impl FnOnce(&mut crate::storage::Journal<'_>) -> Result<(), StorageError> + Send + 'static,
) -> bool {
    let batch = NewBatch {
        actor: Actor::Owner,
        operation,
        now: jiff::Timestamp::from_millisecond(1_765_000_000_000).unwrap(),
    };
    database
        .write(batch, mode, change)
        .blocking_recv()
        .unwrap()
        .is_ok()
}

/// The last `category` entry of each transaction, as JSON.
fn last_categories(entries: &[StoredEntry]) -> BTreeMap<i64, serde_json::Value> {
    let mut last = BTreeMap::new();
    for entry in entries {
        if entry.record.0 == "transaction_id" && entry.field.as_deref() == Some("category") {
            last.insert(
                entry.record.1,
                serde_json::from_str(entry.new.as_deref().unwrap()).unwrap(),
            );
        }
    }
    last
}

proptest! {
    #![proptest_config(crate::storage::proptest_cases::config(48))]

    #[test]
    fn every_category_and_rule_has_its_entry_and_a_preview_or_refusal_writes_none(
        steps in prop::collection::vec(step(), 1..12)
    ) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(DATABASE_FILE);
        let Opened::Ready(database) = open(&path).unwrap() else {
            panic!("a new database is never newer");
        };
        let connection = add_connection(&path, "item-1", "token");
        let account = add_account(&path, connection, "account-1");
        for description in &DESCRIPTIONS[..3] {
            add_transaction(&path, account, "2026-12-01", description, "posted");
        }
        for step in steps {
            let before = entries(&path).len();
            let held = transactions(&path).len();
            let saved = match step {
                Step::Direct { transaction, category, preview } => {
                    let id = TransactionId(i64::try_from(transaction % held).unwrap() + 1);
                    let mode = if preview { Mode::Preview } else { Mode::Save };
                    let ok = write(&database, Operation::Classify, mode, move |journal| {
                        journal.classify(id, CategoryId(category), None).map(drop)
                    });
                    ok && !preview
                }
                Step::Merchant { transaction, category, text, preview } => {
                    let id = TransactionId(i64::try_from(transaction % held).unwrap() + 1);
                    let mode = if preview { Mode::Preview } else { Mode::Save };
                    let ok = write(&database, Operation::Classify, mode, move |journal| {
                        journal.classify(id, CategoryId(category), Some(&crate::bank_text::BankText::new(TEXTS[text].to_owned()))).map(drop)
                    });
                    ok && !preview
                }
                Step::Arrive { description } => {
                    let id = add_transaction(&path, account, "2026-12-02", DESCRIPTIONS[description], "posted");
                    write(&database, Operation::ProviderSync, Mode::Save, move |journal| {
                        journal.apply_rules(&[id]).map(drop)
                    })
                }
            };
            if !saved {
                prop_assert_eq!(entries(&path).len(), before, "a preview or a refusal wrote an entry");
            }
        }
        let journal = entries(&path);
        let last = last_categories(&journal);
        for stored in transactions(&path) {
            let expected = match (stored.category, stored.category_set_by, stored.category_set_by_rule) {
                (None, None, None) => None,
                (Some(category), Some(batch), None) => Some(serde_json::json!({"category": category, "set_by": {"batch": batch.0}})),
                (Some(category), None, Some(rule)) => Some(serde_json::json!({"category": category, "set_by": {"rule": rule.0}})),
                other => panic!("a category names one setter: {other:?}"),
            };
            prop_assert_eq!(last.get(&stored.id.0).cloned(), expected);
        }
        for rule in rules(&path) {
            let made: Vec<&StoredEntry> = journal.iter().filter(|e| e.record == ("rule_id", rule.id.0)).collect();
            prop_assert_eq!(made.len(), 1);
            let value: serde_json::Value = serde_json::from_str(made[0].new.as_deref().unwrap()).unwrap();
            prop_assert_eq!(value, serde_json::json!({"text": rule.text, "category": rule.category}));
        }
    }
}
