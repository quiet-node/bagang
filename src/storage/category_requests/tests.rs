use crate::storage::testing;
use crate::storage::{
    Actor, AnsweredBy, BatchId, Category, CategoryChange, CategoryId, CategoryKind,
    CategoryRequest, CategoryRequestId, DATABASE_FILE, Database, KeyId, KeyKind, Mode, NewBatch,
    Opened, Operation, RequestState, StorageError, open,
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
    request(&database, key, "Tea", CategoryKind::Spending, Mode::Save).unwrap();
    request(&database, key, "Coffee", CategoryKind::Income, Mode::Save).unwrap();
    drop(database);
    assert_eq!(testing::category_requests(&path).len(), 3);
}

#[test]
fn a_request_whose_name_differs_only_in_case_is_identical_and_refused_with_the_waiting_one() {
    let (_dir, path, database, key) = database();
    let (_, first) = request(&database, key, "Coffee", CategoryKind::Spending, Mode::Save).unwrap();
    for name in ["coffee", "COFFEE"] {
        for mode in [Mode::Save, Mode::Preview] {
            match request(&database, key, name, CategoryKind::Spending, mode) {
                Err(StorageError::CategoryRequestWaiting(id)) => assert_eq!(id, first),
                other => panic!("{name}: {other:?}"),
            }
        }
    }
    let (_, sharp) = request(&database, key, "Straße", CategoryKind::Spending, Mode::Save).unwrap();
    match request(
        &database,
        key,
        "STRASSE",
        CategoryKind::Spending,
        Mode::Save,
    ) {
        Err(StorageError::CategoryRequestWaiting(id)) => assert_eq!(id, sharp),
        other => panic!("{other:?}"),
    }
    drop(database);
    assert_eq!(testing::category_requests(&path).len(), 2);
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
        let new: serde_json::Value = serde_json::from_str(&new).unwrap();
        match field {
            None => {
                assert_eq!(old, None);
                assert!(
                    requests.insert(id, new).is_none(),
                    "request {id} made twice"
                );
            }
            Some(field) => {
                let request: &mut serde_json::Value = requests.get_mut(&id).unwrap();
                let old: serde_json::Value = serde_json::from_str(&old.unwrap()).unwrap();
                assert_eq!(request[&field], old, "request {id} field {field}");
                request[&field] = new;
            }
        }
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

const DAY: i64 = 24 * 60 * 60 * 1000;

fn at(ms: i64) -> jiff::Timestamp {
    jiff::Timestamp::from_millisecond(ms).unwrap()
}

/// Answers the request `id` by owner command at the time `ms`, approving it when `approve`.
fn answer(
    database: &Database,
    id: CategoryRequestId,
    approve: bool,
    ms: i64,
) -> Result<(Option<BatchId>, Option<Category>), StorageError> {
    let operation = if approve {
        Operation::ApproveCategoryRequest
    } else {
        Operation::DeclineCategoryRequest
    };
    let batch = NewBatch {
        actor: Actor::Owner,
        operation,
        now: at(ms),
    };
    database
        .write(batch, Mode::Save, move |journal| {
            if approve {
                journal.approve_category_request(id).map(Some)
            } else {
                journal.decline_category_request(id).map(|()| None)
            }
        })
        .blocking_recv()
        .unwrap()
}

/// Every request, as listed at the time `ms`.
fn listed(database: &Database, ms: i64) -> Vec<CategoryRequest> {
    database
        .read(move |reader| reader.category_requests(None, 50, at(ms)))
        .blocking_recv()
        .unwrap()
        .unwrap()
}

/// How many categories exist, merged ones included.
fn category_count(path: &std::path::Path) -> i64 {
    let conn = rusqlite::Connection::open(path).unwrap();
    conn.query_row("SELECT count(*) FROM categories", [], |row| row.get(0))
        .unwrap()
}

#[test]
fn an_approval_creates_the_category_in_an_owner_batch_and_journals_the_category_and_the_answer() {
    let (_dir, path, database, key) = database();
    let (_, id) = request(&database, key, "Coffee", CategoryKind::Spending, Mode::Save).unwrap();
    let (batch, category) = answer(&database, id, true, NOW).unwrap();
    let batch = batch.unwrap();
    let category = category.unwrap();
    assert_eq!(category.name, "Coffee");
    assert_eq!(category.kind, CategoryKind::Spending);
    assert_eq!(
        listed(&database, NOW),
        [CategoryRequest {
            id,
            change: CategoryChange::Create,
            name: "Coffee".to_owned(),
            kind: CategoryKind::Spending,
            state: RequestState::Approved,
            key,
            made_at: at(NOW),
            answered_by: Some(AnsweredBy::OwnerCommand),
            applied_by: Some(batch),
        }]
    );
    drop(database);
    let batches = testing::batches(&path);
    assert_eq!(batches.len(), 3);
    assert_eq!(
        (batches[2].actor.as_str(), batches[2].operation.as_str()),
        ("owner", "approve_category_request")
    );
    assert!(testing::categories(&path).contains(&(
        category.id.0,
        "Coffee".to_owned(),
        "spending".to_owned()
    )));
    let entries: Vec<_> = testing::entries(&path)
        .into_iter()
        .filter(|entry| entry.batch == batch.0)
        .collect();
    assert_eq!(entries.len(), 4);
    let made = entries
        .iter()
        .find(|entry| entry.record == ("category_id", category.id.0))
        .unwrap();
    assert_eq!((made.field.as_deref(), made.old.as_deref()), (None, None));
    let made: serde_json::Value = serde_json::from_str(made.new.as_deref().unwrap()).unwrap();
    assert_eq!(
        made,
        serde_json::json!({
            "name": "Coffee",
            "kind": "spending",
            "merged_into_category_id": null,
        })
    );
    assert_eq!(rebuilt(&path), rows(&path));
    let row = &rows(&path)[&id.0];
    assert_eq!(row["state"], "approved");
    assert_eq!(row["answered_by"], "owner_command");
    assert_eq!(row["applied_batch_id"], serde_json::json!(batch.0));
}

#[test]
fn a_decline_records_the_owner_command_and_creates_nothing() {
    let (_dir, path, database, key) = database();
    let (_, id) = request(&database, key, "Coffee", CategoryKind::Spending, Mode::Save).unwrap();
    let before = category_count(&path);
    let (batch, category) = answer(&database, id, false, NOW).unwrap();
    assert!(batch.is_some());
    assert_eq!(category, None);
    let requests = listed(&database, NOW);
    assert_eq!(requests[0].state, RequestState::Declined);
    assert_eq!(requests[0].answered_by, Some(AnsweredBy::OwnerCommand));
    assert_eq!(requests[0].applied_by, None);
    drop(database);
    assert_eq!(category_count(&path), before);
    let batches = testing::batches(&path);
    assert_eq!(
        (batches[2].actor.as_str(), batches[2].operation.as_str()),
        ("owner", "decline_category_request")
    );
    assert_eq!(rebuilt(&path), rows(&path));
    assert_eq!(rows(&path)[&id.0]["answered_by"], "owner_command");
}

#[test]
fn an_answered_request_refuses_a_second_answer_with_its_state_and_nothing_is_written() {
    let (_dir, path, database, key) = database();
    let (_, approved) =
        request(&database, key, "Coffee", CategoryKind::Spending, Mode::Save).unwrap();
    let (_, declined) =
        request(&database, key, "Rent", CategoryKind::Spending, Mode::Save).unwrap();
    answer(&database, approved, true, NOW).unwrap();
    answer(&database, declined, false, NOW).unwrap();
    let categories = category_count(&path);
    for approve in [true, false] {
        match answer(&database, approved, approve, NOW) {
            Err(StorageError::CategoryRequestNotWaiting(id, RequestState::Approved)) => {
                assert_eq!(id, approved);
            }
            other => panic!("{other:?}"),
        }
        match answer(&database, declined, approve, NOW) {
            Err(StorageError::CategoryRequestNotWaiting(id, RequestState::Declined)) => {
                assert_eq!(id, declined);
            }
            other => panic!("{other:?}"),
        }
    }
    drop(database);
    assert_eq!(testing::batches(&path).len(), 5);
    assert_eq!(category_count(&path), categories);
}

#[test]
fn an_unknown_request_is_refused() {
    let (_dir, path, database, _) = database();
    for approve in [true, false] {
        assert!(matches!(
            answer(&database, CategoryRequestId(9), approve, NOW),
            Err(StorageError::CategoryRequestNotFound(CategoryRequestId(9)))
        ));
    }
    drop(database);
    assert_eq!(testing::batches(&path).len(), 1);
}

#[test]
fn a_request_lapses_7_days_after_it_was_made_then_takes_no_answer_and_no_longer_blocks_a_twin() {
    let (_dir, path, database, key) = database();
    let (_, first) = request(&database, key, "Coffee", CategoryKind::Spending, Mode::Save).unwrap();
    let last_moment = NOW + 7 * DAY - 1;
    assert_eq!(
        listed(&database, last_moment)[0].state,
        RequestState::Waiting
    );
    assert_eq!(
        listed(&database, NOW + 7 * DAY)[0].state,
        RequestState::Lapsed
    );
    for approve in [true, false] {
        match answer(&database, first, approve, NOW + 7 * DAY) {
            Err(StorageError::CategoryRequestNotWaiting(id, RequestState::Lapsed)) => {
                assert_eq!(id, first);
            }
            other => panic!("{other:?}"),
        }
    }
    let twin = |ms: i64| {
        let batch = NewBatch {
            actor: Actor::Agent(key),
            operation: Operation::EditCategories,
            now: at(ms),
        };
        database
            .write(batch, Mode::Save, move |journal| {
                journal.request_category(key, "Coffee", CategoryKind::Spending)
            })
            .blocking_recv()
            .unwrap()
    };
    assert!(matches!(
        twin(last_moment),
        Err(StorageError::CategoryRequestWaiting(id)) if id == first
    ));
    let (_, second) = twin(NOW + 7 * DAY).unwrap();
    assert_ne!(second, first);
    answer(&database, second, true, NOW + 7 * DAY).unwrap();
    let later = listed(&database, NOW + 30 * DAY);
    assert_eq!(later[0].state, RequestState::Lapsed);
    assert_eq!(later[0].answered_by, None);
    assert_eq!(later[1].state, RequestState::Approved);
    drop(database);
    assert_eq!(testing::batches(&path).len(), 4);
}

#[test]
fn a_request_still_waiting_on_its_last_moment_is_answered() {
    let (_dir, _path, database, key) = database();
    let (_, id) = request(&database, key, "Coffee", CategoryKind::Spending, Mode::Save).unwrap();
    answer(&database, id, false, NOW + 7 * DAY - 1).unwrap();
}

#[test]
fn an_approval_whose_name_a_category_took_since_is_refused_and_the_request_keeps_waiting() {
    let (_dir, path, database, key) = database();
    let (_, first) = request(&database, key, "Coffee", CategoryKind::Spending, Mode::Save).unwrap();
    let (_, second) = request(&database, key, "COFFEE", CategoryKind::Income, Mode::Save).unwrap();
    answer(&database, first, true, NOW).unwrap();
    assert!(matches!(
        answer(&database, second, true, NOW),
        Err(StorageError::CategoryNameTaken)
    ));
    assert_eq!(listed(&database, NOW)[1].state, RequestState::Waiting);
    answer(&database, second, false, NOW).unwrap();
    drop(database);
    assert_eq!(testing::batches(&path).len(), 5);
}

#[test]
fn requests_are_listed_in_pages_in_the_order_made() {
    let (_dir, _path, database, key) = database();
    for name in ["Coffee", "Rent", "Salary"] {
        request(&database, key, name, CategoryKind::Spending, Mode::Save).unwrap();
    }
    let (page, total) = database
        .read(|reader| {
            Ok::<_, StorageError>((
                reader.category_requests(Some(CategoryRequestId(2)), 1, at(NOW))?,
                reader.category_requests_total()?,
            ))
        })
        .blocking_recv()
        .unwrap()
        .unwrap();
    assert_eq!(total, 3);
    assert_eq!(page.len(), 1);
    assert_eq!(
        (page[0].id, page[0].name.as_str()),
        (CategoryRequestId(2), "Rent")
    );
}

#[test]
fn an_approved_category_is_offered() {
    let (_dir, _path, database, key) = database();
    let (_, id) = request(&database, key, "Coffee", CategoryKind::Income, Mode::Save).unwrap();
    let (_, category) = answer(&database, id, true, NOW).unwrap();
    let category = category.unwrap();
    let offered = database
        .read(|reader| reader.categories(None, 100))
        .blocking_recv()
        .unwrap()
        .unwrap();
    assert!(category.id > CategoryId(0));
    assert!(offered.contains(&Category {
        id: category.id,
        name: "Coffee".to_owned(),
        kind: CategoryKind::Income,
    }));
}

/// One step of a generated sequence of requests and answers, each a number of days after the first request.
#[derive(Clone, Debug)]
enum Step {
    Ask(usize),
    Approve(usize),
    Decline(usize),
}

fn step() -> impl proptest::strategy::Strategy<Value = (Step, i64)> {
    use proptest::prelude::Strategy;
    let step = proptest::prop_oneof![
        (0_usize..3).prop_map(Step::Ask),
        (0_usize..4).prop_map(Step::Approve),
        (0_usize..4).prop_map(Step::Decline),
    ];
    (step, 0_i64..3)
}

proptest::proptest! {
    #![proptest_config(proptest::prelude::ProptestConfig::with_cases(32))]

    #[test]
    fn every_answer_and_every_category_an_approval_made_has_its_journal_entry(
        steps in proptest::collection::vec(step(), 1..16)
    ) {
        let (_dir, path, database, key) = database();
        let names = ["Coffee", "Rent", "Salary"];
        let mut ms = NOW;
        let mut made = Vec::new();
        let mut approved = Vec::new();
        for (step, days) in steps {
            ms += days * 3 * DAY;
            match step {
                Step::Ask(name) => {
                    let batch = NewBatch {
                        actor: Actor::Agent(key),
                        operation: Operation::EditCategories,
                        now: at(ms),
                    };
                    let asked = database
                        .write(batch, Mode::Save, move |journal| {
                            journal.request_category(key, names[name], CategoryKind::Spending)
                        })
                        .blocking_recv()
                        .unwrap();
                    if let Ok((_, id)) = asked {
                        made.push(id);
                    }
                }
                Step::Approve(index) | Step::Decline(index) => {
                    let Some(&id) = made.get(index) else {
                        continue;
                    };
                    let approve = matches!(step, Step::Approve(_));
                    if let Ok((_, Some(category))) = answer(&database, id, approve, ms) {
                        approved.push(category);
                    }
                }
            }
        }
        drop(database);
        proptest::prop_assert_eq!(rebuilt(&path), rows(&path));
        let entries = testing::entries(&path);
        let journaled: Vec<_> = entries
            .iter()
            .filter(|entry| entry.record.0 == "category_id")
            .collect();
        proptest::prop_assert_eq!(journaled.len(), approved.len());
        for category in &approved {
            let entry = journaled
                .iter()
                .find(|entry| entry.record.1 == category.id.0)
                .unwrap();
            let row: serde_json::Value =
                serde_json::from_str(entry.new.as_deref().unwrap()).unwrap();
            proptest::prop_assert_eq!(&row["name"], &serde_json::json!(category.name));
            proptest::prop_assert!(testing::categories(&path).contains(&(
                category.id.0,
                category.name.clone(),
                "spending".to_owned()
            )));
        }
        let applied: Vec<i64> = rows(&path)
            .values()
            .filter_map(|row| row["applied_batch_id"].as_i64())
            .collect();
        proptest::prop_assert_eq!(applied.len(), approved.len());
        for batch in applied {
            proptest::prop_assert!(journaled.iter().any(|entry| entry.batch == batch));
        }
    }
}
