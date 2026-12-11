use super::{CorrectRequest, Corrected, Correction, correct};
use crate::bank_text::BankText;
use crate::ops::{Agent, Caller, Classification, ClassifyRequest, CreateKeyRequest, OpError};
use crate::ops::{classify, create_key};
use crate::storage::{
    self, AccountId, BatchId, CategoryId, DATABASE_FILE, Database, KeyKind, Opened, Record, RuleId,
    TransactionId, testing,
};
use serde_json::json;
use std::path::PathBuf;

/// Starter categories (step 3).
const GROCERIES: CategoryId = CategoryId(1);
const DINING: CategoryId = CategoryId(2);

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

fn of_transaction(
    transaction: TransactionId,
    expected: CategoryId,
    category: CategoryId,
) -> Correction {
    Correction::Transaction {
        transaction,
        expected,
        category,
    }
}

fn of_rule(rule: RuleId, expected: CategoryId, category: CategoryId) -> Correction {
    Correction::Rule {
        rule,
        expected,
        category,
    }
}

/// Each transaction's category, the batch, and the rule that set it, in the order stored.
type Categories = Vec<(Option<i64>, Option<BatchId>, Option<RuleId>)>;

impl Engine {
    fn add(&self, description: &str) -> TransactionId {
        testing::add_transaction(
            &self.path,
            self.account,
            "2026-12-01",
            description,
            "posted",
        )
    }

    async fn agent(&self, name: &str, kind: KeyKind) -> Caller {
        let request = CreateKeyRequest {
            name: name.to_owned(),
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

    async fn classify(&self, caller: &Caller, transactions: Vec<Classification>) -> BatchId {
        let request = ClassifyRequest {
            transactions,
            preview: false,
        };
        classify(&self.database, caller.clone(), request, now())
            .await
            .unwrap()
            .batch
            .unwrap()
    }

    async fn correct(
        &self,
        caller: &Caller,
        correction: Correction,
        preview: bool,
    ) -> Result<Corrected, OpError> {
        let request = CorrectRequest {
            correction,
            preview,
        };
        correct(&self.database, caller.clone(), request, now()).await
    }

    fn categories(&self) -> Categories {
        testing::transactions(&self.path)
            .into_iter()
            .map(|stored| {
                (
                    stored.category,
                    stored.category_set_by,
                    stored.category_set_by_rule,
                )
            })
            .collect()
    }

    /// The rules, each with its category and whether it is in force.
    fn rules(&self) -> Vec<(i64, bool)> {
        testing::rules(&self.path)
            .into_iter()
            .map(|rule| (rule.category, rule.in_force))
            .collect()
    }

    /// The number of batches and journal entries.
    fn written(&self) -> (usize, usize) {
        (
            testing::batches(&self.path).len(),
            testing::entries(&self.path).len(),
        )
    }
}

fn direct(transaction: TransactionId, category: CategoryId) -> Classification {
    Classification::Transaction {
        transaction,
        category,
    }
}

fn merchant(transaction: TransactionId, category: CategoryId, text: &str) -> Classification {
    Classification::Merchant {
        transaction,
        category,
        merchant_text: BankText::new(text.to_owned()),
    }
}

fn parsed(text: Option<&String>) -> Option<serde_json::Value> {
    text.map(|text| serde_json::from_str(text).unwrap())
}

#[tokio::test]
async fn a_transaction_correction_sets_the_category_in_an_agent_batch_with_its_journal_entry() {
    let e = engine();
    let full = e.agent("claude", KeyKind::Full).await;
    let grocer = e.add("GROCER");
    let classified = e.classify(&full, vec![direct(grocer, GROCERIES)]).await;
    let (_, entries) = e.written();

    let corrected = e
        .correct(&full, of_transaction(grocer, GROCERIES, DINING), false)
        .await
        .unwrap();

    let batch = corrected.batch.unwrap();
    assert!(batch > classified);
    assert_eq!(
        corrected,
        Corrected {
            batch: Some(batch),
            preview: false,
            record: Record::Transaction(grocer),
            from: GROCERIES,
            to: DINING,
            moved: 0,
        }
    );
    assert_eq!(e.categories(), vec![(Some(DINING.0), Some(batch), None)]);
    let made = testing::batches(&e.path).pop().unwrap();
    assert_eq!(
        (made.actor.as_str(), made.operation.as_str()),
        ("agent", "correct")
    );
    let written = testing::entries(&e.path);
    assert_eq!(written.len(), entries + 1);
    let entry = written.last().unwrap();
    assert_eq!(entry.batch, batch.0);
    assert_eq!(entry.record, ("transaction_id", grocer.0));
    assert_eq!(entry.field.as_deref(), Some("category"));
    assert_eq!(
        parsed(entry.old.as_ref()),
        Some(json!({"category": GROCERIES.0, "set_by": {"batch": classified.0}}))
    );
    assert_eq!(
        parsed(entry.new.as_ref()),
        Some(json!({"category": DINING.0, "set_by": {"batch": batch.0}}))
    );
}

#[tokio::test]
async fn a_rule_correction_re_points_the_transactions_it_set_and_leaves_direct_ones() {
    let e = engine();
    let full = e.agent("claude", KeyKind::Full).await;
    let hand = e.add("COFFEE SHOP 0");
    let first = e.add("COFFEE SHOP 1");
    let swept = e.add("COFFEE SHOP 2");
    let directly = e.classify(&full, vec![direct(hand, GROCERIES)]).await;
    e.classify(&full, vec![merchant(first, GROCERIES, "COFFEE SHOP")])
        .await;
    let rule = testing::rules(&e.path)[0].id;
    let (_, entries) = e.written();

    let corrected = e
        .correct(&full, of_rule(rule, GROCERIES, DINING), false)
        .await
        .unwrap();

    let batch = corrected.batch.unwrap();
    assert_eq!(
        corrected,
        Corrected {
            batch: Some(batch),
            preview: false,
            record: Record::Rule(rule),
            from: GROCERIES,
            to: DINING,
            moved: 2,
        }
    );
    assert_eq!(e.rules(), vec![(DINING.0, true)]);
    assert_eq!(
        e.categories(),
        vec![
            (Some(GROCERIES.0), Some(directly), None),
            (Some(DINING.0), None, Some(rule)),
            (Some(DINING.0), None, Some(rule)),
        ]
    );
    let written = testing::entries(&e.path);
    assert_eq!(
        written.len(),
        entries + 3,
        "the rule and its two transactions"
    );
    let rule_entry = &written[entries];
    assert_eq!(rule_entry.batch, batch.0);
    assert_eq!(rule_entry.record, ("rule_id", rule.0));
    assert_eq!(rule_entry.field.as_deref(), Some("category"));
    assert_eq!(
        parsed(rule_entry.old.as_ref()),
        Some(json!({"category": GROCERIES.0}))
    );
    assert_eq!(
        parsed(rule_entry.new.as_ref()),
        Some(json!({"category": DINING.0}))
    );
    for (entry, transaction) in written[entries + 1..].iter().zip([first, swept]) {
        assert_eq!(entry.batch, batch.0);
        assert_eq!(entry.record, ("transaction_id", transaction.0));
        assert_eq!(
            parsed(entry.old.as_ref()),
            Some(json!({"category": GROCERIES.0, "set_by": {"rule": rule.0}}))
        );
        assert_eq!(
            parsed(entry.new.as_ref()),
            Some(json!({"category": DINING.0, "set_by": {"rule": rule.0}}))
        );
    }
}

#[tokio::test]
async fn a_correction_whose_expected_category_differs_is_refused_with_the_current_one() {
    let e = engine();
    let full = e.agent("claude", KeyKind::Full).await;
    let grocer = e.add("GROCER");
    let waiting = e.add("WAITING");
    let first = e.add("COFFEE SHOP 1");
    e.classify(
        &full,
        vec![
            direct(grocer, GROCERIES),
            merchant(first, GROCERIES, "COFFEE SHOP"),
        ],
    )
    .await;
    let rule = testing::rules(&e.path)[0].id;
    let categories = e.categories();
    let written = e.written();

    for (correction, current) in [
        (of_transaction(grocer, DINING, GROCERIES), Some(GROCERIES)),
        (of_transaction(waiting, GROCERIES, DINING), None),
        (of_rule(rule, DINING, GROCERIES), Some(GROCERIES)),
    ] {
        for preview in [false, true] {
            let error = e
                .correct(&full, correction.clone(), preview)
                .await
                .unwrap_err();
            assert!(
                matches!(error, OpError::CategoryDiffers { current: found } if found == current),
                "{correction:?}: {error:?}"
            );
            assert_eq!(error.code(), "category_differs");
        }
    }
    assert_eq!(e.categories(), categories);
    assert_eq!(e.rules(), vec![(GROCERIES.0, true)]);
    assert_eq!(e.written(), written);
}

#[tokio::test]
async fn a_correction_sent_twice_is_applied_once() {
    let e = engine();
    let full = e.agent("claude", KeyKind::Full).await;
    let grocer = e.add("GROCER");
    let first = e.add("COFFEE SHOP 1");
    e.classify(
        &full,
        vec![
            direct(grocer, GROCERIES),
            merchant(first, GROCERIES, "COFFEE SHOP"),
        ],
    )
    .await;
    let rule = testing::rules(&e.path)[0].id;

    for correction in [
        of_transaction(grocer, GROCERIES, DINING),
        of_rule(rule, GROCERIES, DINING),
    ] {
        e.correct(&full, correction.clone(), false).await.unwrap();
        let categories = e.categories();
        let written = e.written();

        let error = e.correct(&full, correction, false).await.unwrap_err();

        assert!(
            matches!(
                error,
                OpError::CategoryDiffers {
                    current: Some(DINING)
                }
            ),
            "{error:?}"
        );
        assert_eq!(e.categories(), categories);
        assert_eq!(e.written(), written);
    }
    assert_eq!(e.rules(), vec![(DINING.0, true)]);
}

#[tokio::test]
async fn a_preview_sent_twice_answers_as_the_correction_would_and_saves_nothing() {
    let e = engine();
    let full = e.agent("claude", KeyKind::Full).await;
    let grocer = e.add("GROCER");
    let first = e.add("COFFEE SHOP 1");
    e.classify(
        &full,
        vec![
            direct(grocer, GROCERIES),
            merchant(first, GROCERIES, "COFFEE SHOP"),
        ],
    )
    .await;
    let rule = testing::rules(&e.path)[0].id;

    for (correction, record, moved) in [
        (
            of_transaction(grocer, GROCERIES, DINING),
            Record::Transaction(grocer),
            0,
        ),
        (of_rule(rule, GROCERIES, DINING), Record::Rule(rule), 1),
    ] {
        let categories = e.categories();
        let written = e.written();
        for _ in 0..2 {
            let preview = e.correct(&full, correction.clone(), true).await.unwrap();
            assert_eq!(
                preview,
                Corrected {
                    batch: None,
                    preview: true,
                    record,
                    from: GROCERIES,
                    to: DINING,
                    moved,
                }
            );
            assert_eq!(e.categories(), categories);
            assert_eq!(e.rules(), vec![(GROCERIES.0, true)]);
            assert_eq!(e.written(), written);
        }
        let saved = e.correct(&full, correction, false).await.unwrap();
        assert!(saved.batch.is_some());
    }
}

#[tokio::test]
async fn a_correction_to_the_category_held_saves_nothing() {
    let e = engine();
    let full = e.agent("claude", KeyKind::Full).await;
    let grocer = e.add("GROCER");
    e.classify(&full, vec![direct(grocer, GROCERIES)]).await;
    let categories = e.categories();
    let written = e.written();

    let corrected = e
        .correct(&full, of_transaction(grocer, GROCERIES, GROCERIES), false)
        .await
        .unwrap();

    assert_eq!(corrected.batch, None);
    assert_eq!(e.categories(), categories);
    assert_eq!(e.written(), written);
}

#[tokio::test]
async fn only_a_full_key_corrects() {
    let e = engine();
    let full = e.agent("claude", KeyKind::Full).await;
    let grocer = e.add("GROCER");
    e.classify(&full, vec![direct(grocer, GROCERIES)]).await;
    let reader = e.agent("reader", KeyKind::ReadOnly).await;
    let sorter = e.agent("sorter", KeyKind::Sorter).await;
    let written = e.written();
    for caller in [reader, sorter, Caller::Owner] {
        for correction in [
            of_transaction(grocer, GROCERIES, DINING),
            // Refused before anything is read: an unknown record answers the same.
            of_transaction(TransactionId(999), GROCERIES, DINING),
            of_rule(RuleId(999), GROCERIES, DINING),
        ] {
            let error = e.correct(&caller, correction, false).await.unwrap_err();
            assert!(
                matches!(error, OpError::NotAllowed),
                "{caller:?}: {error:?}"
            );
        }
    }
    assert_eq!(e.categories()[0].0, Some(GROCERIES.0));
    assert_eq!(e.written(), written);
}

#[tokio::test]
async fn a_correction_names_a_record_and_an_offered_category() {
    let e = engine();
    let full = e.agent("claude", KeyKind::Full).await;
    let grocer = e.add("GROCER");
    let first = e.add("COFFEE SHOP 1");
    let tea = e.add("TEA HOUSE 1");
    e.classify(
        &full,
        vec![
            direct(grocer, GROCERIES),
            merchant(first, GROCERIES, "COFFEE SHOP"),
            merchant(tea, GROCERIES, "TEA HOUSE"),
        ],
    )
    .await;
    let rules = testing::rules(&e.path);
    let (rule, gone) = (rules[0].id, rules[1].id);
    testing::undo_rule(&e.path, gone);
    let pets = testing::add_spending_category(&e.path, "Pets");
    testing::merge_category(&e.path, pets, DINING.0);
    let categories = e.categories();
    let written = e.written();

    let error = e
        .correct(
            &full,
            of_transaction(TransactionId(999), GROCERIES, DINING),
            false,
        )
        .await
        .unwrap_err();
    assert!(
        matches!(error, OpError::TransactionNotFound { transaction } if transaction == TransactionId(999)),
        "{error:?}"
    );
    for missing in [RuleId(999), gone] {
        let error = e
            .correct(&full, of_rule(missing, GROCERIES, DINING), false)
            .await
            .unwrap_err();
        assert!(
            matches!(error, OpError::RuleNotFound { rule } if rule == missing),
            "{error:?}"
        );
        assert_eq!(error.code(), "rule_not_found");
    }
    for correction in [
        of_transaction(grocer, GROCERIES, CategoryId(pets)),
        of_rule(rule, GROCERIES, CategoryId(pets)),
        of_transaction(grocer, GROCERIES, CategoryId(999)),
    ] {
        let error = e.correct(&full, correction, false).await.unwrap_err();
        assert!(
            matches!(error, OpError::CategoryNotFound { .. }),
            "{error:?}"
        );
    }
    assert_eq!(e.categories(), categories);
    assert_eq!(e.written(), written);
}

#[test]
fn the_request_states_its_scope_and_refuses_an_unknown_field() {
    let request: CorrectRequest = serde_json::from_value(json!({
        "correction": {"scope": "rule", "rule": 4, "expected": 1, "category": 2},
    }))
    .unwrap();
    assert_eq!(request.correction, of_rule(RuleId(4), GROCERIES, DINING));
    assert!(!request.preview);
    let request: CorrectRequest = serde_json::from_value(json!({
        "correction": {"scope": "transaction", "transaction": 3, "expected": 1, "category": 2},
        "preview": true,
    }))
    .unwrap();
    assert_eq!(
        request.correction,
        of_transaction(TransactionId(3), GROCERIES, DINING)
    );
    assert!(request.preview);
    for refused in [
        json!({"correction": {"transaction": 3, "expected": 1, "category": 2}}),
        json!({"correction": {"scope": "transaction", "transaction": 3, "category": 2}}),
        json!({"correction": {"scope": "rule", "rule": 4, "expected": 1, "category": 2, "text": "x"}}),
        json!({"correction": {"scope": "rule", "rule": 4, "expected": 1, "category": 2}, "force": true}),
    ] {
        assert!(
            serde_json::from_value::<CorrectRequest>(refused.clone()).is_err(),
            "{refused}"
        );
    }
}

#[test]
fn the_answer_names_the_record_by_its_identifier() {
    let answer = Corrected {
        batch: Some(BatchId(7)),
        preview: false,
        record: Record::Rule(RuleId(2)),
        from: GROCERIES,
        to: DINING,
        moved: 3,
    };
    assert_eq!(
        serde_json::to_value(answer).unwrap(),
        json!({"batch": 7, "preview": false, "record": {"rule": 2}, "from": 1, "to": 2, "moved": 3})
    );
}
