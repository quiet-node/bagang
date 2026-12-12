use super::{HistoryRequest, history, parse_cursor, parse_time};
use crate::ops::{
    Agent, Caller, Change, CreateKeyRequest, EditCategoriesRequest, OpError, PAGE, create_key,
    edit_categories,
};
use crate::storage::{
    self, CategoryKind, DATABASE_FILE, Database, EntryId, KeyKind, Opened, Place,
};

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
    request_at(database, caller, name, now()).await;
}

async fn request_at(database: &Database, caller: &Caller, name: String, at: jiff::Timestamp) {
    let request = EditCategoriesRequest {
        change: Change::Create,
        category: None,
        into: None,
        name: Some(name),
        kind: Some(CategoryKind::Spending),
        preview: false,
    };
    edit_categories(database, caller.clone(), request, at)
        .await
        .unwrap();
}

fn later(seconds: i64) -> jiff::Timestamp {
    now() + jiff::SignedDuration::from_secs(seconds)
}

fn ids(page: &super::History) -> Vec<i64> {
    page.entries
        .iter()
        .map(|entry| entry.id.unwrap().0)
        .collect()
}

fn between(from: Option<jiff::Timestamp>, to: Option<jiff::Timestamp>) -> HistoryRequest {
    HistoryRequest {
        from,
        to,
        ..HistoryRequest::default()
    }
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
    assert_eq!(first.entries[0].id, Some(EntryId(53)));
    assert_eq!(first.cursor, Some(Place::Entry(EntryId(3))));
    let request = HistoryRequest {
        cursor: first.cursor,
        ..HistoryRequest::default()
    };
    let second = history(&database, claude, request).await.unwrap();
    assert_eq!(
        second
            .entries
            .iter()
            .map(|e| e.id.unwrap().0)
            .collect::<Vec<_>>(),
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
        ..HistoryRequest::default()
    };
    let page = history(&database, reader, request).await.unwrap();
    assert_eq!(page.total, 1);
    assert_eq!(page.entries[0].agent.as_deref(), Some("codex"));
    assert_eq!(page.entries[0].new.as_ref().unwrap()["name"], "Tea");
}

#[test]
fn a_cursor_names_an_entry_or_a_batch_and_anything_else_is_refused_without_repeating_it() {
    assert_eq!(
        parse_cursor(r#"{"entry":12}"#),
        Ok(Place::Entry(EntryId(12)))
    );
    assert_eq!(
        parse_cursor(r#"{"batch":7}"#),
        Ok(Place::Batch(storage::BatchId(7)))
    );
    for refused in [
        "4096",
        r#"{"row":1}"#,
        r#"{"entry":1,"batch":2}"#,
        "ZEBRA-CURSOR",
    ] {
        let error = parse_cursor(refused).unwrap_err();
        assert!(!error.contains(refused), "{refused}: {error}");
    }
    assert_eq!(
        serde_json::to_string(&Place::Batch(storage::BatchId(7))).unwrap(),
        r#"{"batch":7}"#
    );
}

#[test]
fn the_request_refuses_an_unknown_field() {
    assert!(serde_json::from_str::<HistoryRequest>("{}").is_ok());
    assert!(
        serde_json::from_str::<HistoryRequest>(r#"{"agent":"a","cursor":{"entry":4}}"#).is_ok()
    );
    assert!(serde_json::from_str::<HistoryRequest>(r#"{"since":1}"#).is_err());
}

#[tokio::test]
async fn history_pages_a_time_range_with_a_cursor_and_a_total() {
    let (_dir, database) = database();
    let claude = key(&database, "claude", KeyKind::Full).await;
    for n in 0..PAGE + 5 {
        request_at(&database, &claude, format!("In {n}"), later(3_600)).await;
        request_at(&database, &claude, format!("Out {n}"), later(3 * 3_600)).await;
    }
    let range = || between(Some(later(3_600)), Some(later(2 * 3_600)));
    let first = history(&database, claude.clone(), range()).await.unwrap();
    assert_eq!(first.entries.len(), PAGE);
    assert_eq!(first.total, 55);
    assert_eq!(first.entries[0].id, Some(EntryId(110)));
    assert_eq!(first.entries[PAGE - 1].id, Some(EntryId(12)));
    assert!(ids(&first).iter().all(|id| id % 2 == 0), "{first:?}");
    assert_eq!(first.cursor, Some(Place::Entry(EntryId(10))));
    let request = HistoryRequest {
        cursor: first.cursor,
        ..range()
    };
    let second = history(&database, claude, request).await.unwrap();
    assert_eq!(ids(&second), [10, 8, 6, 4, 2]);
    assert_eq!(second.cursor, None);
    assert_eq!(second.total, 55);
}

#[tokio::test]
async fn a_time_range_includes_an_entry_made_at_from_and_excludes_one_made_at_to() {
    let (_dir, database) = database();
    let reader = key(&database, "reader", KeyKind::ReadOnly).await;
    let claude = key(&database, "claude", KeyKind::Full).await;
    request_at(&database, &claude, "At ten".to_owned(), later(10)).await;
    request_at(&database, &claude, "At twenty".to_owned(), later(20)).await;
    let read = |json: &'static str| {
        let request: HistoryRequest = serde_json::from_str(json).unwrap();
        let (database, reader) = (&database, reader.clone());
        async move { history(database, reader, request).await.unwrap() }
    };
    let page = read(r#"{"from": "2025-12-06T05:46:50Z", "to": "2025-12-06T05:47:00Z"}"#).await;
    assert_eq!((ids(&page), page.total), (vec![3], 1));
    assert_eq!(page.entries[0].new.as_ref().unwrap()["name"], "At ten");
    let page = read(r#"{"from": "2025-12-06T05:46:50.001Z"}"#).await;
    assert_eq!((ids(&page), page.total), (vec![4], 1));
    let page = read(r#"{"to": "2025-12-06T05:46:50Z"}"#).await;
    assert_eq!((ids(&page), page.total), (vec![2, 1], 2));
    let page = read(r#"{"to": "2025-12-06T05:46:50.001Z"}"#).await;
    assert_eq!((ids(&page), page.total), (vec![3, 2, 1], 3));
    let page = read(r#"{"from": "2025-12-06T05:46:40Z", "agent": "claude"}"#).await;
    assert_eq!((ids(&page), page.total), (vec![4, 3], 2));
}

#[tokio::test]
async fn an_empty_or_inverted_range_lists_nothing_and_is_not_refused() {
    let (_dir, database) = database();
    let claude = key(&database, "claude", KeyKind::Full).await;
    request_at(&database, &claude, "At ten".to_owned(), later(10)).await;
    for range in [
        between(Some(later(10)), Some(later(10))),
        between(Some(later(20)), Some(later(0))),
    ] {
        let page = history(&database, claude.clone(), range).await.unwrap();
        assert!(page.entries.is_empty(), "{page:?}");
        assert_eq!(page.cursor, None);
        assert_eq!(page.total, 0);
    }
}

#[tokio::test]
async fn a_sorter_key_and_the_owner_are_refused_with_a_time_range() {
    let (_dir, database) = database();
    let sorter = key(&database, "sorter", KeyKind::Sorter).await;
    let reader = key(&database, "reader", KeyKind::ReadOnly).await;
    let claude = key(&database, "claude", KeyKind::Full).await;
    let range = || between(Some(now()), Some(later(60)));
    for caller in [sorter, Caller::Owner] {
        let refused = history(&database, caller, range()).await;
        assert!(matches!(refused, Err(OpError::NotAllowed)), "{refused:?}");
    }
    for caller in [reader, claude] {
        let page = history(&database, caller, range()).await.unwrap();
        assert_eq!(page.total, 3, "the three keys' creation");
    }
}

#[test]
fn a_filter_time_is_utc_to_the_millisecond_as_history_shows_at() {
    for (text, millisecond) in [
        ("2026-03-01T00:00:00Z", 1_772_323_200_000),
        ("2026-03-01T00:00:00.5Z", 1_772_323_200_500),
        ("2026-03-01T00:00:00.12Z", 1_772_323_200_120),
        ("2026-03-01T00:00:00.123Z", 1_772_323_200_123),
        ("2026-03-01T00:00:00.000Z", 1_772_323_200_000),
        ("1969-12-31T23:59:59.999Z", -1),
    ] {
        let parsed = parse_time(text).unwrap();
        assert_eq!(parsed.as_millisecond(), millisecond, "{text}");
        let json = format!(r#"{{"from": "{text}", "to": "{text}"}}"#);
        let request: HistoryRequest = serde_json::from_str(&json).unwrap();
        assert_eq!((request.from, request.to), (Some(parsed), Some(parsed)));
    }
    for refused in [
        "2026-03-01",
        "2026-03-01T00:00:00",
        "2026-03-01T00:00:00+00:00",
        "2026-03-01T00:00:00+07:00",
        "2026-03-01T00:00:00-05:00",
        "2026-03-01T00:00:00z",
        "2026-03-01t00:00:00Z",
        "2026-03-01 00:00:00Z",
        "2026-03-01T00:00Z",
        "2026-03-01T00Z",
        "2026-03-01T00:00:00Z[UTC]",
        "2026-03-01T00:00:00.1234Z",
        "2026-03-01T00:00:00.Z",
        "2026-03-01T00:00:00,5Z",
        "20260301T000000Z",
        "2026-3-01T00:00:00Z",
        "2026-02-30T00:00:00Z",
        "2026-13-01T00:00:00Z",
        "2026-03-01T24:00:00Z",
        "2026-03-01T00:60:00Z",
        "2026-03-01T23:59:60Z",
        "9999-12-31T23:59:59Z",
        "+002026-03-01T00:00:00Z",
        " 2026-03-01T00:00:00Z",
        "2026-03-01T00:00:00Z ",
        "2026-03-01T00:00:00.12３Z",
        "",
        "yesterday",
    ] {
        assert!(parse_time(refused).is_err(), "{refused}");
        let json = serde_json::json!({ "from": refused }).to_string();
        assert!(
            serde_json::from_str::<HistoryRequest>(&json).is_err(),
            "{refused}"
        );
    }
    for refused in [r#"{"from": 1765000000000}"#, r#"{"to": true}"#] {
        assert!(
            serde_json::from_str::<HistoryRequest>(refused).is_err(),
            "{refused}"
        );
    }
}

#[test]
fn a_refused_time_is_never_repeated() {
    let refused = parse_time("ZEBRA-TIME").unwrap_err();
    assert!(!refused.contains("ZEBRA"), "{refused}");
    let error = serde_json::from_str::<HistoryRequest>(r#"{"to": "ZEBRA-TIME"}"#).unwrap_err();
    assert!(!error.to_string().contains("ZEBRA"), "{error}");
}

#[test]
fn a_time_range_reaches_the_engine_as_it_was_given() {
    for millisecond in [
        1_765_000_000_000,
        1_765_000_000_500,
        1_765_000_000_120,
        1_765_000_000_001,
        -1,
    ] {
        let at = jiff::Timestamp::from_millisecond(millisecond).unwrap();
        let sent = between(Some(at), Some(at));
        let json = serde_json::to_string(&sent).unwrap();
        let received: HistoryRequest = serde_json::from_str(&json).unwrap();
        assert_eq!((received.from, received.to), (Some(at), Some(at)), "{json}");
    }
    let empty = serde_json::to_string(&HistoryRequest::default()).unwrap();
    assert_eq!(empty, "{}");
}
