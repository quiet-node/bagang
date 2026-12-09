use super::{
    Change, EditCategoriesRequest, HeldRequest, RequestState, clean_name, edit_categories,
};
use crate::ops::{Agent, Caller, CreateKeyRequest, OpError, create_key};
use crate::storage::{
    self, CategoryKind, CategoryRequestId, DATABASE_FILE, Database, KeyKind, Opened, testing,
};
use std::path::PathBuf;

fn now() -> jiff::Timestamp {
    jiff::Timestamp::from_millisecond(1_765_000_000_000).unwrap()
}

/// A database and a full key's caller.
async fn setup() -> (tempfile::TempDir, PathBuf, Database, Caller) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(DATABASE_FILE);
    let Opened::Ready(database) = storage::open(&path).unwrap() else {
        panic!("a new database is never newer");
    };
    let request = CreateKeyRequest {
        name: "claude".to_owned(),
        kind: KeyKind::Full,
    };
    let key = create_key(&database, Caller::Owner, request, now())
        .await
        .unwrap();
    let caller = Caller::Agent(Agent {
        id: key.id,
        name: key.name,
        kind: KeyKind::Full,
    });
    (dir, path, database, caller)
}

fn create(name: &str, preview: bool) -> EditCategoriesRequest {
    EditCategoriesRequest {
        change: Change::Create,
        name: name.to_owned(),
        kind: CategoryKind::Spending,
        preview,
    }
}

#[tokio::test]
async fn a_create_request_is_held_waiting_in_one_agent_batch() {
    let (_dir, path, database, caller) = setup().await;
    let held = edit_categories(&database, caller, create("Coffee", false), now())
        .await
        .unwrap();
    assert_eq!(held.id, CategoryRequestId(1));
    assert_eq!(held.state, RequestState::Waiting);
    assert!(held.batch.is_some());
    assert!(!held.preview);
    drop(database);
    let batches = testing::batches(&path);
    assert_eq!(batches.len(), 2);
    assert_eq!(
        (batches[1].actor.as_str(), batches[1].operation.as_str()),
        ("agent", "edit_categories")
    );
    assert_eq!(testing::entry_values(&path).len(), 2);
    assert_eq!(
        testing::category_requests(&path),
        [(1, "waiting".to_owned())]
    );
}

#[tokio::test]
async fn sent_twice_the_second_request_changes_nothing_and_names_the_waiting_one() {
    let (_dir, path, database, caller) = setup().await;
    let first = edit_categories(&database, caller.clone(), create("Coffee", false), now())
        .await
        .unwrap();
    for preview in [false, true] {
        match edit_categories(&database, caller.clone(), create("Coffee", preview), now()).await {
            Err(OpError::CategoryRequestWaiting { id }) => assert_eq!(id, first.id),
            other => panic!("{other:?}"),
        }
    }
    drop(database);
    assert_eq!(testing::batches(&path).len(), 2);
    assert_eq!(testing::entry_values(&path).len(), 2);
    assert_eq!(testing::category_requests(&path).len(), 1);
}

#[tokio::test]
async fn a_preview_answers_in_the_same_form_and_saves_and_journals_nothing() {
    let (_dir, path, database, caller) = setup().await;
    let preview = edit_categories(&database, caller.clone(), create("Coffee", true), now())
        .await
        .unwrap();
    let saved = edit_categories(&database, caller, create("Coffee", false), now())
        .await
        .unwrap();
    assert_eq!(
        preview,
        HeldRequest {
            batch: None,
            preview: true,
            ..saved
        }
    );
    drop(database);
    assert_eq!(testing::batches(&path).len(), 2);
    assert_eq!(testing::category_requests(&path).len(), 1);
}

#[tokio::test]
async fn a_name_is_held_cleaned_and_an_empty_or_long_one_is_refused_with_nothing_written() {
    let (_dir, path, database, caller) = setup().await;
    let held = edit_categories(
        &database,
        caller.clone(),
        create(" Cof\u{200B}fee\n", false),
        now(),
    )
    .await
    .unwrap();
    assert_eq!(held.name, "Coffee");
    for name in ["", " \u{200B}\t", &"x".repeat(41)] {
        assert!(matches!(
            edit_categories(&database, caller.clone(), create(name, false), now()).await,
            Err(OpError::CategoryNameInvalid)
        ));
    }
    drop(database);
    assert_eq!(testing::category_requests(&path).len(), 1);
}

#[test]
fn a_name_keeps_visible_text_and_counts_characters_not_bytes() {
    assert_eq!(clean_name("Café ☕").unwrap(), "Café ☕");
    assert_eq!(clean_name(&"é".repeat(40)).unwrap(), "é".repeat(40));
    assert_eq!(
        clean_name("\u{202E}Rent\u{2066}\u{FEFF}\u{E0041}\u{00AD}").unwrap(),
        "Rent"
    );
    assert_eq!(clean_name("Line\u{2028}Two\r\n").unwrap(), "LineTwo");
}

#[test]
fn the_request_names_its_fields_and_refuses_others() {
    let request: EditCategoriesRequest =
        serde_json::from_str(r#"{"change":"create","name":"Coffee","kind":"income"}"#).unwrap();
    assert!(!request.preview);
    assert_eq!(request.kind, CategoryKind::Income);
    for refused in [
        r#"{"change":"rename","name":"Coffee","kind":"income"}"#,
        r#"{"change":"create","name":"Coffee"}"#,
        r#"{"change":"create","name":"Coffee","kind":"savings"}"#,
        r#"{"change":"create","name":"Coffee","kind":"income","approve":true}"#,
    ] {
        assert!(
            serde_json::from_str::<EditCategoriesRequest>(refused).is_err(),
            "{refused}"
        );
    }
}

#[tokio::test]
async fn a_create_request_for_a_name_a_category_holds_is_refused_ignoring_case_with_nothing_written()
 {
    let (_dir, path, database, caller) = setup().await;
    testing::add_category(&path, "Café Crème", "spending");
    for name in [
        "Groceries",
        "GROCERIES",
        " groceries\u{200B} ",
        "CAFÉ CRÈME",
    ] {
        for preview in [false, true] {
            let refused =
                edit_categories(&database, caller.clone(), create(name, preview), now()).await;
            assert!(
                matches!(refused, Err(OpError::CategoryNameTaken)),
                "{name}: {refused:?}"
            );
        }
    }
    drop(database);
    assert_eq!(testing::batches(&path).len(), 1);
    assert!(testing::category_requests(&path).is_empty());
}

#[tokio::test]
async fn a_merged_category_s_name_stays_taken() {
    let (_dir, path, database, caller) = setup().await;
    testing::merge_category(&path, 2, 1);
    let name = testing::categories(&path)[1].1.clone();
    let refused = edit_categories(&database, caller, create(&name, false), now()).await;
    assert!(
        matches!(refused, Err(OpError::CategoryNameTaken)),
        "{refused:?}"
    );
}

#[test]
fn every_starter_category_name_is_already_clean() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(DATABASE_FILE);
    drop(storage::open(&path).unwrap());
    let names = testing::categories(&path);
    assert!(!names.is_empty());
    for (_, name, _) in names {
        assert_eq!(clean_name(&name).unwrap(), name);
    }
}
