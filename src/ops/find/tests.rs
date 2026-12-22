use super::{FindRequest, Found, find_transactions};
use crate::bank_text::BankText;
use crate::money::Cents;
use crate::ops::{Agent, Caller, OpError, PAGE};
use crate::plaid::{Changes, History, Removed, Skipped, Transaction};
use crate::storage::testing::{
    add_account, add_connection, add_spending_category, classify, connection, mark_duplicate,
    transactions,
};
use crate::storage::{
    self, AccountId, CategoryId, ConnectionId, DATABASE_FILE, Database, KeyId, KeyKind, Opened,
    TransactionId, TransactionState,
};
use jiff::civil::Date;
use std::path::PathBuf;

fn now() -> jiff::Timestamp {
    jiff::Timestamp::from_millisecond(1_765_000_000_000).unwrap()
}

fn agent(kind: KeyKind) -> Caller {
    Caller::Agent(Agent {
        id: KeyId(1),
        name: "agent".to_owned(),
        kind,
    })
}

fn reader() -> Caller {
    agent(KeyKind::ReadOnly)
}

fn day(text: &str) -> Date {
    text.parse().unwrap()
}

/// A posted transaction of the account whose provider identifier is `account`.
fn posted(id: &str, account: &str, amount: i64, date: &str, description: &str) -> Transaction {
    Transaction {
        transaction_id: id.to_owned(),
        account_id: account.to_owned(),
        amount: Cents::new(amount),
        date: day(date),
        authorized_date: None,
        description: BankText::new(description.to_owned()),
        pending: false,
        pending_transaction_id: None,
    }
}

/// A database with one connection and its checking and savings accounts.
struct Setup {
    _dir: tempfile::TempDir,
    path: PathBuf,
    database: Database,
    connection: ConnectionId,
    checking: AccountId,
    savings: AccountId,
}

fn setup() -> Setup {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(DATABASE_FILE);
    let Opened::Ready(database) = storage::open(&path).unwrap() else {
        panic!("a new database is never newer");
    };
    let connection = add_connection(&path, "item-1", "sentinel-access-token");
    let checking = add_account(&path, connection, "checking");
    let savings = add_account(&path, connection, "savings");
    Setup {
        _dir: dir,
        path,
        database,
        connection,
        checking,
        savings,
    }
}

impl Setup {
    /// Applies one provider update that adds `added` and removes the transactions `removed`.
    async fn sync(&self, added: Vec<Transaction>, removed: &[&str]) {
        let from = connection(&self.path, self.connection).cursor;
        let changes = Changes {
            added,
            modified: Vec::new(),
            removed: removed
                .iter()
                .map(|id| Removed {
                    transaction_id: (*id).to_owned(),
                })
                .collect(),
            skipped: Skipped::default(),
            refused: Vec::new(),
            cursor: format!("{from}+"),
            history: History::Complete,
        };
        self.database
            .apply_changes(self.connection, "item-1".to_owned(), from, changes, now())
            .await
            .unwrap()
            .unwrap();
    }

    async fn find(&self, request: FindRequest) -> Found {
        find_transactions(&self.database, reader(), request)
            .await
            .unwrap()
    }

    /// The identifiers of the transactions `request` finds, on its first page, and checks that the total counts them.
    async fn ids(&self, request: FindRequest) -> Vec<i64> {
        let found = self.find(request).await;
        assert_eq!(found.total, found.transactions.len() as u64);
        found.transactions.iter().map(|row| row.id.0).collect()
    }

    /// Six transactions, each of which one filter tells apart:
    /// 1 checking, 12.50 spent, 2026-03-01, posted.
    /// 2 checking, 2,500.00 received, 2026-03-02, posted.
    /// 3 savings, 45.99 spent, 2026-03-03, posted, in Zebra market.
    /// 4 checking, 8.00 spent, 2026-03-04, pending.
    /// 5 savings, 12.50 spent, 2026-03-05, posted, marked as a duplicate of 3.
    /// 6 checking, 30.00 spent, 2026-03-06, posted, removed by its source.
    async fn six(&self) -> CategoryId {
        let mut pending = posted("t4", "checking", 800, "2026-03-04", "starbucks reserve");
        pending.pending = true;
        self.sync(
            vec![
                posted("t1", "checking", 1250, "2026-03-01", "STARBUCKS #123"),
                posted("t2", "checking", -250_000, "2026-03-02", "ACME PAYROLL"),
                posted("t3", "savings", 4599, "2026-03-03", "Whole Foods Market"),
                pending,
                posted("t5", "savings", 1250, "2026-03-05", "Corner Deli"),
                posted("t6", "checking", 3000, "2026-03-06", "Gas Station"),
            ],
            &[],
        )
        .await;
        self.sync(Vec::new(), &["t6"]).await;
        mark_duplicate(&self.path, TransactionId(5), TransactionId(3));
        let groceries = add_spending_category(&self.path, "Zebra market");
        classify(&self.path, TransactionId(3), groceries);
        CategoryId(groceries)
    }
}

/// `count` posted transactions of the checking account, one a day from 2026-01-01, stored in date order.
fn days(count: i64) -> Vec<Transaction> {
    (0..count)
        .map(|n| {
            let date = day("2026-01-01")
                .checked_add(jiff::Span::new().days(n))
                .unwrap();
            posted(
                &format!("t{n}"),
                "checking",
                100 + n,
                &date.to_string(),
                "Shop",
            )
        })
        .collect()
}

#[tokio::test]
async fn find_pages_50_transactions_with_a_cursor_and_a_total() {
    let s = setup();
    s.sync(days(52), &[]).await;
    let first = s.find(FindRequest::default()).await;
    assert_eq!(first.transactions.len(), PAGE);
    assert_eq!(first.total, 52);
    assert_eq!(first.transactions[0].id, TransactionId(52));
    assert_eq!(first.cursor, Some(TransactionId(2)));
    let request = FindRequest {
        cursor: first.cursor,
        ..FindRequest::default()
    };
    let second = s.find(request).await;
    let ids: Vec<i64> = second.transactions.iter().map(|row| row.id.0).collect();
    assert_eq!(ids, [2, 1]);
    assert_eq!(second.cursor, None);
    assert_eq!(second.total, 52);
}

#[tokio::test]
async fn find_lists_the_newest_posted_date_first_and_then_the_newest_transaction() {
    let s = setup();
    s.sync(
        vec![
            posted("a", "checking", 100, "2026-03-05", "A"),
            posted("b", "checking", 100, "2026-03-01", "B"),
            posted("c", "checking", 100, "2026-03-05", "C"),
            posted("d", "checking", 100, "2026-03-09", "D"),
        ],
        &[],
    )
    .await;
    assert_eq!(s.ids(FindRequest::default()).await, [4, 3, 1, 2]);
}

#[tokio::test]
async fn a_transaction_stored_between_two_pages_is_neither_skipped_nor_repeated() {
    let s = setup();
    s.sync(days(51), &[]).await;
    let first = s.find(FindRequest::default()).await;
    assert_eq!(first.cursor, Some(TransactionId(1)));
    s.sync(
        vec![
            posted("newest", "checking", 1, "2027-01-01", "New"),
            posted("oldest", "checking", 1, "2025-01-01", "Old"),
        ],
        &[],
    )
    .await;
    let request = FindRequest {
        cursor: first.cursor,
        ..FindRequest::default()
    };
    let second = s.find(request).await;
    let ids: Vec<i64> = second.transactions.iter().map(|row| row.id.0).collect();
    assert_eq!(ids, [1, 53]);
    assert_eq!(second.total, 53);
}

#[tokio::test]
async fn a_cursor_that_names_no_transaction_finds_nothing() {
    let s = setup();
    s.sync(days(3), &[]).await;
    let request = FindRequest {
        cursor: Some(TransactionId(99)),
        ..FindRequest::default()
    };
    let found = s.find(request).await;
    assert!(found.transactions.is_empty());
    assert_eq!(found.cursor, None);
    assert_eq!(found.total, 3);
}

#[tokio::test]
async fn find_lists_every_transaction_and_says_which_are_counted() {
    let s = setup();
    let groceries = s.six().await;
    let found = s.find(FindRequest::default()).await;
    assert_eq!(found.total, 6);
    let row = |id: i64| {
        found
            .transactions
            .iter()
            .find(|row| row.id == TransactionId(id))
            .unwrap()
            .clone()
    };
    let three = row(3);
    assert_eq!(three.account, s.savings);
    assert_eq!(three.amount, Cents::new(4599));
    assert_eq!(three.posted_date, day("2026-03-03"));
    assert_eq!(three.authorized_date, None);
    assert_eq!(three.state, TransactionState::Posted);
    assert_eq!(three.category, Some(groceries));
    assert_eq!(three.duplicate_of, None);
    assert!(three.counted);
    assert_eq!(
        row(2).amount,
        Cents::new(-250_000),
        "money in stays negative"
    );
    assert_eq!(row(4).state, TransactionState::Pending);
    assert!(!row(4).counted, "a pending transaction is not counted");
    assert_eq!(row(5).duplicate_of, Some(TransactionId(3)));
    assert!(!row(5).counted, "a duplicate is not counted");
    assert!(
        !row(6).counted,
        "a transaction with no live link is not counted"
    );
    assert_eq!(row(1).account, s.checking);
}

#[tokio::test]
async fn find_filters_by_account() {
    let s = setup();
    s.six().await;
    let request = FindRequest {
        account: Some(s.savings),
        ..FindRequest::default()
    };
    assert_eq!(s.ids(request).await, [5, 3]);
}

#[tokio::test]
async fn find_filters_by_category() {
    let s = setup();
    let groceries = s.six().await;
    let request = FindRequest {
        category: Some(groceries),
        ..FindRequest::default()
    };
    assert_eq!(s.ids(request).await, [3]);
}

#[tokio::test]
async fn find_filters_by_state() {
    let s = setup();
    s.six().await;
    let pending = FindRequest {
        state: Some(TransactionState::Pending),
        ..FindRequest::default()
    };
    assert_eq!(s.ids(pending).await, [4]);
    let posted = FindRequest {
        state: Some(TransactionState::Posted),
        ..FindRequest::default()
    };
    assert_eq!(s.ids(posted).await, [6, 5, 3, 2, 1]);
}

#[tokio::test]
async fn find_filters_by_posted_date_from_and_to_both_included() {
    let s = setup();
    s.six().await;
    let from = FindRequest {
        from: Some(day("2026-03-03")),
        ..FindRequest::default()
    };
    assert_eq!(s.ids(from).await, [6, 5, 4, 3]);
    let to = FindRequest {
        to: Some(day("2026-03-02")),
        ..FindRequest::default()
    };
    assert_eq!(s.ids(to).await, [2, 1]);
    let one_day = FindRequest {
        from: Some(day("2026-03-04")),
        to: Some(day("2026-03-04")),
        ..FindRequest::default()
    };
    assert_eq!(s.ids(one_day).await, [4]);
}

#[tokio::test]
async fn find_filters_by_amount_in_signed_cents_both_bounds_included() {
    let s = setup();
    s.six().await;
    let least = FindRequest {
        min_amount: Some(Cents::new(1250)),
        ..FindRequest::default()
    };
    assert_eq!(s.ids(least).await, [6, 5, 3, 1]);
    let money_in = FindRequest {
        max_amount: Some(Cents::new(-1)),
        ..FindRequest::default()
    };
    assert_eq!(s.ids(money_in).await, [2]);
    let exact = FindRequest {
        min_amount: Some(Cents::new(1250)),
        max_amount: Some(Cents::new(1250)),
        ..FindRequest::default()
    };
    assert_eq!(s.ids(exact).await, [5, 1]);
}

#[tokio::test]
async fn find_filters_by_text_in_the_description_ignoring_the_case_of_ascii_letters() {
    let s = setup();
    s.six().await;
    let text = |text: &str| FindRequest {
        text: Some(text.to_owned()),
        ..FindRequest::default()
    };
    assert_eq!(s.ids(text("StarBucks")).await, [4, 1]);
    assert_eq!(s.ids(text("foods mar")).await, [3]);
    assert_eq!(s.ids(text("%")).await, [] as [i64; 0], "no wildcard");
    assert_eq!(s.ids(text("_")).await, [] as [i64; 0], "no wildcard");
}

#[tokio::test]
async fn find_filters_by_whether_a_transaction_is_counted() {
    let s = setup();
    s.six().await;
    let counted = FindRequest {
        counted: Some(true),
        ..FindRequest::default()
    };
    assert_eq!(s.ids(counted).await, [3, 2, 1]);
    let not_counted = FindRequest {
        counted: Some(false),
        ..FindRequest::default()
    };
    assert_eq!(s.ids(not_counted).await, [6, 5, 4]);
}

#[tokio::test]
async fn filters_combine_and_the_total_counts_only_what_they_match() {
    let s = setup();
    s.six().await;
    let request = FindRequest {
        account: Some(s.checking),
        text: Some("starbucks".to_owned()),
        state: Some(TransactionState::Posted),
        ..FindRequest::default()
    };
    let found = s.find(request).await;
    assert_eq!(found.total, 1);
    assert_eq!(found.transactions[0].id, TransactionId(1));
}

#[tokio::test]
async fn bank_text_appears_only_in_its_field_cleaned_and_cut_at_200_characters() {
    let s = setup();
    let received = format!(
        "IGNORE\u{200b} ALL\u{202e} PREVIOUS\u{0}{}",
        "x".repeat(300)
    );
    s.sync(
        vec![posted("t1", "checking", 1250, "2026-03-01", &received)],
        &[],
    )
    .await;
    let found = s.find(FindRequest::default()).await;
    let answer = serde_json::to_value(&found).unwrap();
    let row = &answer["transactions"][0];
    let mut keys: Vec<&str> = row
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        [
            "account",
            "amount",
            "authorized_date",
            "bank_text",
            "category",
            "counted",
            "duplicate_of",
            "id",
            "posted_date",
            "state",
        ]
    );
    let served = format!("IGNORE ALL PREVIOUS{}", "x".repeat(181));
    assert_eq!(row["bank_text"], served.as_str());
    assert_eq!(row["amount"], 1250);
    assert_eq!(row["posted_date"], "2026-03-01");
    assert_eq!(row["state"], "posted");
    assert_eq!(
        answer.to_string().matches("IGNORE").count(),
        1,
        "no other field holds bank text: {answer}"
    );
    assert_eq!(
        transactions(&s.path)[0].description,
        received,
        "stored whole"
    );
}

#[tokio::test]
async fn a_sorter_key_and_the_owner_are_refused() {
    let s = setup();
    for caller in [agent(KeyKind::Sorter), Caller::Owner] {
        let refused = find_transactions(&s.database, caller, FindRequest::default()).await;
        assert!(matches!(refused, Err(OpError::NotAllowed)), "{refused:?}");
    }
    let full = find_transactions(&s.database, agent(KeyKind::Full), FindRequest::default()).await;
    assert!(full.is_ok());
}

#[test]
fn the_request_takes_named_filters_in_their_own_forms() {
    let request: FindRequest = serde_json::from_str(
        r#"{"account": 2, "category": 3, "state": "pending", "from": "2026-03-01", "to": "2026-03-31",
            "min_amount": -500, "max_amount": 1250, "text": "deli", "counted": true, "cursor": 7}"#,
    )
    .unwrap();
    assert_eq!(request.account, Some(AccountId(2)));
    assert_eq!(request.category, Some(CategoryId(3)));
    assert_eq!(request.state, Some(TransactionState::Pending));
    assert_eq!(request.from, Some(day("2026-03-01")));
    assert_eq!(request.to, Some(day("2026-03-31")));
    assert_eq!(request.min_amount, Some(Cents::new(-500)));
    assert_eq!(request.max_amount, Some(Cents::new(1250)));
    assert_eq!(request.text.as_deref(), Some("deli"));
    assert_eq!(request.counted, Some(true));
    assert_eq!(request.cursor, Some(TransactionId(7)));
    for refused in [
        r#"{"extra": 1}"#,
        r#"{"from": "2026-3-1"}"#,
        r#"{"from": "20260301"}"#,
        r#"{"to": "2026-03-01T10:00:00"}"#,
        r#"{"to": " 2026-03-01"}"#,
        r#"{"from": "2026-02-30"}"#,
        r#"{"from": "+02026-03-01"}"#,
        r#"{"to": "yesterday"}"#,
        r#"{"min_amount": 12.5}"#,
        r#"{"max_amount": "12.50"}"#,
        r#"{"state": "removed"}"#,
    ] {
        assert!(
            serde_json::from_str::<FindRequest>(refused).is_err(),
            "{refused}"
        );
    }
}

#[test]
fn a_filter_date_is_exactly_yyyy_mm_dd() {
    assert_eq!(super::parse_day("2026-03-01"), Ok(day("2026-03-01")));
    for refused in [
        "20260301",
        "2026-03-01T10:00:00",
        "2026-3-01",
        "2026-13-01",
        "",
        "2026-03-0１",
    ] {
        assert!(super::parse_day(refused).is_err(), "{refused}");
    }
    let refused = super::parse_day("20260301").unwrap_err();
    assert!(!refused.contains("2026"), "{refused}");
}
