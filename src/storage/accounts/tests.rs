use super::{Account, AccountId};
use crate::bank_text::BankText;
use crate::money::Cents;
use crate::plaid::{Changes, History, Skipped, Transaction};
use crate::storage::connection::{self, Role};
use crate::storage::journal::{Actor, Mode, NewBatch, Operation, write_batch};
use crate::storage::testing::{account_closed, add_account, add_connection, transactions};
use crate::storage::upgrade::{self, STEPS};
use crate::storage::{DATABASE_FILE, Opened, StorageError, open};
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

fn batch(operation: Operation) -> NewBatch {
    NewBatch {
        actor: Actor::Owner,
        operation,
        now: jiff::Timestamp::from_millisecond(NOW).unwrap(),
    }
}

fn create(conn: &mut Connection, name: &str) -> AccountId {
    let (batch, id) = write_batch(
        conn,
        &batch(Operation::CreateAccount),
        Mode::Save,
        |journal| journal.create_account(name),
    )
    .unwrap();
    assert!(batch.is_some());
    id
}

fn close(conn: &mut Connection, id: AccountId) -> Result<bool, StorageError> {
    write_batch(
        conn,
        &batch(Operation::CloseAccount),
        Mode::Save,
        |journal| journal.close_account(id, true),
    )
    .map(|(_, closed)| closed)
}

fn count(conn: &Connection, sql: &str) -> i64 {
    conn.query_row(sql, [], |row| row.get(0)).unwrap()
}

/// A journal entry that names an account: the account, the batch's actor and operation, the field, and the old and new values.
type AccountEntry = (
    i64,
    String,
    String,
    Option<String>,
    Option<String>,
    Option<String>,
);

/// Every journal entry that names an account, in the order written.
fn account_entries(conn: &Connection) -> Vec<AccountEntry> {
    let mut statement = conn
        .prepare(
            "SELECT account_id, batches.actor, batches.operation, field, old_value, new_value
             FROM journal_entries JOIN batches ON batches.id = journal_entries.batch_id
             WHERE account_id IS NOT NULL ORDER BY journal_entries.id",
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
            ))
        })
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

#[test]
fn creating_an_account_journals_its_whole_row_in_an_owner_batch() {
    let (_dir, mut conn) = writer();
    let id = create(&mut conn, "Credit union checking");
    assert_eq!(id, AccountId(1));
    let row: (String, Option<String>, Option<String>, i64) = conn
        .query_row(
            "SELECT name, institution, last_four, closed FROM accounts WHERE id = 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .unwrap();
    assert_eq!(row, ("Credit union checking".to_owned(), None, None, 0));
    let entries = account_entries(&conn);
    assert_eq!(entries.len(), 1);
    let (account, actor, operation, field, old, new) = &entries[0];
    assert_eq!(*account, 1);
    assert_eq!(actor, "owner");
    assert_eq!(operation, "create_account");
    assert_eq!(*field, None);
    assert_eq!(*old, None);
    let new: Value = serde_json::from_str(new.as_deref().unwrap()).unwrap();
    assert_eq!(
        new,
        json!({"name": "Credit union checking", "institution": null, "last_four": null, "closed": false})
    );
}

#[test]
fn closing_an_account_journals_closed_from_false_to_true() {
    let (_dir, mut conn) = writer();
    let id = create(&mut conn, "Savings");
    assert!(close(&mut conn, id).unwrap());
    assert_eq!(count(&conn, "SELECT closed FROM accounts WHERE id = 1"), 1);
    let entries = account_entries(&conn);
    assert_eq!(entries.len(), 2);
    let (account, actor, operation, field, old, new) = &entries[1];
    assert_eq!(*account, 1);
    assert_eq!(actor, "owner");
    assert_eq!(operation, "close_account");
    assert_eq!(field.as_deref(), Some("closed"));
    assert_eq!(old.as_deref(), Some("false"));
    assert_eq!(new.as_deref(), Some("true"));
}

#[test]
fn closing_a_closed_account_changes_nothing_and_writes_no_batch() {
    let (_dir, mut conn) = writer();
    let id = create(&mut conn, "Savings");
    assert!(close(&mut conn, id).unwrap());
    let batches = count(&conn, "SELECT count(*) FROM batches");
    assert!(!close(&mut conn, id).unwrap());
    assert_eq!(count(&conn, "SELECT count(*) FROM batches"), batches);
    assert_eq!(account_entries(&conn).len(), 2);
    assert_eq!(count(&conn, "SELECT closed FROM accounts WHERE id = 1"), 1);
}

#[test]
fn closing_an_unknown_account_is_refused_and_writes_no_batch() {
    let (_dir, mut conn) = writer();
    assert!(matches!(
        close(&mut conn, AccountId(7)),
        Err(StorageError::AccountNotFound)
    ));
    assert_eq!(count(&conn, "SELECT count(*) FROM batches"), 0);
}

/// Marks the connection `id` removed and leaves its accounts open, so the close below is the one that closes the account.
fn remove_connection_only(path: &std::path::Path, id: i64) {
    let conn = Connection::open(path).unwrap();
    conn.execute(
        "UPDATE provider_connections SET removed_at = ?1 WHERE id = ?2",
        rusqlite::params![NOW, id],
    )
    .unwrap();
}

#[test]
fn an_account_whose_connection_exists_cannot_be_closed() {
    let (dir, mut conn) = writer();
    let path = dir.path().join("test.db");
    let connection = add_connection(&path, "item-1", "sentinel-access-token");
    let account = add_account(&path, connection, "account-checking-1");
    let batches = count(&conn, "SELECT count(*) FROM batches");
    assert!(matches!(
        close(&mut conn, account),
        Err(StorageError::AccountConnected)
    ));
    assert_eq!(count(&conn, "SELECT count(*) FROM batches"), batches);
    assert!(!account_closed(&path, account));
}

#[test]
fn an_account_whose_connection_was_removed_can_be_closed() {
    let (dir, mut conn) = writer();
    let path = dir.path().join("test.db");
    let connection = add_connection(&path, "item-1", "sentinel-access-token");
    let account = add_account(&path, connection, "account-checking-1");
    remove_connection_only(&path, connection.0);
    assert!(close(&mut conn, account).unwrap());
    assert!(account_closed(&path, account));
}

#[test]
fn an_account_the_owner_closed_keeps_its_transactions_counted() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(DATABASE_FILE);
    let Opened::Ready(database) = open(&path).unwrap() else {
        panic!("a new database is never newer");
    };
    let connection = add_connection(&path, "item-1", "sentinel-access-token");
    let account = add_account(&path, connection, "account-checking-1");
    let changes = Changes {
        added: vec![Transaction {
            transaction_id: "t-1".to_owned(),
            account_id: "account-checking-1".to_owned(),
            amount: Cents::new(500),
            date: "2026-12-01".parse().unwrap(),
            authorized_date: None,
            description: BankText::new("Coffee".to_owned()),
            pending: false,
            pending_transaction_id: None,
        }],
        modified: vec![],
        removed: vec![],
        skipped: Skipped::default(),
        refused: Vec::new(),
        cursor: "c1".to_owned(),
        history: History::Complete,
    };
    let now = jiff::Timestamp::from_millisecond(NOW).unwrap();
    database
        .apply_changes(connection, "item-1".to_owned(), String::new(), changes, now)
        .blocking_recv()
        .unwrap()
        .unwrap();
    remove_connection_only(&path, connection.0);
    database
        .write(batch(Operation::CloseAccount), Mode::Save, move |journal| {
            journal.close_account(account, true)
        })
        .blocking_recv()
        .unwrap()
        .unwrap();
    assert!(account_closed(&path, account));
    let held = transactions(&path);
    assert_eq!(held.len(), 1);
    assert!(
        held[0].counted,
        "a closed account's transactions stay counted"
    );
}

#[test]
fn accounts_list_in_the_order_made_from_the_cursor_closed_ones_included() {
    let dir = tempfile::tempdir().unwrap();
    let Opened::Ready(database) = open(&dir.path().join(DATABASE_FILE)).unwrap() else {
        panic!("a new database is never newer");
    };
    for name in ["Checking", "Savings", "Card"] {
        database
            .write(
                batch(Operation::CreateAccount),
                Mode::Save,
                move |journal| journal.create_account(name),
            )
            .blocking_recv()
            .unwrap()
            .unwrap();
    }
    database
        .write(batch(Operation::CloseAccount), Mode::Save, |journal| {
            journal.close_account(AccountId(2), true)
        })
        .blocking_recv()
        .unwrap()
        .unwrap();
    let (all, from_two, total) = database
        .read(|reader| {
            (
                reader.accounts(None, 50).unwrap(),
                reader.accounts(Some(AccountId(2)), 1).unwrap(),
                reader.accounts_total().unwrap(),
            )
        })
        .blocking_recv()
        .unwrap();
    let account = |id, name: &str, closed| Account {
        id: AccountId(id),
        name: name.to_owned(),
        institution: None,
        last_four: None,
        closed,
    };
    assert_eq!(
        all,
        [
            account(1, "Checking", false),
            account(2, "Savings", true),
            account(3, "Card", false),
        ]
    );
    assert_eq!(from_two, [account(2, "Savings", true)]);
    assert_eq!(total, 3);
    assert_eq!(
        serde_json::to_value(&all[1]).unwrap(),
        json!({"id": 2, "name": "Savings", "institution": null, "last_four": null, "closed": true})
    );
}

/// Every account row under its column names, as a journal entry holds it.
fn accounts_as_json(conn: &Connection) -> BTreeMap<i64, Value> {
    let mut statement = conn
        .prepare("SELECT id, name, institution, last_four, closed FROM accounts")
        .unwrap();
    statement
        .query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                json!({
                    "name": row.get::<_, String>(1)?,
                    "institution": row.get::<_, Option<String>>(2)?,
                    "last_four": row.get::<_, Option<String>>(3)?,
                    "closed": row.get::<_, bool>(4)?,
                }),
            ))
        })
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

/// Rebuilds every account from the journal alone, entry by entry in identifier order.
fn accounts_from_journal(conn: &Connection) -> BTreeMap<i64, Value> {
    let mut accounts = BTreeMap::new();
    for (account, _, _, field, old, new) in account_entries(conn) {
        let parse = |text: Option<String>| {
            text.map_or(Value::Null, |text| serde_json::from_str(&text).unwrap())
        };
        match field {
            None => {
                assert!(old.is_none(), "a whole-record entry has no old value");
                assert!(
                    accounts.insert(account, parse(new)).is_none(),
                    "account {account} created twice"
                );
            }
            Some(field) => {
                let row: &mut Value = accounts.get_mut(&account).unwrap();
                assert_eq!(
                    row[&field],
                    parse(old),
                    "the old value of {field} on account {account}"
                );
                row[&field] = parse(new);
            }
        }
    }
    accounts
}

/// One step of a generated batch.
#[derive(Clone, Debug)]
enum Step {
    Create(u8),
    Close(u8),
    Fail,
}

fn step() -> impl Strategy<Value = Step> {
    prop_oneof![
        (0_u8..4).prop_map(Step::Create),
        (0_u8..6).prop_map(Step::Close),
        Just(Step::Fail),
    ]
}

proptest! {
    #![proptest_config(crate::proptest_cases::config(64))]

    #[test]
    fn every_account_change_has_its_journal_entry(batches in prop::collection::vec(prop::collection::vec(step(), 1..4), 1..12)) {
        let (_dir, mut conn) = writer();
        let mut committed = 0_i64;
        for steps in &batches {
            let result = write_batch(&mut conn, &batch(Operation::CloseAccount), Mode::Save, |journal| {
                for step in steps {
                    match step {
                        Step::Create(name) => {
                            journal.create_account(&format!("Account {name}"))?;
                        }
                        Step::Close(id) => match journal.close_account(AccountId(i64::from(*id)), true) {
                            Ok(_) | Err(StorageError::AccountNotFound) => {}
                            Err(error) => return Err(error),
                        },
                        Step::Fail => return Err(StorageError::AccountNotFound),
                    }
                }
                Ok(())
            });
            match result {
                Ok((Some(_), ())) => committed += 1,
                Ok((None, ())) => {}
                Err(StorageError::AccountNotFound) => prop_assert!(steps.iter().any(|step| matches!(step, Step::Fail))),
                Err(error) => return Err(TestCaseError::fail(error.to_string())),
            }
        }
        prop_assert_eq!(accounts_from_journal(&conn), accounts_as_json(&conn));
        prop_assert_eq!(count(&conn, "SELECT count(*) FROM batches"), committed);
        prop_assert_eq!(
            count(&conn, "SELECT count(*) FROM batches WHERE NOT EXISTS (SELECT 1 FROM journal_entries WHERE batch_id = batches.id)"),
            0
        );
    }
}
