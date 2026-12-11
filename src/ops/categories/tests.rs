use super::{
    Change, EditCategoriesRequest, HeldRequest, RequestState, clean_name, edit_categories,
};
use crate::ops::{Agent, Caller, CreateKeyRequest, OpError, create_key};
use crate::storage::{
    self, CategoryChange, CategoryId, CategoryKind, CategoryRequestId, DATABASE_FILE, Database,
    KeyKind, Opened, testing,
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
        category: None,
        into: None,
        name: Some(name.to_owned()),
        kind: Some(CategoryKind::Spending),
        preview,
    }
}

fn rename(category: i64, name: &str) -> EditCategoriesRequest {
    EditCategoriesRequest {
        change: Change::Rename,
        category: Some(CategoryId(category)),
        into: None,
        name: Some(name.to_owned()),
        kind: None,
        preview: false,
    }
}

fn merge(category: i64, into: i64) -> EditCategoriesRequest {
    EditCategoriesRequest {
        change: Change::Merge,
        category: Some(CategoryId(category)),
        into: Some(CategoryId(into)),
        name: None,
        kind: None,
        preview: false,
    }
}

fn change_kind(category: i64, kind: CategoryKind) -> EditCategoriesRequest {
    EditCategoriesRequest {
        change: Change::Kind,
        category: Some(CategoryId(category)),
        into: None,
        name: None,
        kind: Some(kind),
        preview: false,
    }
}

/// A rename, a merge, and a change of kind of starter categories, each as an agent asks for it and as it is held.
fn changes() -> [(EditCategoriesRequest, CategoryChange); 3] {
    [
        (
            rename(1, "Food"),
            CategoryChange::Rename {
                category: CategoryId(1),
                name: "Food".to_owned(),
            },
        ),
        (
            merge(2, 1),
            CategoryChange::Merge {
                category: CategoryId(2),
                into: CategoryId(1),
            },
        ),
        (
            change_kind(16, CategoryKind::Transfer),
            CategoryChange::ChangeKind {
                category: CategoryId(16),
                kind: CategoryKind::Transfer,
            },
        ),
    ]
}

/// The caller of a new key of `kind`.
async fn agent(database: &Database, name: &str, kind: KeyKind) -> Caller {
    let request = CreateKeyRequest {
        name: name.to_owned(),
        kind,
    };
    let key = create_key(database, Caller::Owner, request, now())
        .await
        .unwrap();
    Caller::Agent(Agent {
        id: key.id,
        name: key.name,
        kind,
    })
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
    assert_eq!(
        held.change,
        CategoryChange::Create {
            name: "Coffee".to_owned(),
            kind: CategoryKind::Spending
        }
    );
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
    assert_eq!(request.kind, Some(CategoryKind::Income));
    let request: EditCategoriesRequest =
        serde_json::from_str(r#"{"change":"merge","category":2,"into":1,"preview":true}"#).unwrap();
    assert_eq!(
        (request.change, request.category, request.into),
        (Change::Merge, Some(CategoryId(2)), Some(CategoryId(1)))
    );
    assert!(request.preview);
    for refused in [
        r#"{"change":"delete","category":1}"#,
        r#"{"change":"create","name":"Coffee","kind":"savings"}"#,
        r#"{"change":"create","name":"Coffee","kind":"income","approve":true}"#,
        r#"{"change":"merge","category":"Dining out","into":1}"#,
    ] {
        assert!(
            serde_json::from_str::<EditCategoriesRequest>(refused).is_err(),
            "{refused}"
        );
    }
}

/// ADR-0009 decision 7: a create without a kind is refused before it reaches the owner, and so is any request that lacks a field its change needs or names one it does not take.
#[tokio::test]
async fn a_request_that_lacks_a_field_its_change_needs_or_names_another_is_invalid() {
    let (_dir, path, database, caller) = setup().await;
    let mut without_kind = create("Coffee", false);
    without_kind.kind = None;
    let mut create_naming_a_category = create("Coffee", false);
    create_naming_a_category.category = Some(CategoryId(1));
    let mut rename_without_category = rename(1, "Food");
    rename_without_category.category = None;
    let mut rename_without_name = rename(1, "Food");
    rename_without_name.name = None;
    let mut rename_with_kind = rename(1, "Food");
    rename_with_kind.kind = Some(CategoryKind::Income);
    let mut merge_without_into = merge(2, 1);
    merge_without_into.into = None;
    let mut merge_with_name = merge(2, 1);
    merge_with_name.name = Some("Food".to_owned());
    let mut kind_without_kind = change_kind(16, CategoryKind::Transfer);
    kind_without_kind.kind = None;
    let mut kind_with_into = change_kind(16, CategoryKind::Transfer);
    kind_with_into.into = Some(CategoryId(1));
    for (invalid, request) in [
        ("a create without a kind", without_kind),
        ("a create naming a category", create_naming_a_category),
        ("a rename without its category", rename_without_category),
        ("a rename without a name", rename_without_name),
        ("a rename with a kind", rename_with_kind),
        ("a merge without its target", merge_without_into),
        ("a merge with a name", merge_with_name),
        ("a merge of a category into itself", merge(1, 1)),
        ("a change of kind without a kind", kind_without_kind),
        ("a change of kind with a target", kind_with_into),
    ] {
        let answer = edit_categories(&database, caller.clone(), request, now()).await;
        assert!(
            matches!(answer, Err(OpError::InvalidRequest)),
            "{invalid}: {answer:?}"
        );
    }
    drop(database);
    assert!(testing::category_requests(&path).is_empty());
}

#[tokio::test]
async fn a_rename_merge_or_change_of_kind_is_held_for_a_full_key_only_and_refused_to_every_other_caller()
 {
    let (_dir, path, database, full) = setup().await;
    let sorter = agent(&database, "sorter", KeyKind::Sorter).await;
    let reader = agent(&database, "reader", KeyKind::ReadOnly).await;
    for (request, held) in changes() {
        for caller in [sorter.clone(), reader.clone(), Caller::Owner] {
            let refused = edit_categories(&database, caller, request.clone(), now()).await;
            assert!(matches!(refused, Err(OpError::NotAllowed)), "{refused:?}");
        }
        let answer = edit_categories(&database, full.clone(), request, now())
            .await
            .unwrap();
        assert_eq!(answer.change, held);
        assert_eq!(answer.state, RequestState::Waiting);
        assert!(answer.batch.is_some());
    }
    drop(database);
    assert_eq!(testing::category_requests(&path).len(), 3);
    assert_eq!(testing::batches(&path).len(), 6);
}

/// ADR-0025 decisions 14 and 15: a preview answers in the same form and holds nothing, and a request sent again names the waiting one and changes nothing.
#[tokio::test]
async fn each_change_previewed_then_sent_twice_is_held_once_and_names_the_waiting_one() {
    let (_dir, path, database, caller) = setup().await;
    for (request, _) in changes() {
        let preview = EditCategoriesRequest {
            preview: true,
            ..request.clone()
        };
        let previewed = edit_categories(&database, caller.clone(), preview.clone(), now())
            .await
            .unwrap();
        let saved = edit_categories(&database, caller.clone(), request.clone(), now())
            .await
            .unwrap();
        assert_eq!(
            previewed,
            HeldRequest {
                batch: None,
                preview: true,
                ..saved.clone()
            }
        );
        for again in [request, preview] {
            match edit_categories(&database, caller.clone(), again, now()).await {
                Err(OpError::CategoryRequestWaiting { id }) => assert_eq!(id, saved.id),
                other => panic!("{other:?}"),
            }
        }
    }
    drop(database);
    assert_eq!(testing::category_requests(&path).len(), 3);
    assert_eq!(testing::batches(&path).len(), 4);
}

#[tokio::test]
async fn a_rename_s_name_is_cleaned_and_an_empty_one_is_refused() {
    let (_dir, path, database, caller) = setup().await;
    let held = edit_categories(
        &database,
        caller.clone(),
        rename(1, " Fo\u{200B}od\n"),
        now(),
    )
    .await
    .unwrap();
    assert_eq!(
        held.change,
        CategoryChange::Rename {
            category: CategoryId(1),
            name: "Food".to_owned()
        }
    );
    let refused = edit_categories(&database, caller, rename(2, "\u{200B}"), now()).await;
    assert!(
        matches!(refused, Err(OpError::CategoryNameInvalid)),
        "{refused:?}"
    );
    drop(database);
    assert_eq!(testing::category_requests(&path).len(), 1);
}

#[tokio::test]
async fn the_answer_states_the_change_with_its_own_fields() {
    let (_dir, _path, database, caller) = setup().await;
    let mut answers = Vec::new();
    for request in [
        create("Coffee", false),
        rename(1, "Food"),
        merge(2, 1),
        change_kind(16, CategoryKind::Transfer),
    ] {
        let held = edit_categories(&database, caller.clone(), request, now())
            .await
            .unwrap();
        answers.push(serde_json::to_value(held).unwrap());
    }
    assert_eq!(
        answers,
        [
            serde_json::json!({"id": 1, "change": "create", "name": "Coffee", "kind": "spending", "state": "waiting", "batch": 2, "preview": false}),
            serde_json::json!({"id": 2, "change": "rename", "category": 1, "name": "Food", "state": "waiting", "batch": 3, "preview": false}),
            serde_json::json!({"id": 3, "change": "merge", "category": 2, "into": 1, "state": "waiting", "batch": 4, "preview": false}),
            serde_json::json!({"id": 4, "change": "change_kind", "category": 16, "kind": "transfer", "state": "waiting", "batch": 5, "preview": false}),
        ]
    );
}

#[tokio::test]
async fn a_merge_of_categories_of_different_kinds_and_a_change_to_the_same_kind_are_refused() {
    let (_dir, path, database, caller) = setup().await;
    let refused = edit_categories(&database, caller.clone(), merge(1, 17), now()).await;
    assert!(
        matches!(
            refused,
            Err(OpError::CategoryKindsDiffer {
                category: CategoryId(1),
                into: CategoryId(17)
            })
        ),
        "{refused:?}"
    );
    let refused = edit_categories(
        &database,
        caller,
        change_kind(17, CategoryKind::Income),
        now(),
    )
    .await;
    assert!(
        matches!(
            refused,
            Err(OpError::CategoryKindUnchanged {
                category: CategoryId(17)
            })
        ),
        "{refused:?}"
    );
    drop(database);
    assert!(testing::category_requests(&path).is_empty());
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
