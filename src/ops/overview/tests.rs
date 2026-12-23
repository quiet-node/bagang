use super::{Overview, OverviewRequest, overview};
use crate::bank_text::BankText;
use crate::money::Cents;
use crate::ops::{Agent, Caller, OpError, PAGE, SyncStatusRequest, accounts_and_sync_status};
use crate::plaid::{Changes, History, PlaidError, Skipped, Transaction};
use crate::secret::Secret;
use crate::storage::testing::{
    add_account, add_connection, add_spending_category, add_transaction, classify, connection,
};
use crate::storage::{
    self, AccountId, CategoryId, CategorySpending, ConnectionId, DATABASE_FILE, Database, KeyId,
    KeyKind, Line, NewSignIn, Opened, RepairEnd, SignInKind,
};
use std::path::PathBuf;

fn agent(kind: KeyKind) -> Caller {
    Caller::Agent(Agent {
        id: KeyId(1),
        name: "agent".to_owned(),
        kind,
    })
}

struct Setup {
    _dir: tempfile::TempDir,
    path: PathBuf,
    database: Database,
    /// The connection of the item `item-1`, whose history is not complete.
    bank: ConnectionId,
    account: AccountId,
}

fn setup() -> Setup {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(DATABASE_FILE);
    let Opened::Ready(database) = storage::open(&path).unwrap() else {
        panic!("a new database is never newer");
    };
    let bank = add_connection(&path, "item-1", "sentinel-access-token");
    let account = add_account(&path, bank, "checking");
    Setup {
        _dir: dir,
        path,
        database,
        bank,
        account,
    }
}

fn at(hours: i64) -> jiff::Timestamp {
    jiff::Timestamp::from_millisecond(1_765_000_000_000).unwrap()
        + jiff::SignedDuration::from_hours(hours)
}

/// A posted purchase of `cents` on 2026-03-02 in the account `checking`.
fn purchase(id: &str, cents: i64) -> Transaction {
    Transaction {
        transaction_id: id.to_owned(),
        account_id: "checking".to_owned(),
        amount: Cents::new(cents),
        date: "2026-03-02".parse().unwrap(),
        authorized_date: None,
        description: BankText::new("SENTINEL BANK TEXT".to_owned()),
        pending: false,
        pending_transaction_id: None,
    }
}

/// The notice for a load that still runs.
fn running(bank: ConnectionId) -> serde_json::Value {
    serde_json::json!({
        "connection": bank.0,
        "last_sync_failed": false,
        "warning": "This bank is still sending its history, so the totals can still be too low. Say so when you give them.",
    })
}

/// The notice for a load whose last sync failed.
fn failed(bank: ConnectionId) -> serde_json::Value {
    serde_json::json!({
        "connection": bank.0,
        "last_sync_failed": true,
        "warning": "This bank has not sent its whole history and its last sync failed, so the totals can be too low until a sync succeeds and the history is complete. Say so when you give them. Accounts and sync status shows the error.",
    })
}

fn march(cursor: Option<CategoryId>) -> OverviewRequest {
    OverviewRequest {
        from: "2026-03-01".parse().unwrap(),
        to: "2026-03-31".parse().unwrap(),
        cursor,
    }
}

fn line(total: i64, count: u64) -> Line {
    Line {
        total: Cents::new(total),
        count,
    }
}

impl Setup {
    /// Stores a counted transaction of 12.34 in `category`, or with none, posted on `date`.
    fn spend(&self, date: &str, category: Option<i64>) {
        let id = add_transaction(
            &self.path,
            self.account,
            date,
            "SENTINEL BANK TEXT",
            "posted",
        );
        if let Some(category) = category {
            classify(&self.path, id, category);
        }
    }

    /// Applies one successful sync of `bank`, stored for the item `item`, that adds `added` and reports `history`.
    async fn sync(
        &self,
        bank: ConnectionId,
        item: &str,
        added: Vec<Transaction>,
        history: History,
    ) {
        let from = connection(&self.path, bank).cursor;
        let changes = Changes {
            added,
            modified: Vec::new(),
            removed: Vec::new(),
            skipped: Skipped::default(),
            refused: Vec::new(),
            cursor: format!("{from}+"),
            history,
        };
        self.database
            .apply_changes(bank, item.to_owned(), from, changes, at(1))
            .await
            .unwrap()
            .unwrap();
    }

    /// Records a failed sync of `bank`.
    async fn fail(&self, bank: ConnectionId) {
        self.database
            .record_sync_error(bank, "SENTINEL SYNC ERROR".to_owned(), at(2))
            .await
            .unwrap()
            .unwrap();
    }

    async fn remove(&self, bank: ConnectionId) {
        self.database
            .remove_gone_connection(bank, at(3))
            .await
            .unwrap()
            .unwrap();
    }

    /// The overview of March 2026 as an agent receives it.
    async fn march(&self) -> serde_json::Value {
        let read = overview(&self.database, agent(KeyKind::ReadOnly), march(None))
            .await
            .unwrap();
        serde_json::to_value(&read).unwrap()
    }

    /// The overview's notice, after a check that sync status names the same connections as still importing, and as failed those that show an error.
    async fn still_loading(&self) -> serde_json::Value {
        let notice = self.march().await["still_loading"].clone();
        let status = accounts_and_sync_status(
            &self.database,
            agent(KeyKind::ReadOnly),
            SyncStatusRequest::default(),
            at(4),
        )
        .await
        .unwrap();
        let status = serde_json::to_value(&status).unwrap();
        let importing: Vec<serde_json::Value> = status["accounts"]
            .as_array()
            .unwrap()
            .iter()
            .map(|account| &account["connection"])
            .filter(|connection| connection["initial_import_running"] == true)
            .map(|connection| serde_json::json!([connection["id"], !connection["error"].is_null()]))
            .collect();
        let noticed: Vec<serde_json::Value> = notice
            .as_array()
            .unwrap_or_else(|| panic!("no notice field: {notice}"))
            .iter()
            .map(|bank| serde_json::json!([bank["connection"], bank["last_sync_failed"]]))
            .collect();
        assert_eq!(noticed, importing);
        notice
    }
}

#[tokio::test]
async fn a_read_only_or_full_key_reads_the_overview_and_a_sorter_key_or_the_owner_is_refused() {
    let setup = setup();
    setup.spend("2026-03-02", Some(1));
    for kind in [KeyKind::ReadOnly, KeyKind::Full] {
        let read = overview(&setup.database, agent(kind), march(None))
            .await
            .unwrap();
        assert_eq!(read.spending.len(), 1, "{kind:?}");
    }
    for caller in [agent(KeyKind::Sorter), Caller::Owner] {
        assert!(matches!(
            overview(&setup.database, caller, march(None)).await,
            Err(OpError::NotAllowed)
        ));
    }
}

#[tokio::test]
async fn the_answer_holds_every_line_and_no_bank_text() {
    let setup = setup();
    setup.spend("2026-03-02", Some(1));
    setup.spend("2026-03-03", Some(17));
    setup.spend("2026-03-04", Some(20));
    setup.spend("2026-03-05", None);
    add_transaction(
        &setup.path,
        setup.account,
        "2026-03-06",
        "SENTINEL BANK TEXT",
        "pending",
    );
    let read = overview(&setup.database, agent(KeyKind::ReadOnly), march(None))
        .await
        .unwrap();
    let json = serde_json::to_value(&read).unwrap();
    assert_eq!(
        json,
        serde_json::json!({
            "spending": [{"category": 1, "name": "Groceries", "total": 1234}],
            "cursor": null,
            "total": 1,
            "income": 1234,
            "transfers": {"total": 1234, "count": 1},
            "pending": {"total": 1234, "count": 1},
            "uncategorized": {"total": 1234, "count": 1},
            "still_loading": [running(setup.bank)],
        })
    );
    assert!(!json.to_string().contains("SENTINEL"));
}

#[tokio::test]
async fn spending_is_listed_50_categories_a_page_with_a_cursor_and_the_same_lines_on_each_page() {
    let setup = setup();
    let mut made = Vec::new();
    for at in 0..PAGE + 10 {
        let category = add_spending_category(&setup.path, &format!("Category {at}"));
        setup.spend("2026-03-10", Some(category));
        made.push(category);
    }
    setup.spend("2026-03-11", None);
    let first = overview(&setup.database, agent(KeyKind::Full), march(None))
        .await
        .unwrap();
    assert_eq!(first.spending.len(), PAGE);
    assert_eq!(first.total, (PAGE + 10) as u64);
    assert_eq!(first.cursor, Some(CategoryId(made[PAGE])));
    let second = overview(&setup.database, agent(KeyKind::Full), march(first.cursor))
        .await
        .unwrap();
    let ids: Vec<i64> = first
        .spending
        .iter()
        .chain(&second.spending)
        .map(|line| line.category.0)
        .collect();
    assert_eq!(ids, made);
    assert_eq!(
        second,
        Overview {
            spending: second.spending.clone(),
            cursor: None,
            total: (PAGE + 10) as u64,
            income: Cents::ZERO,
            transfers: line(0, 0),
            pending: line(0, 0),
            uncategorized: line(1234, 1),
            still_loading: first.still_loading.clone(),
        }
    );
    assert_eq!(
        second.spending[0],
        CategorySpending {
            category: CategoryId(made[PAGE]),
            name: format!("Category {PAGE}"),
            total: Cents::new(1234),
        }
    );
}

#[tokio::test]
async fn the_notice_stands_from_the_connect_until_the_sync_that_completes_the_history() {
    let setup = setup();
    assert_eq!(
        setup.still_loading().await,
        serde_json::json!([running(setup.bank)]),
        "before the first sync"
    );
    setup
        .sync(
            setup.bank,
            "item-1",
            vec![purchase("t-1", 1100)],
            History::Loading,
        )
        .await;
    let partial = setup.march().await;
    assert_eq!(
        partial["uncategorized"],
        serde_json::json!({"total": 1100, "count": 1})
    );
    assert_eq!(
        setup.still_loading().await,
        serde_json::json!([running(setup.bank)]),
        "after a sync that leaves the history incomplete"
    );
    setup
        .sync(
            setup.bank,
            "item-1",
            vec![purchase("t-2", 600)],
            History::Complete,
        )
        .await;
    let complete = setup.march().await;
    assert_eq!(
        complete["uncategorized"],
        serde_json::json!({"total": 1700, "count": 2})
    );
    assert_eq!(setup.still_loading().await, serde_json::json!([]));
}

#[tokio::test]
async fn a_connection_that_has_no_account_yet_is_in_the_notice() {
    let setup = setup();
    let new = add_connection(&setup.path, "item-2", "sentinel-access-token-2");
    assert_eq!(
        setup.march().await["still_loading"],
        serde_json::json!([running(setup.bank), running(new)])
    );
}

#[tokio::test]
async fn a_load_whose_last_sync_failed_is_told_apart_until_a_sync_succeeds() {
    let setup = setup();
    setup.fail(setup.bank).await;
    assert_eq!(
        setup.still_loading().await,
        serde_json::json!([failed(setup.bank)]),
        "the first sync failed"
    );
    assert!(!setup.march().await.to_string().contains("SENTINEL"));
    setup
        .sync(setup.bank, "item-1", Vec::new(), History::Loading)
        .await;
    assert_eq!(
        setup.still_loading().await,
        serde_json::json!([running(setup.bank)])
    );
    setup.fail(setup.bank).await;
    assert_eq!(
        setup.still_loading().await,
        serde_json::json!([failed(setup.bank)]),
        "a later sync failed"
    );
    setup
        .sync(setup.bank, "item-1", Vec::new(), History::Complete)
        .await;
    assert_eq!(setup.still_loading().await, serde_json::json!([]));
}

#[tokio::test]
async fn a_load_stopped_by_an_expired_sign_in_runs_again_after_the_repair() {
    let setup = setup();
    setup
        .database
        .record_repair_needed(setup.bank, PlaidError::LoginRequired.to_string(), at(1))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        setup.still_loading().await,
        serde_json::json!([failed(setup.bank)])
    );
    let repair = NewSignIn {
        kind: SignInKind::Repair(setup.bank),
        link_token: Secret::new("sentinel-link-token".to_owned()),
        url: Secret::new("https://example.test/sign-in".to_owned()),
        expires_at: at(3),
        now: at(2),
    };
    let (session, _) = setup.database.start_sign_in(repair).await.unwrap().unwrap();
    let ended = setup
        .database
        .finish_repair(session.id, at(2))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(ended, RepairEnd::Finished);
    assert_eq!(
        setup.still_loading().await,
        serde_json::json!([running(setup.bank)])
    );
}

#[tokio::test]
async fn a_failed_sync_after_the_history_is_complete_gives_no_notice() {
    let setup = setup();
    setup
        .sync(setup.bank, "item-1", Vec::new(), History::Complete)
        .await;
    setup.fail(setup.bank).await;
    assert_eq!(setup.still_loading().await, serde_json::json!([]));
}

#[tokio::test]
async fn a_removed_connection_gives_no_notice_whether_its_load_ran_or_failed() {
    let setup = setup();
    let second = add_connection(&setup.path, "item-2", "sentinel-access-token-2");
    add_account(&setup.path, second, "savings");
    setup.fail(second).await;
    assert_eq!(
        setup.still_loading().await,
        serde_json::json!([running(setup.bank), failed(second)])
    );
    setup.remove(setup.bank).await;
    assert_eq!(
        setup.still_loading().await,
        serde_json::json!([failed(second)])
    );
    setup.remove(second).await;
    assert_eq!(setup.still_loading().await, serde_json::json!([]));
}

#[tokio::test]
async fn of_two_banks_only_the_one_still_loading_is_named() {
    let setup = setup();
    let second = add_connection(&setup.path, "item-2", "sentinel-access-token-2");
    add_account(&setup.path, second, "savings");
    setup
        .sync(setup.bank, "item-1", Vec::new(), History::Complete)
        .await;
    assert_eq!(
        setup.still_loading().await,
        serde_json::json!([running(second)])
    );
}

#[tokio::test]
async fn every_page_of_a_long_overview_carries_the_notice() {
    let setup = setup();
    for number in 0..=PAGE {
        let category = add_spending_category(&setup.path, &format!("Category {number}"));
        setup.spend("2026-03-10", Some(category));
    }
    let first = setup.march().await;
    let cursor = first["cursor"].as_i64().map(CategoryId);
    assert!(cursor.is_some(), "{first}");
    let second = overview(&setup.database, agent(KeyKind::ReadOnly), march(cursor))
        .await
        .unwrap();
    let second = serde_json::to_value(&second).unwrap();
    assert_eq!(second["spending"].as_array().unwrap().len(), 1);
    for page in [first, second] {
        assert_eq!(
            page["still_loading"],
            serde_json::json!([running(setup.bank)])
        );
    }
}

#[test]
fn a_request_names_both_days_of_the_period_as_yyyy_mm_dd() {
    let read = |value: serde_json::Value| serde_json::from_value::<OverviewRequest>(value);
    let request = read(serde_json::json!({"from": "2026-03-01", "to": "2026-03-31"})).unwrap();
    assert_eq!(
        (request.from, request.to, request.cursor),
        (
            "2026-03-01".parse().unwrap(),
            "2026-03-31".parse().unwrap(),
            None
        )
    );
    for refused in [
        serde_json::json!({"from": "2026-03-01"}),
        serde_json::json!({"to": "2026-03-31"}),
        serde_json::json!({"from": "20260301", "to": "2026-03-31"}),
        serde_json::json!({"from": "2026-03-01", "to": "2026-03-31T00:00:00"}),
        serde_json::json!({"from": "2026-03-01", "to": "2026-03-31", "account": 1}),
    ] {
        assert!(read(refused.clone()).is_err(), "{refused}");
    }
}
