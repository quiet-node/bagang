use crate::storage::testing;
use crate::storage::{
    Actor, AnsweredBy, Approval, BatchId, Category, CategoryChange, CategoryId, CategoryKind,
    CategoryRequest, CategoryRequestId, DATABASE_FILE, Database, KeyId, KeyKind, Merged, Mode,
    NewBatch, Opened, Operation, RequestState, RuleId, StorageError, TransactionId, open,
};
use std::path::{Path, PathBuf};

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

fn create(name: &str, kind: CategoryKind) -> CategoryChange {
    CategoryChange::Create {
        name: name.to_owned(),
        kind,
    }
}

/// Holds `change` from the agent `key` at the time `ms`.
fn ask(
    database: &Database,
    key: KeyId,
    change: CategoryChange,
    mode: Mode,
    ms: i64,
) -> Result<(Option<BatchId>, CategoryRequestId), StorageError> {
    let batch = NewBatch {
        actor: Actor::Agent(key),
        operation: Operation::EditCategories,
        now: at(ms),
    };
    database
        .write(batch, mode, move |journal| {
            journal.request_category(key, &change)
        })
        .blocking_recv()
        .unwrap()
}

fn request(
    database: &Database,
    key: KeyId,
    name: &'static str,
    kind: CategoryKind,
    mode: Mode,
) -> Result<(Option<crate::storage::BatchId>, CategoryRequestId), StorageError> {
    ask(database, key, create(name, kind), mode, NOW)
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
            "category_id": null,
            "into_category_id": null,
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
        .prepare("SELECT id, change, category_id, into_category_id, name, kind, key_id, state, created_batch_id, answered_by, applied_batch_id FROM category_requests")
        .unwrap();
    statement
        .query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                serde_json::json!({
                    "change": row.get::<_, String>(1)?,
                    "category_id": row.get::<_, Option<i64>>(2)?,
                    "into_category_id": row.get::<_, Option<i64>>(3)?,
                    "name": row.get::<_, Option<String>>(4)?,
                    "kind": row.get::<_, Option<String>>(5)?,
                    "key_id": row.get::<_, i64>(6)?,
                    "state": row.get::<_, String>(7)?,
                    "created_batch_id": row.get::<_, i64>(8)?,
                    "answered_by": row.get::<_, Option<String>>(9)?,
                    "applied_batch_id": row.get::<_, Option<i64>>(10)?,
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
                journal
                    .approve_category_request(id, AnsweredBy::OwnerCommand)
                    .map(|approval| Some(approval.category))
            } else {
                journal
                    .decline_category_request(id, AnsweredBy::OwnerCommand)
                    .map(|()| None)
            }
        })
        .blocking_recv()
        .unwrap()
}

/// Approves the request `id` by owner command at the time `ms`.
fn approve(
    database: &Database,
    id: CategoryRequestId,
    ms: i64,
) -> Result<(BatchId, Approval), StorageError> {
    let batch = NewBatch {
        actor: Actor::Owner,
        operation: Operation::ApproveCategoryRequest,
        now: at(ms),
    };
    database
        .write(batch, Mode::Save, move |journal| {
            journal.approve_category_request(id, AnsweredBy::OwnerCommand)
        })
        .blocking_recv()
        .unwrap()
        .map(|(batch, approval)| (batch.unwrap(), approval))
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
            change: create("Coffee", CategoryKind::Spending),
            state: RequestState::Approved,
            key,
            made_at: at(NOW),
            answered_by: Some(AnsweredBy::OwnerCommand),
            applied_by: Some(batch),
            category_name: None,
            into_name: None,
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
                journal.request_category(key, &create("Coffee", CategoryKind::Spending))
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
        (page[0].id, &page[0].change),
        (
            CategoryRequestId(2),
            &create("Rent", CategoryKind::Spending)
        )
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
                            journal.request_category(key, &create(names[name], CategoryKind::Spending))
                        })
                        .blocking_recv()
                        .unwrap();
                    match asked {
                        Ok((_, id)) => made.push(id),
                        Err(StorageError::CategoryRequestWaiting(_) | StorageError::CategoryNameTaken) => {}
                        Err(error) => return Err(proptest::test_runner::TestCaseError::fail(format!("{error:?}"))),
                    }
                }
                Step::Approve(index) | Step::Decline(index) => {
                    let Some(&id) = made.get(index) else {
                        continue;
                    };
                    let approve = matches!(step, Step::Approve(_));
                    match answer(&database, id, approve, ms) {
                        Ok((_, Some(category))) => approved.push(category),
                        Ok(_) => {}
                        Err(StorageError::CategoryRequestNotWaiting(..)) => {}
                        Err(error) => return Err(proptest::test_runner::TestCaseError::fail(format!("{error:?}"))),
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

// Rename, merge, and change of kind (ADR-0009 decisions 1, 6 and 7, ADR-0004 decision 12).

const GROCERIES: CategoryId = CategoryId(1);
const DINING: CategoryId = CategoryId(2);
const HOUSING: CategoryId = CategoryId(3);
const UTILITIES: CategoryId = CategoryId(4);
const TRANSPORTATION: CategoryId = CategoryId(5);
const FEES: CategoryId = CategoryId(15);
const TAXES: CategoryId = CategoryId(16);
const PAYCHECK: CategoryId = CategoryId(17);
const CARD_PAYMENT: CategoryId = CategoryId(20);

fn rename(category: CategoryId, name: &str) -> CategoryChange {
    CategoryChange::Rename {
        category,
        name: name.to_owned(),
    }
}

fn merge(category: CategoryId, into: CategoryId) -> CategoryChange {
    CategoryChange::Merge { category, into }
}

fn change_kind(category: CategoryId, kind: CategoryKind) -> CategoryChange {
    CategoryChange::ChangeKind { category, kind }
}

/// A database with one full key, and an account of a provider connection to hold transactions.
fn ledger() -> (
    tempfile::TempDir,
    PathBuf,
    Database,
    KeyId,
    crate::storage::AccountId,
) {
    let (dir, path, database, key) = database();
    let connection = testing::add_connection(&path, "item-1", "token");
    let account = testing::add_account(&path, connection, "account-1");
    (dir, path, database, key, account)
}

/// Adds a posted or pending transaction of `amount` cents with the category `category`, set directly by a batch of its own.
fn classified(
    path: &Path,
    account: crate::storage::AccountId,
    amount: i64,
    state: &str,
    category: CategoryId,
) -> TransactionId {
    let transaction = testing::add_amount(path, account, amount, state);
    testing::classify(path, transaction, category.0);
    transaction
}

/// The journal entries of `batch`, in the order written.
fn entries_of(path: &Path, batch: BatchId) -> Vec<testing::StoredEntry> {
    testing::entries(path)
        .into_iter()
        .filter(|entry| entry.batch == batch.0)
        .collect()
}

fn json(text: Option<&str>) -> serde_json::Value {
    serde_json::from_str(text.unwrap()).unwrap()
}

/// The actor and the operation of the stored batch `batch`.
fn stored_batch(path: &Path, batch: BatchId) -> (String, String) {
    let batches = testing::batches(path);
    let stored = &batches[usize::try_from(batch.0 - 1).unwrap()];
    (stored.actor.clone(), stored.operation.clone())
}

#[test]
fn a_rename_a_merge_and_a_change_of_kind_are_held_waiting_unapplied_and_journaled_whole() {
    let (_dir, path, database, key) = database();
    let before = testing::categories(&path);
    let changes = [
        rename(GROCERIES, "Food"),
        merge(DINING, GROCERIES),
        change_kind(TAXES, CategoryKind::Transfer),
    ];
    let mut ids = Vec::new();
    for change in &changes {
        let (batch, id) = ask(&database, key, change.clone(), Mode::Save, NOW).unwrap();
        assert!(batch.is_some());
        ids.push(id);
    }
    let requests = listed(&database, NOW);
    assert_eq!(
        requests
            .iter()
            .map(|request| (request.id, &request.change, request.state, request.key))
            .collect::<Vec<_>>(),
        [
            (ids[0], &changes[0], RequestState::Waiting, key),
            (ids[1], &changes[1], RequestState::Waiting, key),
            (ids[2], &changes[2], RequestState::Waiting, key),
        ]
    );
    assert_eq!(
        requests
            .iter()
            .map(|request| (
                request.category_name.as_deref(),
                request.into_name.as_deref()
            ))
            .collect::<Vec<_>>(),
        [
            (Some("Groceries"), None),
            (Some("Dining out"), Some("Groceries")),
            (Some("Taxes"), None),
        ]
    );
    drop(database);
    assert_eq!(testing::categories(&path), before);
    let batches = testing::batches(&path);
    assert_eq!(batches.len(), 4);
    for stored in &batches[1..] {
        assert_eq!(
            (stored.actor.as_str(), stored.operation.as_str()),
            ("agent", "edit_categories")
        );
    }
    assert_eq!(rebuilt(&path), rows(&path));
    let rows = rows(&path);
    let held = |change: &str,
                category: i64,
                into: Option<i64>,
                name: Option<&str>,
                kind: Option<&str>,
                batch: i64| {
        serde_json::json!({
            "change": change,
            "category_id": category,
            "into_category_id": into,
            "name": name,
            "kind": kind,
            "key_id": key.0,
            "state": "waiting",
            "created_batch_id": batch,
            "answered_by": null,
            "applied_batch_id": null,
        })
    };
    assert_eq!(
        rows[&ids[0].0],
        held("rename", 1, None, Some("Food"), None, 2)
    );
    assert_eq!(rows[&ids[1].0], held("merge", 2, Some(1), None, None, 3));
    assert_eq!(
        rows[&ids[2].0],
        held("change_kind", 16, None, None, Some("transfer"), 4)
    );
}

#[test]
fn a_change_naming_a_category_that_is_not_offered_is_refused_with_it_and_nothing_is_written() {
    let (_dir, path, database, key) = database();
    testing::merge_category(&path, HOUSING.0, UTILITIES.0);
    let unknown = CategoryId(999);
    for (change, named) in [
        (rename(unknown, "Food"), unknown),
        (rename(HOUSING, "Home"), HOUSING),
        (merge(unknown, GROCERIES), unknown),
        (merge(GROCERIES, unknown), unknown),
        (merge(HOUSING, GROCERIES), HOUSING),
        (merge(GROCERIES, HOUSING), HOUSING),
        (change_kind(unknown, CategoryKind::Income), unknown),
        (change_kind(HOUSING, CategoryKind::Income), HOUSING),
    ] {
        for mode in [Mode::Save, Mode::Preview] {
            match ask(&database, key, change.clone(), mode, NOW) {
                Err(StorageError::CategoryNotFound(id)) => assert_eq!(id, named, "{change:?}"),
                other => panic!("{change:?}: {other:?}"),
            }
        }
    }
    drop(database);
    assert_eq!(testing::batches(&path).len(), 1);
    assert!(testing::category_requests(&path).is_empty());
}

#[test]
fn a_merge_of_two_categories_of_different_kinds_is_refused_before_it_reaches_the_owner() {
    let (_dir, path, database, key) = database();
    for (category, into) in [
        (GROCERIES, PAYCHECK),
        (CARD_PAYMENT, DINING),
        (PAYCHECK, CARD_PAYMENT),
    ] {
        for mode in [Mode::Save, Mode::Preview] {
            match ask(&database, key, merge(category, into), mode, NOW) {
                Err(StorageError::CategoryKindsDiffer {
                    category: refused,
                    into: kept,
                }) => assert_eq!((refused, kept), (category, into)),
                other => panic!("{other:?}"),
            }
        }
    }
    drop(database);
    assert_eq!(testing::batches(&path).len(), 1);
    assert!(testing::category_requests(&path).is_empty());
}

/// ADR-0009 decision 6 refuses a rename to a name that exists, ignoring case, and the category's own name exists too.
#[test]
fn a_rename_to_a_name_a_category_holds_ignoring_case_is_refused_its_own_included() {
    let (_dir, path, database, key) = database();
    testing::merge_category(&path, HOUSING.0, UTILITIES.0);
    for name in [
        "Dining out",
        "DINING OUT",
        "housing",
        "Paycheck",
        "Groceries",
        "GROCERIES",
    ] {
        for mode in [Mode::Save, Mode::Preview] {
            let refused = ask(&database, key, rename(GROCERIES, name), mode, NOW);
            assert!(
                matches!(refused, Err(StorageError::CategoryNameTaken)),
                "{name}: {refused:?}"
            );
        }
    }
    drop(database);
    assert_eq!(testing::batches(&path).len(), 1);
    assert!(testing::category_requests(&path).is_empty());
}

#[test]
fn a_change_of_kind_to_the_kind_the_category_has_is_refused() {
    let (_dir, path, database, key) = database();
    for (category, kind) in [
        (GROCERIES, CategoryKind::Spending),
        (PAYCHECK, CategoryKind::Income),
        (CARD_PAYMENT, CategoryKind::Transfer),
    ] {
        for mode in [Mode::Save, Mode::Preview] {
            match ask(&database, key, change_kind(category, kind), mode, NOW) {
                Err(StorageError::CategoryKindUnchanged(id)) => assert_eq!(id, category),
                other => panic!("{other:?}"),
            }
        }
    }
    drop(database);
    assert_eq!(testing::batches(&path).len(), 1);
    assert!(testing::category_requests(&path).is_empty());
}

/// ADR-0009 decision 7: a change of kind of a category that another category is merged into is refused before it reaches the owner, naming the batch of that merge, because the transactions the merge moved would change kind with it.
#[test]
fn a_change_of_kind_of_a_category_another_is_merged_into_is_refused_naming_the_merge_and_nothing_is_written()
 {
    let (_dir, path, database, key) = database();
    let (_, id) = ask(&database, key, merge(HOUSING, GROCERIES), Mode::Save, NOW).unwrap();
    let (merging, _) = approve(&database, id, NOW).unwrap();
    for mode in [Mode::Save, Mode::Preview] {
        match ask(
            &database,
            key,
            change_kind(GROCERIES, CategoryKind::Transfer),
            mode,
            NOW,
        ) {
            Err(StorageError::CategoryHoldsMerge {
                category,
                merged,
                batch,
            }) => assert_eq!((category, merged, batch), (GROCERIES, HOUSING, merging)),
            other => panic!("{other:?}"),
        }
    }
    drop(database);
    assert_eq!(testing::batches(&path).len(), 3);
    assert_eq!(
        testing::category_requests(&path),
        [(id.0, "approved".to_owned())]
    );
    assert_eq!(testing::categories(&path)[0].2, "spending");
}

/// ADR-0009 decision 7: a change of kind asked before another category was merged into the category is refused at approval, naming the batch of that merge, and stays waiting.
#[test]
fn an_approval_of_a_change_of_kind_is_refused_while_another_category_is_merged_into_it_and_it_keeps_waiting()
 {
    let (_dir, path, database, key) = database();
    let (_, kind) = ask(
        &database,
        key,
        change_kind(GROCERIES, CategoryKind::Transfer),
        Mode::Save,
        NOW,
    )
    .unwrap();
    let (_, into) = ask(&database, key, merge(HOUSING, GROCERIES), Mode::Save, NOW).unwrap();
    let (merging, _) = approve(&database, into, NOW).unwrap();

    match approve(&database, kind, NOW) {
        Err(StorageError::CategoryHoldsMerge {
            category,
            merged,
            batch,
        }) => assert_eq!((category, merged, batch), (GROCERIES, HOUSING, merging)),
        other => panic!("{other:?}"),
    }

    assert_eq!(listed(&database, NOW)[0].state, RequestState::Waiting);
    drop(database);
    assert_eq!(testing::batches(&path).len(), 4);
    assert_eq!(testing::categories(&path)[0].2, "spending");
}

#[test]
fn an_identical_waiting_rename_merge_or_change_of_kind_is_refused_with_its_identifier() {
    let (_dir, path, database, key) = database();
    let ids: Vec<CategoryRequestId> = [
        rename(GROCERIES, "Food"),
        merge(DINING, GROCERIES),
        change_kind(TAXES, CategoryKind::Transfer),
    ]
    .into_iter()
    .map(|change| ask(&database, key, change, Mode::Save, NOW).unwrap().1)
    .collect();
    for (twin, waiting) in [
        (rename(GROCERIES, "Food"), ids[0]),
        (rename(GROCERIES, "FOOD"), ids[0]),
        (merge(DINING, GROCERIES), ids[1]),
        (change_kind(TAXES, CategoryKind::Transfer), ids[2]),
    ] {
        for mode in [Mode::Save, Mode::Preview] {
            match ask(&database, key, twin.clone(), mode, NOW) {
                Err(StorageError::CategoryRequestWaiting(id)) => assert_eq!(id, waiting),
                other => panic!("{twin:?}: {other:?}"),
            }
        }
    }
    for different in [
        rename(GROCERIES, "Meals"),
        rename(DINING, "Food"),
        merge(GROCERIES, DINING),
        merge(DINING, UTILITIES),
        change_kind(TAXES, CategoryKind::Income),
        change_kind(FEES, CategoryKind::Transfer),
        create("Food", CategoryKind::Spending),
    ] {
        ask(&database, key, different, Mode::Save, NOW).unwrap();
    }
    drop(database);
    assert_eq!(testing::category_requests(&path).len(), 10);
}

#[test]
fn an_approved_rename_renames_the_category_in_an_owner_batch_journaled_on_it_and_totals_stay() {
    let (_dir, path, database, key, account) = ledger();
    classified(&path, account, 1_250, "posted", GROCERIES);
    classified(&path, account, -300, "posted", GROCERIES);
    let totals = testing::counted_totals(&path);
    let (_, id) = ask(&database, key, rename(GROCERIES, "Food"), Mode::Save, NOW).unwrap();
    let (batch, approval) = approve(&database, id, NOW).unwrap();
    assert_eq!(
        approval,
        Approval {
            category: Category {
                id: GROCERIES,
                name: "Food".to_owned(),
                kind: CategoryKind::Spending,
            },
            merged: None,
        }
    );
    let request = &listed(&database, NOW)[0];
    assert_eq!(
        (request.state, request.applied_by),
        (RequestState::Approved, Some(batch))
    );
    ask(
        &database,
        key,
        create("Groceries", CategoryKind::Spending),
        Mode::Save,
        NOW,
    )
    .unwrap();
    assert!(matches!(
        ask(
            &database,
            key,
            create("FOOD", CategoryKind::Income),
            Mode::Save,
            NOW
        ),
        Err(StorageError::CategoryNameTaken)
    ));
    drop(database);
    assert_eq!(
        testing::folded_names(&path)[0],
        ("Food".to_owned(), "food".to_owned(), None)
    );
    assert_eq!(testing::counted_totals(&path), totals);
    assert_eq!(
        stored_batch(&path, batch),
        ("owner".to_owned(), "approve_category_request".to_owned())
    );
    let entries = entries_of(&path, batch);
    assert_eq!(entries.len(), 4);
    let renamed: Vec<_> = entries
        .iter()
        .filter(|entry| entry.record.0 == "category_id")
        .collect();
    assert_eq!(renamed.len(), 1);
    assert_eq!(
        (
            renamed[0].record.1,
            renamed[0].field.as_deref(),
            json(renamed[0].old.as_deref()),
            json(renamed[0].new.as_deref())
        ),
        (
            GROCERIES.0,
            Some("name"),
            serde_json::json!("Groceries"),
            serde_json::json!("Food")
        )
    );
    assert_eq!(rebuilt(&path), rows(&path));
}

#[test]
fn an_approved_change_of_kind_moves_only_the_category_s_counted_total_to_its_new_kind() {
    let (_dir, path, database, key, account) = ledger();
    for (amount, category) in [
        (10_000, TAXES),
        (-2_500, TAXES),
        (4_000, GROCERIES),
        (-90_000, PAYCHECK),
        (50_000, CARD_PAYMENT),
    ] {
        classified(&path, account, amount, "posted", category);
    }
    classified(&path, account, 7_000, "pending", TAXES);
    let (by_category, by_kind) = testing::counted_totals(&path);
    assert_eq!(by_kind["spending"], 11_500);
    assert_eq!(by_kind["transfer"], 50_000);
    let (_, id) = ask(
        &database,
        key,
        change_kind(TAXES, CategoryKind::Transfer),
        Mode::Save,
        NOW,
    )
    .unwrap();
    let (batch, approval) = approve(&database, id, NOW).unwrap();
    assert_eq!(
        approval,
        Approval {
            category: Category {
                id: TAXES,
                name: "Taxes".to_owned(),
                kind: CategoryKind::Transfer,
            },
            merged: None,
        }
    );
    drop(database);
    let (after_category, after_kind) = testing::counted_totals(&path);
    assert_eq!(after_category, by_category);
    assert_eq!(after_kind["spending"], 4_000);
    assert_eq!(after_kind["transfer"], 57_500);
    assert_eq!(after_kind["income"], -90_000);
    assert_eq!(
        after_kind.values().sum::<i64>(),
        by_kind.values().sum::<i64>()
    );
    assert_eq!(
        testing::categories(&path)[15],
        (16, "Taxes".to_owned(), "transfer".to_owned())
    );
    let changed: Vec<_> = entries_of(&path, batch)
        .into_iter()
        .filter(|entry| entry.record.0 == "category_id")
        .collect();
    assert_eq!(changed.len(), 1);
    assert_eq!(
        (
            changed[0].record.1,
            changed[0].field.as_deref(),
            json(changed[0].old.as_deref()),
            json(changed[0].new.as_deref())
        ),
        (
            TAXES.0,
            Some("kind"),
            serde_json::json!("spending"),
            serde_json::json!("transfer")
        )
    );
}

/// ADR-0004 decision 12 and ADR-0003 decision 5: a merge re-points the rules in force and every transaction of the merged category, each with its journal entry holding the old category and what set it, so the owner undo of the merge can restore them.
#[test]
fn an_approved_merge_re_points_every_rule_in_force_and_transaction_and_marks_the_category_merged() {
    let (_dir, path, database, key, account) = ledger();
    let coffee = CategoryId(testing::add_spending_category(&path, "Coffee"));
    let rule = testing::add_rule(&path, "STARBUCKS", coffee.0);
    let old_rule = testing::add_rule(&path, "OLDCAFE", coffee.0);
    testing::undo_rule(&path, old_rule);
    let by_rule = testing::add_amount(&path, account, 500, "posted");
    testing::set_by_rule(&path, by_rule, rule);
    let direct = classified(&path, account, 700, "posted", coffee);
    let pending = classified(&path, account, 300, "pending", coffee);
    let duplicate = classified(&path, account, 500, "posted", coffee);
    testing::mark_duplicate(&path, duplicate, by_rule);
    let unlinked = classified(&path, account, 900, "posted", coffee);
    testing::end_links(&path, unlinked);
    let dining = classified(&path, account, 1_000, "posted", DINING);
    let queued = testing::add_amount(&path, account, 50, "posted");
    let (by_category, by_kind) = testing::counted_totals(&path);
    assert_eq!(by_category[&coffee.0], 1_200);
    assert_eq!(by_category[&DINING.0], 1_000);
    let before = testing::transactions(&path);

    let (_, id) = ask(&database, key, merge(coffee, DINING), Mode::Save, NOW).unwrap();
    let (batch, approval) = approve(&database, id, NOW).unwrap();
    assert_eq!(
        approval,
        Approval {
            category: Category {
                id: DINING,
                name: "Dining out".to_owned(),
                kind: CategoryKind::Spending,
            },
            merged: Some(Merged {
                category: coffee,
                rules: 1,
                transactions: 5,
            }),
        }
    );
    let offered = database
        .read(|reader| reader.categories(None, 100))
        .blocking_recv()
        .unwrap()
        .unwrap();
    assert!(!offered.iter().any(|category| category.id == coffee));
    drop(database);

    let (after_category, after_kind) = testing::counted_totals(&path);
    assert_eq!(after_kind, by_kind);
    assert_eq!(after_category.get(&coffee.0), None);
    assert_eq!(after_category[&DINING.0], 2_200);

    let after = testing::transactions(&path);
    let stored = |transaction: TransactionId| {
        let found = after
            .iter()
            .find(|stored| stored.id == transaction)
            .unwrap();
        (
            found.category,
            found.category_set_by,
            found.category_set_by_rule,
        )
    };
    assert_eq!(stored(by_rule), (Some(DINING.0), None, Some(rule)));
    for moved in [direct, pending, duplicate, unlinked] {
        assert_eq!(stored(moved), (Some(DINING.0), Some(batch), None));
    }
    let untouched = |transaction: TransactionId| {
        let found = before
            .iter()
            .find(|stored| stored.id == transaction)
            .unwrap();
        (
            found.category,
            found.category_set_by,
            found.category_set_by_rule,
        )
    };
    assert_eq!(stored(dining), untouched(dining));
    assert_eq!(stored(queued), (None, None, None));
    assert!(after.iter().all(|stored| stored.category != Some(coffee.0)));
    let rules = testing::rules(&path);
    let found = |id: RuleId| rules.iter().find(|stored| stored.id == id).unwrap();
    assert_eq!(
        (found(rule).category, found(rule).in_force),
        (DINING.0, true)
    );
    assert_eq!(
        (found(old_rule).category, found(old_rule).in_force),
        (coffee.0, false)
    );
    assert_eq!(
        testing::folded_names(&path).last().unwrap(),
        &("Coffee".to_owned(), "coffee".to_owned(), Some(DINING.0))
    );

    assert_eq!(
        stored_batch(&path, batch),
        ("owner".to_owned(), "approve_category_request".to_owned())
    );
    let entries = entries_of(&path, batch);
    assert_eq!(entries.len(), 10, "{entries:?}");
    let marked: Vec<_> = entries
        .iter()
        .filter(|entry| entry.record == ("category_id", coffee.0))
        .collect();
    assert_eq!(marked.len(), 1);
    assert_eq!(
        (
            marked[0].field.as_deref(),
            json(marked[0].old.as_deref()),
            json(marked[0].new.as_deref())
        ),
        (
            Some("merged_into_category_id"),
            serde_json::Value::Null,
            serde_json::json!(DINING.0)
        )
    );
    let re_pointed = entries
        .iter()
        .find(|entry| entry.record == ("rule_id", rule.0))
        .unwrap();
    assert_eq!(
        (
            re_pointed.field.as_deref(),
            json(re_pointed.old.as_deref()),
            json(re_pointed.new.as_deref())
        ),
        (
            Some("category"),
            serde_json::json!({"category": coffee.0}),
            serde_json::json!({"category": DINING.0})
        )
    );
    let moved = |transaction: TransactionId| {
        let entry = entries
            .iter()
            .find(|entry| entry.record == ("transaction_id", transaction.0))
            .unwrap();
        assert_eq!(entry.field.as_deref(), Some("category"));
        (json(entry.old.as_deref()), json(entry.new.as_deref()))
    };
    assert_eq!(
        moved(by_rule),
        (
            serde_json::json!({"category": coffee.0, "set_by": {"rule": rule.0}}),
            serde_json::json!({"category": DINING.0, "set_by": {"rule": rule.0}})
        )
    );
    for transaction in [direct, pending, duplicate, unlinked] {
        let set = untouched(transaction).1.unwrap();
        assert_eq!(
            moved(transaction),
            (
                serde_json::json!({"category": coffee.0, "set_by": {"batch": set.0}}),
                serde_json::json!({"category": DINING.0, "set_by": {"batch": batch.0}})
            )
        );
    }
    assert_eq!(rebuilt(&path), rows(&path));
}

/// ADR-0004 decision 12: after an approved merge, the overview shows the kept category alone, with the merged category's spending in it, and the pending line as it was.
#[test]
fn after_an_approved_merge_the_overview_shows_only_the_kept_category_with_the_merged_spending() {
    let (_dir, path, database, key, account) = ledger();
    let coffee = CategoryId(testing::add_spending_category(&path, "Coffee"));
    let rule = testing::add_rule(&path, "STARBUCKS", coffee.0);
    let by_rule = testing::add_amount(&path, account, 500, "posted");
    testing::set_by_rule(&path, by_rule, rule);
    classified(&path, account, 700, "posted", coffee);
    classified(&path, account, 300, "pending", coffee);
    classified(&path, account, 1_000, "posted", DINING);
    let day: jiff::civil::Date = "2026-12-01".parse().unwrap();
    let overview = || {
        database
            .read(move |reader| reader.overview(day, day))
            .blocking_recv()
            .unwrap()
            .unwrap()
    };
    let spending =
        |category: CategoryId, name: &str, total: i64| crate::storage::CategorySpending {
            category,
            name: name.to_owned(),
            total: crate::money::Cents::new(total),
        };
    let before = overview();
    assert_eq!(
        before.spending,
        [
            spending(DINING, "Dining out", 1_000),
            spending(coffee, "Coffee", 1_200)
        ]
    );

    let (_, id) = ask(&database, key, merge(coffee, DINING), Mode::Save, NOW).unwrap();
    approve(&database, id, NOW).unwrap();
    let after = overview();
    assert_eq!(after.spending, [spending(DINING, "Dining out", 2_200)]);
    assert_eq!(after.pending, before.pending);
    assert_eq!(after.pending.count, 1);
}

/// ADR-0003 decision 5: newer work is never overwritten. A rename or a change of kind whose field a later batch changed, and a request naming a category merged away since, are refused at approval with the batch that changed it, and stay waiting. A change made before the request, or to another field, leaves it as asked.
#[test]
fn an_approval_refuses_a_request_whose_field_a_later_batch_changed_or_whose_category_merged_away() {
    let (_dir, path, database, key) = database();
    let held = |change: CategoryChange| ask(&database, key, change, Mode::Save, NOW).unwrap().1;
    let food = held(rename(GROCERIES, "Food"));
    let meals = held(rename(GROCERIES, "Meals"));
    let transfer = held(change_kind(TAXES, CategoryKind::Transfer));
    let income = held(change_kind(TAXES, CategoryKind::Income));
    let into = held(merge(HOUSING, UTILITIES));
    let kind = held(change_kind(GROCERIES, CategoryKind::Transfer));
    let away = held(merge(UTILITIES, DINING));
    let from = held(merge(DINING, TRANSPORTATION));
    let renamed_from = held(rename(DINING, "Eating out"));
    let refused = |id: CategoryRequestId| match approve(&database, id, NOW) {
        Err(StorageError::CategoryChanged { category, batch }) => (category, batch),
        other => panic!("{other:?}"),
    };
    let (renamed, _) = approve(&database, food, NOW).unwrap();
    assert_eq!(refused(meals), (GROCERIES, renamed));
    let (kinded, _) = approve(&database, transfer, NOW).unwrap();
    assert_eq!(refused(income), (TAXES, kinded));
    approve(&database, into, NOW).unwrap();
    approve(&database, kind, NOW).unwrap();
    let (merged, _) = approve(&database, from, NOW).unwrap();
    assert_eq!(refused(away), (DINING, merged));
    assert_eq!(refused(renamed_from), (DINING, merged));
    let later = held(rename(GROCERIES, "Produce"));
    approve(&database, later, NOW).unwrap();
    let states: Vec<RequestState> = listed(&database, NOW)
        .iter()
        .map(|request| request.state)
        .collect();
    assert_eq!(
        states,
        [
            RequestState::Approved,
            RequestState::Waiting,
            RequestState::Approved,
            RequestState::Waiting,
            RequestState::Approved,
            RequestState::Approved,
            RequestState::Waiting,
            RequestState::Approved,
            RequestState::Waiting,
            RequestState::Approved,
        ]
    );
    drop(database);
    assert_eq!(testing::batches(&path).len(), 17);
    assert_eq!(
        testing::folded_names(&path)[0],
        ("Produce".to_owned(), "produce".to_owned(), None)
    );
    assert_eq!(rebuilt(&path), rows(&path));
}

#[test]
fn an_approval_refuses_a_rename_whose_name_a_category_took_since_and_it_keeps_waiting() {
    let (_dir, path, database, key) = database();
    let (_, renamed) = ask(&database, key, rename(GROCERIES, "Coffee"), Mode::Save, NOW).unwrap();
    let (_, created) = ask(
        &database,
        key,
        create("coffee", CategoryKind::Spending),
        Mode::Save,
        NOW,
    )
    .unwrap();
    approve(&database, created, NOW).unwrap();
    assert!(matches!(
        approve(&database, renamed, NOW),
        Err(StorageError::CategoryNameTaken)
    ));
    assert_eq!(listed(&database, NOW)[0].state, RequestState::Waiting);
    drop(database);
    assert_eq!(testing::batches(&path).len(), 4);
    assert_eq!(testing::folded_names(&path)[0].0, "Groceries");
}

#[test]
fn a_merge_request_lapses_after_7_days_takes_no_answer_and_no_longer_blocks_its_twin() {
    let (_dir, path, database, key) = database();
    let (_, first) = ask(&database, key, merge(DINING, GROCERIES), Mode::Save, NOW).unwrap();
    match approve(&database, first, NOW + 7 * DAY) {
        Err(StorageError::CategoryRequestNotWaiting(id, RequestState::Lapsed)) => {
            assert_eq!(id, first);
        }
        other => panic!("{other:?}"),
    }
    let (_, second) = ask(
        &database,
        key,
        merge(DINING, GROCERIES),
        Mode::Save,
        NOW + 7 * DAY,
    )
    .unwrap();
    assert_ne!(second, first);
    drop(database);
    assert_eq!(testing::folded_names(&path)[1].2, None);
}

/// One generated change among three spending categories and one income category.
fn change() -> impl proptest::strategy::Strategy<Value = CategoryChange> {
    use proptest::prelude::{Just, Strategy};
    let category =
        || proptest::prop_oneof![Just(GROCERIES), Just(DINING), Just(HOUSING), Just(PAYCHECK)];
    let kinds = [
        CategoryKind::Spending,
        CategoryKind::Income,
        CategoryKind::Transfer,
    ];
    proptest::prop_oneof![
        (category(), 0_usize..3)
            .prop_map(|(category, name)| rename(category, ["Food", "Meals", "Home"][name])),
        (category(), category())
            .prop_filter("a merge names two categories", |(category, into)| category
                != into)
            .prop_map(|(category, into)| merge(category, into)),
        (category(), 0_usize..3)
            .prop_map(move |(category, kind)| change_kind(category, kinds[kind])),
    ]
}

/// A category as the journal rebuilds it: its name, its kind, and the category it was merged into.
type Rebuilt = std::collections::BTreeMap<i64, (String, String, Option<i64>)>;

proptest::proptest! {
    #![proptest_config(proptest::prelude::ProptestConfig::with_cases(32))]

    /// ADR-0026 decision 3: every change an approval makes has its journal entry, so the categories and each transaction's category are rebuilt from the starting state and the journal, and no approval changes the counted grand total. Through requests and approvals, a category merged into another keeps that category's kind (ADR-0009 decision 7). No owner undo runs here: the owner's undo of a change of kind of a category merged away since is accepted and leaves the two kinds apart, and the owner_undo tests pin it.
    #[test]
    fn every_change_an_approval_makes_has_its_journal_entry_and_the_grand_total_stays(
        steps in proptest::collection::vec((change(), proptest::bool::ANY), 1..12)
    ) {
        let (_dir, path, database, key, account) = ledger();
        for (category, amount) in [(GROCERIES, 1_000), (DINING, 2_000), (HOUSING, -500), (PAYCHECK, -9_000)] {
            classified(&path, account, amount, "posted", category);
            let rule = testing::add_rule(&path, &format!("MERCHANT {}", category.0), category.0);
            let transaction = testing::add_amount(&path, account, 100, "posted");
            testing::set_by_rule(&path, transaction, rule);
        }
        let grand = |path: &Path| testing::counted_totals(path).0.values().sum::<i64>();
        let total = grand(&path);
        let mut categories: Rebuilt = testing::categories(&path)
            .into_iter()
            .map(|(id, name, kind)| (id, (name, kind, None)))
            .collect();
        let mut transactions: std::collections::BTreeMap<i64, Option<i64>> = testing::transactions(&path)
            .iter()
            .map(|stored| (stored.id.0, stored.category))
            .collect();
        for (change, approved) in steps {
            let id = match ask(&database, key, change, Mode::Save, NOW) {
                Ok((_, id)) => id,
                Err(
                    StorageError::CategoryNotFound(_)
                    | StorageError::CategoryKindUnchanged(_)
                    | StorageError::CategoryKindsDiffer { .. }
                    | StorageError::CategoryRequestWaiting(_)
                    | StorageError::CategoryNameTaken
                    | StorageError::CategoryHoldsMerge { .. },
                ) => continue,
                Err(error) => return Err(proptest::test_runner::TestCaseError::fail(format!("{error:?}"))),
            };
            if approved
                && let Err(error) = approve(&database, id, NOW)
            {
                return Err(proptest::test_runner::TestCaseError::fail(format!("{error:?}")));
            }
        }
        drop(database);
        proptest::prop_assert_eq!(grand(&path), total);
        proptest::prop_assert_eq!(rebuilt(&path), rows(&path));

        for entry in testing::entries(&path) {
            match (entry.record.0, entry.field.as_deref()) {
                ("category_id", None) => {
                    let made = json(entry.new.as_deref());
                    categories.insert(entry.record.1, (
                        made["name"].as_str().unwrap().to_owned(),
                        made["kind"].as_str().unwrap().to_owned(),
                        None,
                    ));
                }
                ("category_id", Some(field)) => {
                    let category = categories.get_mut(&entry.record.1).unwrap();
                    let (old, new) = (json(entry.old.as_deref()), json(entry.new.as_deref()));
                    match field {
                        "name" => {
                            proptest::prop_assert_eq!(old, serde_json::json!(category.0));
                            category.0 = new.as_str().unwrap().to_owned();
                        }
                        "kind" => {
                            proptest::prop_assert_eq!(old, serde_json::json!(category.1));
                            category.1 = new.as_str().unwrap().to_owned();
                        }
                        "merged_into_category_id" => {
                            proptest::prop_assert_eq!(old, serde_json::json!(category.2));
                            category.2 = new.as_i64();
                        }
                        other => proptest::prop_assert!(false, "field {}", other),
                    }
                }
                ("transaction_id", Some("category")) => {
                    let held = transactions.get_mut(&entry.record.1).unwrap();
                    proptest::prop_assert_eq!(json(entry.old.as_deref())["category"].as_i64(), *held);
                    *held = json(entry.new.as_deref())["category"].as_i64();
                }
                _ => {}
            }
        }
        let stored: Rebuilt = testing::categories(&path)
            .into_iter()
            .zip(testing::folded_names(&path))
            .map(|((id, name, kind), (_, _, merged))| (id, (name, kind, merged)))
            .collect();
        proptest::prop_assert_eq!(&categories, &stored);
        for (category, (_, kind, into)) in &stored {
            if let Some(into) = into {
                proptest::prop_assert_eq!(kind, &stored[into].1, "category {} merged into {}", category, into);
            }
        }
        let merged: Vec<i64> = stored
            .iter()
            .filter(|(_, (_, _, merged))| merged.is_some())
            .map(|(id, _)| *id)
            .collect();
        for transaction in testing::transactions(&path) {
            proptest::prop_assert_eq!(transactions[&transaction.id.0], transaction.category);
            proptest::prop_assert!(transaction.category.is_none_or(|category| !merged.contains(&category)));
        }
        for rule in testing::rules(&path) {
            proptest::prop_assert!(!rule.in_force || !merged.contains(&rule.category));
        }
    }
}
