use super::{WorkQueueRequest, work_queue};
use crate::ops::{Agent, Caller, CreateKeyRequest, OpError, PAGE, create_key};
use crate::storage::{
    self, AccountId, DATABASE_FILE, Database, KeyKind, Opened, TransactionId, testing,
};
use std::path::PathBuf;

fn now() -> jiff::Timestamp {
    jiff::Timestamp::from_millisecond(1_765_000_000_000).unwrap()
}

struct Engine {
    _dir: tempfile::TempDir,
    path: PathBuf,
    database: Database,
    account: AccountId,
}

fn engine() -> Engine {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(DATABASE_FILE);
    let Opened::Ready(database) = storage::open(&path).unwrap() else {
        panic!("a new database is never newer");
    };
    let connection = testing::add_connection(&path, "item-1", "token");
    let account = testing::add_account(&path, connection, "account-1");
    Engine {
        _dir: dir,
        path,
        database,
        account,
    }
}

impl Engine {
    fn add(&self, date: &str, description: &str, state: &str) -> TransactionId {
        testing::add_transaction(&self.path, self.account, date, description, state)
    }

    async fn agent(&self, kind: KeyKind) -> Caller {
        let request = CreateKeyRequest {
            name: format!("{kind:?}").to_lowercase(),
            kind,
        };
        let key = create_key(&self.database, Caller::Owner, request, now())
            .await
            .unwrap();
        Caller::Agent(Agent {
            id: key.id,
            name: key.name,
            kind,
        })
    }
}

fn from(cursor: Option<TransactionId>) -> WorkQueueRequest {
    WorkQueueRequest { cursor }
}

#[tokio::test]
async fn the_queue_lists_live_transactions_with_no_category_pending_or_posted_in_date_order() {
    let engine = engine();
    let later = engine.add("2026-12-03", "LATER", "posted");
    let pending = engine.add("2026-12-01", "PENDING", "pending");
    let classified = engine.add("2026-11-30", "CLASSIFIED", "posted");
    let coffee = testing::add_spending_category(&engine.path, "Test coffee");
    testing::classify(&engine.path, classified, coffee);
    let duplicate = engine.add("2026-11-29", "DUPLICATE", "posted");
    testing::mark_duplicate(&engine.path, duplicate, later);
    let unreported = engine.add("2026-11-28", "UNREPORTED", "posted");
    testing::end_links(&engine.path, unreported);
    let earlier = engine.add("2026-12-01", "SAME DAY, LATER ID", "posted");

    let caller = engine.agent(KeyKind::Sorter).await;
    let queue = work_queue(&engine.database, caller, from(None))
        .await
        .unwrap();
    let ids: Vec<TransactionId> = queue.transactions.iter().map(|t| t.id).collect();
    assert_eq!(
        ids,
        [pending, earlier, later],
        "a transaction no live source reports is not listed"
    );
    assert_eq!(queue.total, 3);
    assert_eq!(queue.cursor, None);
}

#[tokio::test]
async fn an_item_carries_its_facts_and_its_bank_text_only_in_bank_text_cleaned_and_cut() {
    let engine = engine();
    let description = format!("CAF\u{e9}\u{200b} {}", "X".repeat(300));
    engine.add("2026-12-01", &description, "pending");
    let caller = engine.agent(KeyKind::ReadOnly).await;
    let queue = work_queue(&engine.database, caller, from(None))
        .await
        .unwrap();
    let item = serde_json::to_value(&queue.transactions[0]).unwrap();
    let bank_text = item["bank_text"].as_str().unwrap();
    assert!(bank_text.starts_with("CAF\u{e9} XXX"), "{bank_text}");
    assert_eq!(bank_text.chars().count(), 200);
    let mut fields: Vec<&str> = item
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    fields.sort_unstable();
    assert_eq!(
        fields,
        [
            "account",
            "amount",
            "bank_text",
            "id",
            "posted_date",
            "state"
        ]
    );
    assert_eq!(item["amount"], 1234);
    assert_eq!(item["posted_date"], "2026-12-01");
    assert_eq!(item["state"], "pending");
    assert_eq!(
        testing::transactions(&engine.path)[0].description,
        description,
        "the stored text is unchanged"
    );
}

#[tokio::test]
async fn the_queue_is_listed_50_a_page_with_a_cursor_and_a_total() {
    let engine = engine();
    let mut added = Vec::new();
    for n in 0..60 {
        added.push(engine.add(&format!("2026-10-{:02}", n % 28 + 1), "SHOP", "posted"));
    }
    let caller = engine.agent(KeyKind::Full).await;
    let first = work_queue(&engine.database, caller.clone(), from(None))
        .await
        .unwrap();
    assert_eq!(first.transactions.len(), PAGE);
    assert_eq!(first.total, 60);
    let second = work_queue(&engine.database, caller, from(first.cursor))
        .await
        .unwrap();
    assert_eq!(second.transactions.len(), 10);
    assert_eq!(second.cursor, None);
    let mut listed: Vec<TransactionId> = first
        .transactions
        .iter()
        .chain(&second.transactions)
        .map(|t| t.id)
        .collect();
    let in_order = listed.windows(2).all(|pair| {
        let date = |id: TransactionId| added.iter().position(|a| *a == id).unwrap() % 28;
        (date(pair[0]), pair[0]) < (date(pair[1]), pair[1])
    });
    assert!(in_order, "{listed:?}");
    listed.sort_unstable();
    assert_eq!(listed, added);
}

#[tokio::test]
async fn the_owner_is_refused_the_agent_operation() {
    let engine = engine();
    let refused = work_queue(&engine.database, Caller::Owner, from(None)).await;
    assert!(matches!(refused, Err(OpError::NotAllowed)), "{refused:?}");
}

#[test]
fn the_request_takes_only_a_cursor() {
    assert!(serde_json::from_str::<WorkQueueRequest>("{}").is_ok());
    let request: WorkQueueRequest = serde_json::from_str(r#"{"cursor": 7}"#).unwrap();
    assert_eq!(request.cursor, Some(TransactionId(7)));
    assert!(serde_json::from_str::<WorkQueueRequest>(r#"{"all": true}"#).is_err());
}
