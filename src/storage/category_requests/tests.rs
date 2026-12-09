use crate::storage::testing;
use crate::storage::{
    Actor, CategoryKind, CategoryRequestId, DATABASE_FILE, Database, KeyId, KeyKind, Mode,
    NewBatch, Opened, Operation, StorageError, open,
};
use std::path::PathBuf;

const NOW: i64 = 1_765_000_000_000;

fn batch(actor: Actor, operation: Operation) -> NewBatch {
    NewBatch {
        actor,
        operation,
        now: jiff::Timestamp::from_millisecond(NOW).unwrap(),
    }
}

/// A database with one full key, `agent`.
fn database() -> (tempfile::TempDir, PathBuf, Database, KeyId) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(DATABASE_FILE);
    let Opened::Ready(database) = open(&path).unwrap() else {
        panic!("a new database is never newer");
    };
    let (_, key) = database
        .write(
            batch(Actor::Owner, Operation::CreateKey),
            Mode::Save,
            |journal| journal.create_key("agent", KeyKind::Full, &[1; 32]),
        )
        .blocking_recv()
        .unwrap()
        .unwrap();
    (dir, path, database, key)
}

fn request(
    database: &Database,
    key: KeyId,
    name: &'static str,
    kind: CategoryKind,
    mode: Mode,
) -> Result<(Option<crate::storage::BatchId>, CategoryRequestId), StorageError> {
    database
        .write(
            batch(Actor::Agent(key), Operation::EditCategories),
            mode,
            move |journal| journal.request_category(key, name, kind),
        )
        .blocking_recv()
        .unwrap()
}

#[test]
fn a_request_is_held_waiting_and_journaled_whole_in_an_agent_batch() {
    let (_dir, path, database, key) = database();
    let (batch, id) =
        request(&database, key, "Coffee", CategoryKind::Spending, Mode::Save).unwrap();
    assert!(batch.is_some());
    drop(database);
    let batches = testing::batches(&path);
    assert_eq!(batches.len(), 2);
    assert_eq!(batches[1].actor, "agent");
    assert_eq!(batches[1].operation, "edit_categories");
    let entry: serde_json::Value =
        serde_json::from_str(testing::entry_values(&path)[1].as_deref().unwrap()).unwrap();
    assert_eq!(
        entry,
        serde_json::json!({
            "change": "create",
            "name": "Coffee",
            "kind": "spending",
            "key_id": key.0,
            "state": "waiting",
            "created_batch_id": 2,
            "answered_by": null,
            "applied_batch_id": null,
        })
    );
    assert_eq!(
        testing::category_requests(&path),
        [(id.0, "waiting".to_owned())]
    );
}

#[test]
fn an_identical_waiting_request_is_refused_with_its_identifier_and_nothing_is_written() {
    let (_dir, path, database, key) = database();
    let (_, first) = request(&database, key, "Coffee", CategoryKind::Spending, Mode::Save).unwrap();
    for mode in [Mode::Save, Mode::Preview] {
        match request(&database, key, "Coffee", CategoryKind::Spending, mode) {
            Err(StorageError::CategoryRequestWaiting(id)) => assert_eq!(id, first),
            other => panic!("{other:?}"),
        }
    }
    drop(database);
    assert_eq!(testing::batches(&path).len(), 2);
    assert_eq!(testing::category_requests(&path).len(), 1);
}

#[test]
fn a_request_that_differs_in_name_or_kind_is_not_identical() {
    let (_dir, path, database, key) = database();
    request(&database, key, "Coffee", CategoryKind::Spending, Mode::Save).unwrap();
    request(&database, key, "coffee", CategoryKind::Spending, Mode::Save).unwrap();
    request(&database, key, "Coffee", CategoryKind::Income, Mode::Save).unwrap();
    drop(database);
    assert_eq!(testing::category_requests(&path).len(), 3);
}

#[test]
fn a_preview_holds_nothing_and_journals_nothing() {
    let (_dir, path, database, key) = database();
    let (batch, _) = request(
        &database,
        key,
        "Coffee",
        CategoryKind::Spending,
        Mode::Preview,
    )
    .unwrap();
    assert_eq!(batch, None);
    request(&database, key, "Coffee", CategoryKind::Spending, Mode::Save).unwrap();
    drop(database);
    assert_eq!(testing::batches(&path).len(), 2);
    assert_eq!(testing::entry_values(&path).len(), 2);
}

/// Every category request row under its column names, as a journal entry holds it.
fn rows(path: &std::path::Path) -> std::collections::BTreeMap<i64, serde_json::Value> {
    let conn = rusqlite::Connection::open(path).unwrap();
    let mut statement = conn
        .prepare("SELECT id, change, name, kind, key_id, state, created_batch_id, answered_by, applied_batch_id FROM category_requests")
        .unwrap();
    statement
        .query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                serde_json::json!({
                    "change": row.get::<_, String>(1)?,
                    "name": row.get::<_, String>(2)?,
                    "kind": row.get::<_, String>(3)?,
                    "key_id": row.get::<_, i64>(4)?,
                    "state": row.get::<_, String>(5)?,
                    "created_batch_id": row.get::<_, i64>(6)?,
                    "answered_by": row.get::<_, Option<String>>(7)?,
                    "applied_batch_id": row.get::<_, Option<i64>>(8)?,
                }),
            ))
        })
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

/// Every category request rebuilt from the journal alone.
fn rebuilt(path: &std::path::Path) -> std::collections::BTreeMap<i64, serde_json::Value> {
    let conn = rusqlite::Connection::open(path).unwrap();
    let mut statement = conn
        .prepare("SELECT category_request_id, field, old_value, new_value FROM journal_entries WHERE category_request_id IS NOT NULL ORDER BY id")
        .unwrap();
    let mut requests = std::collections::BTreeMap::new();
    for entry in statement
        .query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, String>(3)?,
            ))
        })
        .unwrap()
    {
        let (id, field, old, new) = entry.unwrap();
        assert_eq!(
            (field, old),
            (None, None),
            "only whole-record entries exist so far"
        );
        let new: serde_json::Value = serde_json::from_str(&new).unwrap();
        assert!(
            requests.insert(id, new).is_none(),
            "request {id} made twice"
        );
    }
    requests
}

proptest::proptest! {
    #![proptest_config(proptest::prelude::ProptestConfig::with_cases(32))]

    #[test]
    fn every_held_request_has_its_journal_entry_and_a_repeat_changes_nothing(
        sent in proptest::collection::vec((0_usize..3, 0_usize..3, proptest::bool::ANY), 1..16)
    ) {
        let (_dir, path, database, key) = database();
        let names = ["Coffee", "Rent", "Salary"];
        let kinds = [CategoryKind::Spending, CategoryKind::Income, CategoryKind::Transfer];
        let mut held = std::collections::BTreeMap::new();
        for (name, kind, preview) in sent {
            let mode = if preview { Mode::Preview } else { Mode::Save };
            match (request(&database, key, names[name], kinds[kind], mode), held.get(&(name, kind))) {
                (Ok((batch, _)), None) => {
                    proptest::prop_assert_eq!(batch.is_none(), preview);
                    if !preview {
                        held.insert((name, kind), ());
                    }
                }
                (Err(StorageError::CategoryRequestWaiting(_)), Some(())) => {}
                (other, _) => return Err(proptest::test_runner::TestCaseError::fail(format!("{other:?}"))),
            }
        }
        drop(database);
        proptest::prop_assert_eq!(rebuilt(&path), rows(&path));
        proptest::prop_assert_eq!(rows(&path).len(), held.len());
        proptest::prop_assert_eq!(testing::batches(&path).len(), held.len() + 1);
    }
}

#[test]
fn a_create_request_for_a_name_a_category_holds_is_refused_ignoring_case() {
    let (_dir, path, database, key) = database();
    for mode in [Mode::Save, Mode::Preview] {
        assert!(matches!(
            request(&database, key, "PAYCHECK", CategoryKind::Income, mode),
            Err(StorageError::CategoryNameTaken)
        ));
    }
    drop(database);
    assert!(testing::category_requests(&path).is_empty());
}
