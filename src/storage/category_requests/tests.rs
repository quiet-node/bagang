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
