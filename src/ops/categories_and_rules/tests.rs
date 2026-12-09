use super::{CategoriesRequest, categories_and_rules};
use crate::ops::{Agent, Caller, CreateKeyRequest, OpError, PAGE, create_key};
use crate::storage::{
    self, Category, CategoryId, CategoryKind, DATABASE_FILE, Database, KeyKind, Opened, testing,
};
use std::path::PathBuf;

/// How many categories the starter set holds.
const STARTER: u64 = 22;

fn now() -> jiff::Timestamp {
    jiff::Timestamp::from_millisecond(1_765_000_000_000).unwrap()
}

fn database() -> (tempfile::TempDir, PathBuf, Database) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(DATABASE_FILE);
    let Opened::Ready(database) = storage::open(&path).unwrap() else {
        panic!("a new database is never newer");
    };
    (dir, path, database)
}

async fn sorter(database: &Database) -> Caller {
    let request = CreateKeyRequest {
        name: "sorter".to_owned(),
        kind: KeyKind::Sorter,
    };
    let key = create_key(database, Caller::Owner, request, now())
        .await
        .unwrap();
    Caller::Agent(Agent {
        id: key.id,
        name: key.name,
        kind: KeyKind::Sorter,
    })
}

fn from(cursor: Option<CategoryId>) -> CategoriesRequest {
    CategoriesRequest { cursor }
}

#[tokio::test]
async fn the_starter_set_is_listed_with_its_kinds_covering_all_three() {
    let (_dir, _path, database) = database();
    let caller = sorter(&database).await;
    let listed = categories_and_rules(&database, caller, CategoriesRequest::default())
        .await
        .unwrap();
    assert_eq!(listed.total, STARTER);
    assert_eq!(listed.cursor, None);
    assert_eq!(
        u64::try_from(listed.categories.len()).unwrap(),
        STARTER,
        "{listed:?}"
    );
    assert_eq!(
        listed.categories[0],
        Category {
            id: CategoryId(1),
            name: "Groceries".to_owned(),
            kind: CategoryKind::Spending,
        }
    );
    for kind in [
        CategoryKind::Spending,
        CategoryKind::Income,
        CategoryKind::Transfer,
    ] {
        assert!(
            listed
                .categories
                .iter()
                .any(|category| category.kind == kind),
            "no {kind:?} category"
        );
    }
}

#[tokio::test]
async fn categories_are_listed_50_a_page_with_a_cursor_and_a_total() {
    let (_dir, path, database) = database();
    let caller = sorter(&database).await;
    for n in 0..60 {
        testing::add_category(&path, &format!("Extra {n}"), "income");
    }
    let total = STARTER + 60;
    let first = categories_and_rules(&database, caller.clone(), from(None))
        .await
        .unwrap();
    assert_eq!(first.categories.len(), PAGE);
    assert_eq!(first.total, total);
    assert_eq!(first.categories[0].id, CategoryId(1));
    assert_eq!(first.categories[PAGE - 1].id, CategoryId(50));
    assert_eq!(first.cursor, Some(CategoryId(51)));
    let second = categories_and_rules(&database, caller, from(first.cursor))
        .await
        .unwrap();
    let ids: Vec<i64> = second.categories.iter().map(|c| c.id.0).collect();
    assert_eq!(ids, (51..=82).collect::<Vec<i64>>());
    assert_eq!(second.cursor, None);
    assert_eq!(second.total, total);
}

#[tokio::test]
async fn a_merged_category_is_kept_but_neither_listed_nor_counted() {
    let (_dir, path, database) = database();
    let caller = sorter(&database).await;
    testing::merge_category(&path, 2, 1);
    let listed = categories_and_rules(&database, caller, from(None))
        .await
        .unwrap();
    assert_eq!(listed.total, STARTER - 1);
    assert!(listed.categories.iter().all(|c| c.id != CategoryId(2)));
    assert_eq!(u64::try_from(listed.categories.len()).unwrap(), STARTER - 1);
    assert_eq!(testing::categories(&path).len(), 22, "the row is kept");
}

#[tokio::test]
async fn the_owner_is_refused_the_agent_operation() {
    let (_dir, _path, database) = database();
    let refused = categories_and_rules(&database, Caller::Owner, from(None)).await;
    assert!(matches!(refused, Err(OpError::NotAllowed)), "{refused:?}");
}

#[test]
fn the_request_takes_only_a_cursor() {
    assert!(serde_json::from_str::<CategoriesRequest>("{}").is_ok());
    let request: CategoriesRequest = serde_json::from_str(r#"{"cursor": 7}"#).unwrap();
    assert_eq!(request.cursor, Some(CategoryId(7)));
    assert!(serde_json::from_str::<CategoriesRequest>(r#"{"name": "Tea"}"#).is_err());
}
