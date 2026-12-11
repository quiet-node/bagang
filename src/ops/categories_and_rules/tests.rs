use super::{Answer, Categories, CategoriesRequest, categories_and_rules};
use crate::bank_text::BankText;
use crate::ops::{
    Agent, Caller, Classification, ClassifyRequest, CreateKeyRequest, OpError, PAGE, classify,
    create_key,
};
use crate::storage::{
    self, BatchId, Category, CategoryId, CategoryKind, DATABASE_FILE, Database, KeyKind, Opened,
    RuleId, SetBy, TransactionId, testing,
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
    CategoriesRequest {
        cursor,
        ..CategoriesRequest::default()
    }
}

/// The listing an answer holds.
fn listing(answer: Answer) -> Categories {
    match answer {
        Answer::Listing(listing) => listing,
        Answer::Explanation(explanation) => panic!("an explanation: {explanation:?}"),
    }
}

#[tokio::test]
async fn the_starter_set_is_listed_with_its_kinds_covering_all_three() {
    let (_dir, _path, database) = database();
    let caller = sorter(&database).await;
    let listed = listing(
        categories_and_rules(&database, caller, CategoriesRequest::default(), now())
            .await
            .unwrap(),
    );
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
    let first = listing(
        categories_and_rules(&database, caller.clone(), from(None), now())
            .await
            .unwrap(),
    );
    assert_eq!(first.categories.len(), PAGE);
    assert_eq!(first.total, total);
    assert_eq!(first.categories[0].id, CategoryId(1));
    assert_eq!(first.categories[PAGE - 1].id, CategoryId(50));
    assert_eq!(first.cursor, Some(CategoryId(51)));
    let second = listing(
        categories_and_rules(&database, caller, from(first.cursor), now())
            .await
            .unwrap(),
    );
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
    let listed = listing(
        categories_and_rules(&database, caller, from(None), now())
            .await
            .unwrap(),
    );
    assert_eq!(listed.total, STARTER - 1);
    assert!(listed.categories.iter().all(|c| c.id != CategoryId(2)));
    assert_eq!(u64::try_from(listed.categories.len()).unwrap(), STARTER - 1);
    assert_eq!(testing::categories(&path).len(), 22, "the row is kept");
}

#[tokio::test]
async fn the_owner_is_refused_the_agent_operation() {
    let (_dir, _path, database) = database();
    let refused = categories_and_rules(&database, Caller::Owner, from(None), now()).await;
    assert!(matches!(refused, Err(OpError::NotAllowed)), "{refused:?}");
}

#[test]
fn the_request_takes_two_cursors_or_a_transaction_to_explain() {
    assert!(serde_json::from_str::<CategoriesRequest>("{}").is_ok());
    let request: CategoriesRequest =
        serde_json::from_str(r#"{"cursor": 7, "rules_cursor": 3}"#).unwrap();
    assert_eq!(request.cursor, Some(CategoryId(7)));
    assert_eq!(request.rules_cursor, Some(RuleId(3)));
    let request: CategoriesRequest = serde_json::from_str(r#"{"explain": 9}"#).unwrap();
    assert_eq!(request.explain, Some(TransactionId(9)));
    assert!(serde_json::from_str::<CategoriesRequest>(r#"{"name": "Tea"}"#).is_err());
}

// Rules and the explanation of a category (ADR-0025 decision 23).

const DINING: CategoryId = CategoryId(2);

async fn agent(database: &Database, kind: KeyKind) -> Caller {
    let request = CreateKeyRequest {
        name: format!("{kind:?}").to_lowercase(),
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

/// A database with one account and the transaction `description` in its queue.
fn with_transaction(path: &std::path::Path, description: &str) -> TransactionId {
    let connection = testing::add_connection(path, "item-1", "token");
    let account = testing::add_account(path, connection, "account-1");
    testing::add_transaction(path, account, "2026-12-01", description, "posted")
}

async fn classify_one(
    database: &Database,
    caller: &Caller,
    classification: Classification,
) -> BatchId {
    let request = ClassifyRequest {
        transactions: vec![classification],
        preview: false,
    };
    classify(database, caller.clone(), request, now())
        .await
        .unwrap()
        .batch
        .unwrap()
}

fn explain(transaction: TransactionId) -> CategoriesRequest {
    CategoriesRequest {
        explain: Some(transaction),
        ..CategoriesRequest::default()
    }
}

#[tokio::test]
async fn rules_are_listed_with_their_merchant_text_only_in_bank_text() {
    let (_dir, path, database) = database();
    let transaction = with_transaction(&path, "SQ *STARBUCKS 12");
    let full = agent(&database, KeyKind::Full).await;
    let merchant = Classification::Merchant {
        transaction,
        category: DINING,
        merchant_text: BankText::new("Star\u{200b}bucks".to_owned()),
    };
    classify_one(&database, &full, merchant).await;
    let caller = sorter(&database).await;
    let listed = listing(
        categories_and_rules(&database, caller, from(None), now())
            .await
            .unwrap(),
    );
    assert_eq!((listed.rules_total, listed.rules_cursor), (1, None));
    let rule = serde_json::to_value(&listed.rules[0]).unwrap();
    assert_eq!(
        rule,
        serde_json::json!({"id": 1, "category": DINING.0, "bank_text": "Starbucks"})
    );
}

#[tokio::test]
async fn rules_in_force_are_listed_50_a_page_with_a_cursor_and_a_total() {
    let (_dir, path, database) = database();
    let mut made = Vec::new();
    for n in 0..55 {
        made.push(testing::add_rule(&path, &format!("merchant {n}"), 1));
    }
    testing::undo_rule(&path, made[3]);
    let caller = sorter(&database).await;
    let first = listing(
        categories_and_rules(&database, caller.clone(), from(None), now())
            .await
            .unwrap(),
    );
    assert_eq!(first.rules.len(), PAGE);
    assert_eq!(first.rules_total, 54);
    let second = CategoriesRequest {
        rules_cursor: first.rules_cursor,
        ..CategoriesRequest::default()
    };
    let second = listing(
        categories_and_rules(&database, caller, second, now())
            .await
            .unwrap(),
    );
    let mut listed: Vec<RuleId> = first
        .rules
        .iter()
        .chain(&second.rules)
        .map(|r| r.id)
        .collect();
    assert_eq!(second.rules_cursor, None);
    listed.dedup();
    made.remove(3);
    assert_eq!(listed, made, "an undone rule is not listed");
}

#[tokio::test]
async fn the_explanation_names_the_rule_with_its_text_and_who_set_it_and_when() {
    let (_dir, path, database) = database();
    let transaction = with_transaction(&path, "SQ *STARBUCKS 12");
    let full = agent(&database, KeyKind::Full).await;
    let merchant = Classification::Merchant {
        transaction,
        category: DINING,
        merchant_text: BankText::new("STARBUCKS".to_owned()),
    };
    let batch = classify_one(&database, &full, merchant).await;
    let reader = agent(&database, KeyKind::ReadOnly).await;
    let Answer::Explanation(explanation) =
        categories_and_rules(&database, reader, explain(transaction), now())
            .await
            .unwrap()
    else {
        panic!("a listing");
    };
    assert_eq!(explanation.transaction, transaction);
    assert_eq!(explanation.category.as_ref().map(|c| c.id), Some(DINING));
    let Some(SetBy::Rule {
        rule,
        bank_text,
        batch: rule_batch,
        agent,
        at,
        ..
    }) = &explanation.set_by
    else {
        panic!("{explanation:?}");
    };
    assert_eq!(*rule, RuleId(1));
    assert_eq!(serde_json::to_value(bank_text).unwrap(), "STARBUCKS");
    assert_eq!(
        (*rule_batch, agent.as_deref(), *at),
        (batch, Some("full"), now())
    );
    let json = serde_json::to_string(&explanation).unwrap();
    assert!(!json.contains("SQ *"), "{json}");
    assert!(
        !json.contains("1234") && !json.contains("2026-12-01"),
        "{json}"
    );
}

#[tokio::test]
async fn the_explanation_names_the_batch_of_a_direct_change_or_nothing_without_a_category() {
    let (_dir, path, database) = database();
    let transaction = with_transaction(&path, "NOODLE BAR");
    let full = agent(&database, KeyKind::Full).await;
    let Answer::Explanation(none) =
        categories_and_rules(&database, full.clone(), explain(transaction), now())
            .await
            .unwrap()
    else {
        panic!("a listing");
    };
    assert_eq!((none.category, none.set_by), (None, None));
    let only = Classification::Transaction {
        transaction,
        category: DINING,
    };
    let batch = classify_one(&database, &full, only).await;
    let Answer::Explanation(explanation) =
        categories_and_rules(&database, full, explain(transaction), now())
            .await
            .unwrap()
    else {
        panic!("a listing");
    };
    let Some(SetBy::Change {
        batch: set_batch,
        agent,
        ..
    }) = &explanation.set_by
    else {
        panic!("{explanation:?}");
    };
    assert_eq!((*set_batch, agent.as_deref()), (batch, Some("full")));
}

#[tokio::test]
async fn a_sorter_lists_rules_and_is_refused_an_explanation() {
    let (_dir, path, database) = database();
    let transaction = with_transaction(&path, "NOODLE BAR");
    let caller = sorter(&database).await;
    let refused = categories_and_rules(&database, caller, explain(transaction), now()).await;
    assert!(matches!(refused, Err(OpError::NotAllowed)), "{refused:?}");
}

#[tokio::test]
async fn an_explanation_of_an_unknown_transaction_or_with_a_cursor_is_refused() {
    let (_dir, _path, database) = database();
    let caller = agent(&database, KeyKind::ReadOnly).await;
    let refused =
        categories_and_rules(&database, caller.clone(), explain(TransactionId(9)), now()).await;
    assert!(
        matches!(refused, Err(OpError::TransactionNotFound { transaction }) if transaction == TransactionId(9)),
        "{refused:?}"
    );
    let mixed = CategoriesRequest {
        cursor: Some(CategoryId(1)),
        ..explain(TransactionId(9))
    };
    let refused = categories_and_rules(&database, caller.clone(), mixed, now()).await;
    assert!(
        matches!(refused, Err(OpError::InvalidRequest)),
        "{refused:?}"
    );
    let mixed = CategoriesRequest {
        requests_cursor: Some(storage::CategoryRequestId(1)),
        ..explain(TransactionId(9))
    };
    let refused = categories_and_rules(&database, caller, mixed, now()).await;
    assert!(
        matches!(refused, Err(OpError::InvalidRequest)),
        "{refused:?}"
    );
}
