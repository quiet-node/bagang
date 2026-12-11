use super::{HistoryRequest, history};
use crate::ops::{
    Agent, Caller, Change, CreateKeyRequest, EditCategoriesRequest, PAGE, create_key,
    edit_categories,
};
use crate::storage::{self, CategoryKind, DATABASE_FILE, Database, EntryId, KeyKind, Opened};

fn now() -> jiff::Timestamp {
    jiff::Timestamp::from_millisecond(1_765_000_000_000).unwrap()
}

async fn key(database: &Database, name: &str, kind: KeyKind) -> Caller {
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

fn database() -> (tempfile::TempDir, Database) {
    let dir = tempfile::tempdir().unwrap();
    let Opened::Ready(database) = storage::open(&dir.path().join(DATABASE_FILE)).unwrap() else {
        panic!("a new database is never newer");
    };
    (dir, database)
}

async fn request(database: &Database, caller: &Caller, name: String) {
    let request = EditCategoriesRequest {
        change: Change::Create,
        category: None,
        into: None,
        name: Some(name),
        kind: Some(CategoryKind::Spending),
        preview: false,
    };
    edit_categories(database, caller.clone(), request, now())
        .await
        .unwrap();
}

#[tokio::test]
async fn history_pages_50_entries_with_a_cursor_and_a_total() {
    let (_dir, database) = database();
    let claude = key(&database, "claude", KeyKind::Full).await;
    for n in 0..PAGE + 2 {
        request(&database, &claude, format!("Category {n}")).await;
    }
    let first = history(&database, claude.clone(), HistoryRequest::default())
        .await
        .unwrap();
    assert_eq!(first.entries.len(), PAGE);
    assert_eq!(first.total, 53);
    assert_eq!(first.entries[0].id, EntryId(53));
    assert_eq!(first.cursor, Some(EntryId(3)));
    let request = HistoryRequest {
        agent: None,
        cursor: first.cursor,
    };
    let second = history(&database, claude, request).await.unwrap();
    assert_eq!(
        second.entries.iter().map(|e| e.id.0).collect::<Vec<_>>(),
        [3, 2, 1]
    );
    assert_eq!(second.cursor, None);
    assert_eq!(second.total, 53);
}

#[tokio::test]
async fn history_filtered_by_agent_lists_only_that_key_s_batches() {
    let (_dir, database) = database();
    let claude = key(&database, "claude", KeyKind::Full).await;
    let codex = key(&database, "codex", KeyKind::Full).await;
    let reader = key(&database, "reader", KeyKind::ReadOnly).await;
    request(&database, &claude, "Coffee".to_owned()).await;
    request(&database, &codex, "Tea".to_owned()).await;
    let request = HistoryRequest {
        agent: Some("codex".to_owned()),
        cursor: None,
    };
    let page = history(&database, reader, request).await.unwrap();
    assert_eq!(page.total, 1);
    assert_eq!(page.entries[0].agent.as_deref(), Some("codex"));
    assert_eq!(page.entries[0].new.as_ref().unwrap()["name"], "Tea");
}

#[test]
fn the_request_refuses_an_unknown_field() {
    assert!(serde_json::from_str::<HistoryRequest>("{}").is_ok());
    assert!(serde_json::from_str::<HistoryRequest>(r#"{"agent":"a","cursor":4}"#).is_ok());
    assert!(serde_json::from_str::<HistoryRequest>(r#"{"since":1}"#).is_err());
}
