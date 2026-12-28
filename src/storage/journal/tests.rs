use super::{Actor, BatchId, Mode, NewBatch, Operation, write_batch};
use crate::storage::connection::{self, Role};
use crate::storage::upgrade::{self, STEPS};
use crate::storage::{KeyId, KeyKind, StorageError};
use proptest::prelude::*;
use rusqlite::Connection;
use serde_json::{Value, json};
use std::collections::BTreeMap;

const NOW: i64 = 1_765_000_000_000;

fn writer() -> (tempfile::TempDir, Connection) {
    let dir = tempfile::tempdir().unwrap();
    let mut conn = connection::open(&dir.path().join("test.db"), Role::Writer).unwrap();
    upgrade::run(&mut conn, STEPS).unwrap();
    (dir, conn)
}

fn batch(actor: Actor, operation: Operation, now: i64) -> NewBatch {
    NewBatch {
        actor,
        operation,
        now: jiff::Timestamp::from_millisecond(now).unwrap(),
    }
}

fn count(conn: &Connection, table: &str) -> i64 {
    let sql = match table {
        "batches" => "SELECT count(*) FROM batches",
        "journal_entries" => "SELECT count(*) FROM journal_entries",
        "keys" => "SELECT count(*) FROM keys",
        other => panic!("{other}"),
    };
    conn.query_row(sql, [], |row| row.get(0)).unwrap()
}

/// Every key row under its column names, the hash left out as a journal entry leaves it out.
fn keys_as_json(conn: &Connection) -> BTreeMap<i64, Value> {
    let mut statement = conn
        .prepare("SELECT id, name, kind, created_batch_id, removed_at FROM keys")
        .unwrap();
    statement
        .query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                json!({
                    "name": row.get::<_, String>(1)?,
                    "kind": row.get::<_, String>(2)?,
                    "created_batch_id": row.get::<_, i64>(3)?,
                    "removed_at": row.get::<_, Option<i64>>(4)?,
                }),
            ))
        })
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

/// Rebuilds every key from the journal alone, entry by entry in identifier order.
fn keys_from_journal(conn: &Connection) -> BTreeMap<i64, Value> {
    let mut statement = conn
        .prepare("SELECT key_id, field, old_value, new_value FROM journal_entries ORDER BY id")
        .unwrap();
    let entries = statement
        .query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, Option<String>>(3)?,
            ))
        })
        .unwrap();
    let mut keys = BTreeMap::new();
    for entry in entries {
        let (key, field, old, new) = entry.unwrap();
        let parse = |text: Option<String>| {
            text.map_or(Value::Null, |text| serde_json::from_str(&text).unwrap())
        };
        match field {
            None => {
                assert!(old.is_none(), "a whole-record entry has no old value");
                assert!(
                    keys.insert(key, parse(new)).is_none(),
                    "key {key} created twice"
                );
            }
            Some(field) => {
                let row = keys.get_mut(&key).unwrap();
                assert_eq!(
                    row[&field],
                    parse(old),
                    "the old value of {field} on key {key}"
                );
                row[&field] = parse(new);
            }
        }
    }
    keys
}

#[test]
fn a_change_and_its_entry_are_written_in_one_batch() {
    let (_dir, mut conn) = writer();
    let (batch_id, key) = write_batch(
        &mut conn,
        &batch(Actor::Owner, Operation::CreateKey, NOW),
        Mode::Save,
        |journal| journal.create_key("agent", KeyKind::Sorter, &[0xab; 32]),
    )
    .unwrap();
    let batch_id = batch_id.unwrap();
    let row: (i64, String, Option<i64>, String) = conn
        .query_row(
            "SELECT created_at, actor, agent_key_id, operation FROM batches WHERE id = ?1",
            [batch_id.0],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .unwrap();
    assert_eq!(
        row,
        (NOW, String::from("owner"), None, String::from("create_key"))
    );
    let entry: (i64, Option<String>, Option<String>, String) = conn
        .query_row(
            "SELECT key_id, field, old_value, new_value FROM journal_entries WHERE batch_id = ?1",
            [batch_id.0],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .unwrap();
    assert_eq!(entry.0, key.0);
    assert_eq!(entry.1, None);
    assert_eq!(entry.2, None);
    assert_eq!(
        serde_json::from_str::<Value>(&entry.3).unwrap(),
        json!({
            "name": "agent",
            "kind": "sorter",
            "created_batch_id": batch_id.0,
            "removed_at": null,
        })
    );
}

#[test]
fn a_batch_records_an_agent_actor_by_its_key() {
    let (_dir, mut conn) = writer();
    let (_, key) = write_batch(
        &mut conn,
        &batch(Actor::Owner, Operation::CreateKey, NOW),
        Mode::Save,
        |journal| journal.create_key("agent", KeyKind::Full, &[1; 32]),
    )
    .unwrap();
    let (agent_batch, _) = write_batch(
        &mut conn,
        &batch(Actor::Agent(key), Operation::CreateKey, NOW + 1),
        Mode::Save,
        |journal| journal.create_key("helper", KeyKind::ReadOnly, &[2; 32]),
    )
    .unwrap();
    let (engine_batch, _) = write_batch(
        &mut conn,
        &batch(Actor::Engine, Operation::CreateKey, NOW + 2),
        Mode::Save,
        |journal| journal.create_key("engine", KeyKind::ReadOnly, &[3; 32]),
    )
    .unwrap();
    let actor = |id: BatchId| -> (String, Option<i64>) {
        conn.query_row(
            "SELECT actor, agent_key_id FROM batches WHERE id = ?1",
            [id.0],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap()
    };
    assert_eq!(
        actor(agent_batch.unwrap()),
        (String::from("agent"), Some(key.0))
    );
    assert_eq!(actor(engine_batch.unwrap()), (String::from("engine"), None));
}

#[test]
fn a_failed_change_leaves_no_change_no_entry_and_no_batch() {
    let (_dir, mut conn) = writer();
    let result = write_batch(
        &mut conn,
        &batch(Actor::Owner, Operation::CreateKey, NOW),
        Mode::Save,
        |journal| {
            journal.create_key("agent", KeyKind::Full, &[1; 32])?;
            Err::<(), _>(StorageError::KeyNotFound)
        },
    );
    assert!(matches!(result, Err(StorageError::KeyNotFound)));
    assert_eq!(count(&conn, "keys"), 0);
    assert_eq!(count(&conn, "journal_entries"), 0);
    assert_eq!(count(&conn, "batches"), 0);
}

#[test]
fn a_preview_runs_the_change_and_saves_nothing() {
    let (_dir, mut conn) = writer();
    let (batch_id, key) = write_batch(
        &mut conn,
        &batch(Actor::Owner, Operation::CreateKey, NOW),
        Mode::Preview,
        |journal| journal.create_key("agent", KeyKind::Full, &[1; 32]),
    )
    .unwrap();
    assert_eq!(batch_id, None);
    assert!(key.0 > 0);
    assert_eq!(count(&conn, "keys"), 0);
    assert_eq!(count(&conn, "journal_entries"), 0);
    assert_eq!(count(&conn, "batches"), 0);
}

#[test]
fn a_change_may_refuse_with_its_own_error() {
    #[derive(Debug, PartialEq)]
    enum Refusal {
        Storage,
        NotAllowed,
    }
    impl From<StorageError> for Refusal {
        fn from(_: StorageError) -> Self {
            Self::Storage
        }
    }
    let (_dir, mut conn) = writer();
    let result: Result<(Option<BatchId>, ()), Refusal> = write_batch(
        &mut conn,
        &batch(Actor::Owner, Operation::CreateKey, NOW),
        Mode::Save,
        |journal| {
            journal.create_key("agent", KeyKind::Full, &[1; 32])?;
            Err(Refusal::NotAllowed)
        },
    );
    assert_eq!(result, Err(Refusal::NotAllowed));
    assert_eq!(count(&conn, "keys"), 0);
}

#[test]
fn a_change_that_changes_nothing_writes_no_batch() {
    let (_dir, mut conn) = writer();
    let (batch_id, ()) = write_batch(
        &mut conn,
        &batch(Actor::Engine, Operation::CreateKey, NOW),
        Mode::Save,
        |_| Ok::<_, StorageError>(()),
    )
    .unwrap();
    assert_eq!(batch_id, None);
    assert_eq!(count(&conn, "batches"), 0);
}

#[test]
fn removing_a_key_journals_the_time_once() {
    let (_dir, mut conn) = writer();
    let (_, key) = write_batch(
        &mut conn,
        &batch(Actor::Owner, Operation::CreateKey, NOW),
        Mode::Save,
        |journal| journal.create_key("agent", KeyKind::Full, &[1; 32]),
    )
    .unwrap();
    let remove = batch(Actor::Owner, Operation::RemoveKey, NOW + 5);
    let (first, removed) = write_batch(&mut conn, &remove, Mode::Save, |journal| {
        journal.remove_key(key)
    })
    .unwrap();
    assert!(removed);
    let entry: (String, Option<String>, String) = conn
        .query_row(
            "SELECT field, old_value, new_value FROM journal_entries WHERE batch_id = ?1",
            [first.unwrap().0],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!(
        entry,
        (String::from("removed_at"), None, (NOW + 5).to_string())
    );

    let (second, removed) = write_batch(&mut conn, &remove, Mode::Save, |journal| {
        journal.remove_key(key)
    })
    .unwrap();
    assert!(!removed);
    assert_eq!(second, None);
    assert!(matches!(
        write_batch(&mut conn, &remove, Mode::Save, |journal| journal
            .remove_key(KeyId(999))),
        Err(StorageError::KeyNotFound)
    ));
    assert_eq!(count(&conn, "batches"), 2);
}

#[test]
fn operation_names_are_stable() {
    let names = |operation: Operation| match operation {
        Operation::CreateKey
        | Operation::RemoveKey
        | Operation::EditCategories
        | Operation::Restore
        | Operation::CreateAccount
        | Operation::CloseAccount
        | Operation::ProviderSync
        | Operation::Classify
        | Operation::ImportFile
        | Operation::ConnectBank
        | Operation::ExcludeImport
        | Operation::RepairConnection
        | Operation::RemoveConnection
        | Operation::Undo
        | Operation::ApproveCategoryRequest
        | Operation::DeclineCategoryRequest
        | Operation::Correct
        | Operation::MarkDuplicate
        | Operation::SeparatePurchases
        | Operation::CorrectAccount => operation.name(),
    };
    let mut listed = [
        names(Operation::CreateKey),
        names(Operation::RemoveKey),
        names(Operation::EditCategories),
        names(Operation::Restore),
        names(Operation::CreateAccount),
        names(Operation::CloseAccount),
        names(Operation::ProviderSync),
        names(Operation::Classify),
        names(Operation::ImportFile),
        names(Operation::ConnectBank),
        names(Operation::ExcludeImport),
        names(Operation::RepairConnection),
        names(Operation::RemoveConnection),
        names(Operation::Undo),
        names(Operation::ApproveCategoryRequest),
        names(Operation::DeclineCategoryRequest),
        names(Operation::Correct),
        names(Operation::MarkDuplicate),
        names(Operation::SeparatePurchases),
        names(Operation::CorrectAccount),
    ];
    listed.sort_unstable();
    assert_eq!(
        listed,
        [
            "approve_category_request",
            "classify",
            "close_account",
            "connect_bank",
            "correct",
            "correct_account",
            "create_account",
            "create_key",
            "decline_category_request",
            "edit_categories",
            "exclude_import",
            "import_file",
            "mark_duplicate",
            "provider_sync",
            "remove_connection",
            "remove_key",
            "repair_connection",
            "restore",
            "separate_purchases",
            "undo"
        ]
    );
}

/// One step of a generated batch.
#[derive(Clone, Debug)]
enum Step {
    Create(u8),
    Remove(u8),
    Fail,
}

fn step() -> impl Strategy<Value = Step> {
    prop_oneof![
        (0_u8..6).prop_map(Step::Create),
        (0_u8..8).prop_map(Step::Remove),
        Just(Step::Fail),
    ]
}

proptest! {
    #![proptest_config(crate::proptest_cases::config(64))]

    #[test]
    fn every_change_has_its_journal_entry(batches in prop::collection::vec(prop::collection::vec(step(), 1..4), 1..12)) {
        let (_dir, mut conn) = writer();
        let mut committed = 0_i64;
        for (index, steps) in batches.iter().enumerate() {
            let now = NOW + i64::try_from(index).unwrap();
            let result = write_batch(&mut conn, &batch(Actor::Owner, Operation::CreateKey, now), Mode::Save, |journal| {
                for step in steps {
                    match step {
                        Step::Create(name) => match journal.create_key(&format!("key-{name}"), KeyKind::Full, &[*name; 32]) {
                            Ok(_) | Err(StorageError::KeyNameTaken) => {}
                            Err(error) => return Err(error),
                        },
                        Step::Remove(id) => match journal.remove_key(KeyId(i64::from(*id))) {
                            Ok(_) | Err(StorageError::KeyNotFound) => {}
                            Err(error) => return Err(error),
                        },
                        Step::Fail => return Err(StorageError::KeyNotFound),
                    }
                }
                Ok(())
            });
            match result {
                Ok((Some(_), ())) => committed += 1,
                Ok((None, ())) => {}
                Err(StorageError::KeyNotFound) => prop_assert!(steps.iter().any(|step| matches!(step, Step::Fail))),
                Err(error) => return Err(TestCaseError::fail(error.to_string())),
            }
        }
        prop_assert_eq!(keys_from_journal(&conn), keys_as_json(&conn));
        prop_assert_eq!(count(&conn, "batches"), committed);
        let empty: i64 = conn
            .query_row(
                "SELECT count(*) FROM batches WHERE NOT EXISTS (SELECT 1 FROM journal_entries WHERE batch_id = batches.id)",
                [],
                |row| row.get(0),
            )
            .unwrap();
        prop_assert_eq!(empty, 0);
    }
}

/// Adds, by direct inserts, one account of a connection with two posted transactions of one amount and posted date. With `same_source` the connection reports both, two purchases; otherwise a file reports the second, so each source reports one purchase and both copies are counted.
fn two_counted_copies(path: &std::path::Path, same_source: bool) {
    let connection = crate::storage::testing::add_connection(path, "item-1", "token");
    let account = crate::storage::testing::add_account(path, connection, "account-1");
    crate::storage::testing::add_transaction(path, account, "2026-12-01", "Coffee", "posted");
    if same_source {
        crate::storage::testing::add_transaction(path, account, "2026-12-01", "Coffee", "posted");
        return;
    }
    let conn = Connection::open(path).unwrap();
    conn.execute(
        "INSERT INTO file_imports (account_id, file_name, format, imported_at) VALUES (?1, 'a.csv', 'csv', 1)",
        [account.0],
    )
    .unwrap();
    let import = conn.last_insert_rowid();
    conn.execute(
        "INSERT INTO transactions (account_id, amount, posted_date, description, state)
         VALUES (?1, 1234, '2026-12-01', 'Coffee', 'posted')",
        [account.0],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO transaction_links (transaction_id, file_import_id) VALUES (last_insert_rowid(), ?1)",
        [import],
    )
    .unwrap();
}

#[test]
#[should_panic(expected = "more often than a live source reports them")]
fn in_test_builds_a_write_that_leaves_a_purchase_counted_more_often_than_a_source_reports_it_panics()
 {
    let (dir, mut conn) = writer();
    two_counted_copies(&dir.path().join("test.db"), false);
    let _ = write_batch(
        &mut conn,
        &batch(Actor::Owner, Operation::CreateKey, NOW),
        Mode::Save,
        |journal| journal.create_key("agent", KeyKind::Sorter, &[0xab; 32]),
    );
}

#[test]
fn a_write_that_leaves_two_purchases_one_source_reports_counted_twice_commits() {
    let (dir, mut conn) = writer();
    two_counted_copies(&dir.path().join("test.db"), true);
    let (batch_id, _) = write_batch(
        &mut conn,
        &batch(Actor::Owner, Operation::CreateKey, NOW),
        Mode::Save,
        |journal| journal.create_key("agent", KeyKind::Sorter, &[0xab; 32]),
    )
    .unwrap();
    assert!(batch_id.is_some());
}
