use super::{Overview, OverviewRequest, overview};
use crate::money::Cents;
use crate::ops::{Agent, Caller, OpError, PAGE};
use crate::storage::testing::{
    add_account, add_connection, add_spending_category, add_transaction, classify,
};
use crate::storage::{
    self, AccountId, CategoryId, CategorySpending, DATABASE_FILE, Database, KeyId, KeyKind, Line,
    Opened,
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
    account: AccountId,
}

fn setup() -> Setup {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(DATABASE_FILE);
    let Opened::Ready(database) = storage::open(&path).unwrap() else {
        panic!("a new database is never newer");
    };
    let connection = add_connection(&path, "item-1", "sentinel-access-token");
    let account = add_account(&path, connection, "checking");
    Setup {
        _dir: dir,
        path,
        database,
        account,
    }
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
