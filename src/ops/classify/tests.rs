use super::{
    Classification, Classified, ClassifyRequest, CreatedRule, RuleInForce, Skipped, classify,
};
use crate::bank_text::BankText;
use crate::ops::{Agent, Caller, CreateKeyRequest, OpError, create_key};
use crate::storage::{
    self, AccountId, CategoryId, DATABASE_FILE, Database, KeyKind, Opened, TransactionId, testing,
};
use std::path::PathBuf;

/// Starter categories of each kind (step 3).
const GROCERIES: CategoryId = CategoryId(1);
const DINING: CategoryId = CategoryId(2);
const PAYCHECK: CategoryId = CategoryId(17);
const CARD_PAYMENT: CategoryId = CategoryId(20);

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
    fn add(&self, description: &str) -> TransactionId {
        testing::add_transaction(
            &self.path,
            self.account,
            "2026-12-01",
            description,
            "posted",
        )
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

    async fn classify(
        &self,
        caller: &Caller,
        transactions: Vec<Classification>,
        preview: bool,
    ) -> Result<Classified, OpError> {
        let request = ClassifyRequest {
            transactions,
            preview,
        };
        classify(&self.database, caller.clone(), request, now()).await
    }

    /// Each transaction's category and what set it: the batch or the rule.
    fn categories(&self) -> Vec<(Option<i64>, Option<i64>, Option<i64>)> {
        testing::transactions(&self.path)
            .into_iter()
            .map(|t| {
                (
                    t.category,
                    t.category_set_by.map(|batch| batch.0),
                    t.category_set_by_rule.map(|rule| rule.0),
                )
            })
            .collect()
    }
}

fn only(transaction: TransactionId, category: CategoryId) -> Classification {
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

#[tokio::test]
async fn classify_sets_the_category_in_one_agent_batch_with_a_journal_entry_each() {
    let engine = engine();
    let first = engine.add("CORNER SHOP");
    let second = engine.add("NOODLE BAR");
    let caller = engine.agent(KeyKind::Sorter).await;
    let classified = engine
        .classify(
            &caller,
            vec![only(first, GROCERIES), only(second, DINING)],
            false,
        )
        .await
        .unwrap();
    let batch = classified.batch.unwrap();
    assert_eq!(classified.classified, [first, second]);
    assert!(classified.rules.is_empty() && classified.skipped.is_empty());
    assert_eq!(
        engine.categories(),
        [
            (Some(GROCERIES.0), Some(batch.0), None),
            (Some(DINING.0), Some(batch.0), None)
        ]
    );
    let stored = testing::batches(&engine.path);
    let last = stored.last().unwrap();
    assert_eq!(
        (last.actor.as_str(), last.operation.as_str()),
        ("agent", "classify")
    );
    let entries: Vec<_> = testing::entries(&engine.path)
        .into_iter()
        .filter(|entry| entry.batch == batch.0)
        .collect();
    assert_eq!(entries.len(), 2);
    for (entry, (transaction, category)) in
        entries.iter().zip([(first, GROCERIES), (second, DINING)])
    {
        assert_eq!(entry.record, ("transaction_id", transaction.0));
        assert_eq!(entry.field.as_deref(), Some("category"));
        assert_eq!(entry.old, None);
        let new: serde_json::Value = serde_json::from_str(entry.new.as_deref().unwrap()).unwrap();
        assert_eq!(
            new,
            serde_json::json!({"category": category.0, "set_by": {"batch": batch.0}})
        );
    }
}

#[tokio::test]
async fn classify_sent_twice_skips_and_reports_the_second_time_and_changes_nothing_more() {
    let engine = engine();
    let shop = engine.add("CORNER SHOP");
    let cafe = engine.add("STARBUCKS 12");
    let caller = engine.agent(KeyKind::Full).await;
    let request = || vec![only(shop, GROCERIES), merchant(cafe, DINING, "starbucks")];
    engine.classify(&caller, request(), false).await.unwrap();
    let state = (
        engine.categories(),
        testing::entries(&engine.path),
        testing::batches(&engine.path),
    );

    let again = engine.classify(&caller, request(), false).await.unwrap();
    assert_eq!(again.batch, None);
    assert!(again.classified.is_empty() && again.rules.is_empty());
    assert_eq!(
        again.skipped,
        [
            Skipped {
                transaction: shop,
                rule_skipped: false
            },
            Skipped {
                transaction: cafe,
                rule_skipped: true
            }
        ]
    );
    assert_eq!(
        (
            engine.categories(),
            testing::entries(&engine.path),
            testing::batches(&engine.path)
        ),
        state
    );
}

#[tokio::test]
async fn a_preview_answers_as_the_change_would_and_saves_nothing() {
    let engine = engine();
    let cafe = engine.add("STARBUCKS 12");
    let other = engine.add("STARBUCKS 40");
    let caller = engine.agent(KeyKind::Full).await;
    let before = (
        testing::entries(&engine.path),
        testing::batches(&engine.path),
    );
    let preview = engine
        .classify(&caller, vec![merchant(cafe, DINING, "Starbucks")], true)
        .await
        .unwrap();
    assert_eq!((preview.batch, preview.preview), (None, true));
    assert_eq!(
        engine.categories(),
        [(None, None, None), (None, None, None)]
    );
    assert_eq!(
        (
            testing::entries(&engine.path),
            testing::batches(&engine.path)
        ),
        before
    );
    assert!(testing::rules(&engine.path).is_empty());

    let saved = engine
        .classify(&caller, vec![merchant(cafe, DINING, "Starbucks")], false)
        .await
        .unwrap();
    assert!(saved.batch.is_some() && !saved.preview);
    assert_eq!(saved.rules, preview.rules);
    assert_eq!(saved.rules[0].classified, 2);
    assert_eq!(saved.rules[0].transactions, [cafe]);
    let _ = other;
}

#[tokio::test]
async fn a_rule_classifies_every_matching_transaction_in_the_queue_in_the_same_batch() {
    let engine = engine();
    let cafe = engine.add("SQ *STARBUCKS   12");
    let pending = testing::add_transaction(
        &engine.path,
        engine.account,
        "2026-12-02",
        "starbucks 40",
        "pending",
    );
    let classified = engine.add("STARBUCKS RESERVE");
    testing::classify(&engine.path, classified, GROCERIES.0);
    let unreported = engine.add("STARBUCKS 7");
    testing::end_links(&engine.path, unreported);
    let elsewhere = engine.add("COSTA COFFEE");
    let caller = engine.agent(KeyKind::Sorter).await;

    let answer = engine
        .classify(&caller, vec![merchant(cafe, DINING, "STARBUCKS")], false)
        .await
        .unwrap();
    let batch = answer.batch.unwrap();
    let rule = testing::rules(&engine.path)[0].id;
    assert_eq!(
        answer.rules,
        [CreatedRule {
            id: rule,
            transactions: vec![cafe],
            category: DINING,
            classified: 2
        }]
    );
    assert!(answer.classified.is_empty());
    let categories = engine.categories();
    assert_eq!(categories[0], (Some(DINING.0), None, Some(rule.0)));
    assert_eq!(categories[1], (Some(DINING.0), None, Some(rule.0)));
    assert_eq!(
        categories[2].0,
        Some(GROCERIES.0),
        "a classified transaction is left alone"
    );
    assert_eq!(
        categories[3],
        (None, None, None),
        "a transaction no live source reports is not in the queue"
    );
    assert_eq!(categories[4], (None, None, None));

    let entries: Vec<_> = testing::entries(&engine.path)
        .into_iter()
        .filter(|entry| entry.batch == batch.0)
        .collect();
    assert_eq!(entries[0].record, ("rule_id", rule.0));
    assert_eq!(entries[0].field, None);
    let created: serde_json::Value =
        serde_json::from_str(entries[0].new.as_deref().unwrap()).unwrap();
    assert_eq!(
        created,
        serde_json::json!({"text": "STARBUCKS", "category": DINING.0})
    );
    let set: Vec<_> = entries[1..].iter().map(|entry| entry.record).collect();
    assert_eq!(
        set,
        [("transaction_id", cafe.0), ("transaction_id", pending.0)]
    );
    let new: serde_json::Value = serde_json::from_str(entries[1].new.as_deref().unwrap()).unwrap();
    assert_eq!(
        new,
        serde_json::json!({"category": DINING.0, "set_by": {"rule": rule.0}})
    );
    let _ = elsewhere;
}

#[tokio::test]
async fn rule_text_is_at_least_3_characters_once_repeated_spaces_count_as_one() {
    let engine = engine();
    let shop = engine.add("A B SHOP");
    let caller = engine.agent(KeyKind::Full).await;
    for text in ["AB", "A\u{200b}B", "B  ", "  "] {
        let refused = engine
            .classify(&caller, vec![merchant(shop, GROCERIES, text)], false)
            .await;
        assert!(
            matches!(refused, Err(OpError::RuleTextTooShort)),
            "{text:?}: {refused:?}"
        );
    }
    let made = engine
        .classify(&caller, vec![merchant(shop, GROCERIES, "a   b")], false)
        .await
        .unwrap();
    assert_eq!(made.rules.len(), 1);
}

#[tokio::test]
async fn rule_text_that_does_not_match_the_transaction_is_refused_and_nothing_is_saved() {
    let engine = engine();
    let first = engine.add("CORNER SHOP");
    let second = engine.add("NOODLE BAR SECRET-WORDS");
    let caller = engine.agent(KeyKind::Full).await;
    let before = testing::entries(&engine.path);
    let refused = engine
        .classify(
            &caller,
            vec![only(first, GROCERIES), merchant(second, DINING, "pizza")],
            false,
        )
        .await
        .unwrap_err();
    assert!(
        matches!(refused, OpError::RuleTextDoesNotMatch { transaction } if transaction == second)
    );
    assert!(refused.to_string().contains(&second.0.to_string()));
    assert!(!refused.to_string().to_lowercase().contains("pizza"));
    assert!(!refused.to_string().contains("NOODLE"));
    assert_eq!(testing::entries(&engine.path), before);
    assert_eq!(
        engine.categories(),
        [(None, None, None), (None, None, None)]
    );
}

#[tokio::test]
async fn a_second_rule_with_the_same_text_is_refused_and_points_to_correct() {
    let engine = engine();
    let first = engine.add("STARBUCKS 12");
    let caller = engine.agent(KeyKind::Full).await;
    engine
        .classify(&caller, vec![merchant(first, DINING, "starbucks")], false)
        .await
        .unwrap();
    let rule = testing::rules(&engine.path)[0].id;
    // A transaction added with no rule run, such as one whose link came back.
    let second = engine.add("STARBUCKS 40");
    let refused = engine
        .classify(
            &caller,
            vec![merchant(second, GROCERIES, "Star\u{200b}bucks")],
            false,
        )
        .await
        .unwrap_err();
    assert!(
        matches!(refused, OpError::RuleExists { rule: existing } if existing == rule),
        "{refused:?}"
    );
    assert!(refused.hint().contains("correct"), "{}", refused.hint());
    let refused = engine
        .classify(
            &caller,
            vec![merchant(second, GROCERIES, "STARBUCKS")],
            false,
        )
        .await;
    assert!(matches!(refused, Err(OpError::RuleExists { .. })));
}

#[tokio::test]
async fn a_sorter_classifies_into_spending_and_income_only_and_a_full_key_into_transfer() {
    let engine = engine();
    let payment = engine.add("CARD PAYMENT THANK YOU");
    let salary = engine.add("PAYROLL ACME");
    let sorter = engine.agent(KeyKind::Sorter).await;
    for classification in [
        only(payment, CARD_PAYMENT),
        merchant(payment, CARD_PAYMENT, "card payment"),
    ] {
        let refused = engine
            .classify(&sorter, vec![only(salary, PAYCHECK), classification], false)
            .await;
        assert!(
            matches!(refused, Err(OpError::TransferNeedsFullKey { category }) if category == CARD_PAYMENT),
            "{refused:?}"
        );
    }
    assert_eq!(
        engine.categories(),
        [(None, None, None), (None, None, None)]
    );
    engine
        .classify(&sorter, vec![only(salary, PAYCHECK)], false)
        .await
        .unwrap();
    let full = engine.agent(KeyKind::Full).await;
    engine
        .classify(
            &full,
            vec![merchant(payment, CARD_PAYMENT, "card payment")],
            false,
        )
        .await
        .unwrap();
    assert_eq!(engine.categories()[0].0, Some(CARD_PAYMENT.0));
}

#[tokio::test]
async fn only_a_category_that_is_offered_is_assigned() {
    let engine = engine();
    let shop = engine.add("CORNER SHOP");
    testing::merge_category(&engine.path, DINING.0, GROCERIES.0);
    let caller = engine.agent(KeyKind::Full).await;
    for category in [DINING, CategoryId(999)] {
        let refused = engine
            .classify(&caller, vec![only(shop, category)], false)
            .await;
        assert!(
            matches!(refused, Err(OpError::CategoryNotFound { category: named }) if named == category),
            "{refused:?}"
        );
    }
}

#[tokio::test]
async fn a_transaction_outside_the_queue_is_refused() {
    let engine = engine();
    let duplicate = engine.add("SHOP");
    let original = engine.add("SHOP");
    testing::mark_duplicate(&engine.path, duplicate, original);
    let unreported = engine.add("SHOP");
    testing::end_links(&engine.path, unreported);
    let caller = engine.agent(KeyKind::Full).await;
    for transaction in [duplicate, unreported, TransactionId(999)] {
        let refused = engine
            .classify(&caller, vec![only(transaction, GROCERIES)], false)
            .await;
        assert!(
            matches!(refused, Err(OpError::TransactionNotInQueue { transaction: named }) if named == transaction),
            "{refused:?}"
        );
    }
}

#[tokio::test]
async fn a_rule_asked_for_with_a_classified_transaction_is_skipped_with_it_not_refused() {
    let engine = engine();
    let classified = engine.add("CORNER SHOP");
    testing::classify(&engine.path, classified, GROCERIES.0);
    let caller = engine.agent(KeyKind::Full).await;
    let answer = engine
        .classify(
            &caller,
            vec![merchant(classified, DINING, "no match at all")],
            false,
        )
        .await
        .unwrap();
    assert_eq!(
        answer.skipped,
        [Skipped {
            transaction: classified,
            rule_skipped: true
        }]
    );
    assert_eq!(answer.batch, None);
    assert!(testing::rules(&engine.path).is_empty());
}

#[tokio::test]
async fn one_call_carries_at_most_50_transactions() {
    let engine = engine();
    let caller = engine.agent(KeyKind::Full).await;
    let shop = engine.add("SHOP");
    let fifty: Vec<_> = (0..50).map(|_| only(shop, GROCERIES)).collect();
    engine.classify(&caller, fifty, true).await.unwrap();
    let fifty_one: Vec<_> = (0..51).map(|_| only(shop, GROCERIES)).collect();
    let refused = engine.classify(&caller, fifty_one, false).await;
    assert!(
        matches!(refused, Err(OpError::TooManyTransactions)),
        "{refused:?}"
    );
}

#[tokio::test]
async fn the_owner_and_a_read_only_key_are_refused() {
    let engine = engine();
    let shop = engine.add("SHOP");
    let read_only = engine.agent(KeyKind::ReadOnly).await;
    for caller in [Caller::Owner, read_only] {
        let refused = engine
            .classify(&caller, vec![only(shop, GROCERIES)], false)
            .await;
        assert!(matches!(refused, Err(OpError::NotAllowed)), "{refused:?}");
    }
}

#[test]
fn every_classification_states_its_scope_and_there_is_no_default() {
    let parse = |json: &str| serde_json::from_str::<ClassifyRequest>(json);
    let request = parse(
        r#"{"transactions": [{"scope": "transaction", "transaction": 1, "category": 2},
            {"scope": "merchant", "transaction": 3, "category": 2, "merchant_text": "STARBUCKS"}]}"#,
    )
    .unwrap();
    assert!(!request.preview);
    assert_eq!(
        request.transactions,
        [
            only(TransactionId(1), CategoryId(2)),
            merchant(TransactionId(3), CategoryId(2), "STARBUCKS")
        ]
    );
    for refused in [
        r#"{"transactions": [{"transaction": 1, "category": 2}]}"#,
        r#"{"transactions": [{"scope": "merchant", "transaction": 1, "category": 2}]}"#,
        r#"{"transactions": [{"scope": "transaction", "transaction": 1, "category": 2, "merchant_text": "X"}]}"#,
        r#"{"transactions": [], "all": true}"#,
        r#"{}"#,
    ] {
        assert!(parse(refused).is_err(), "{refused}");
    }
}

#[tokio::test]
async fn each_transaction_of_a_call_keeps_its_own_classification_before_a_new_rule_sweeps_the_queue()
 {
    let engine = engine();
    let cafe = engine.add("BLUE COFFEE CO");
    let beans = engine.add("FARM MARKET COFFEE BEANS");
    let other = engine.add("COFFEE CART");
    let caller = engine.agent(KeyKind::Full).await;
    let answer = engine
        .classify(
            &caller,
            vec![merchant(cafe, DINING, "COFFEE"), only(beans, GROCERIES)],
            false,
        )
        .await
        .unwrap();
    let rule = testing::rules(&engine.path)[0].id;
    let batch = answer.batch.unwrap();
    assert!(answer.skipped.is_empty(), "{answer:?}");
    assert_eq!(answer.classified, [beans]);
    assert_eq!(
        answer.rules,
        [CreatedRule {
            id: rule,
            transactions: vec![cafe],
            category: DINING,
            classified: 2
        }]
    );
    assert_eq!(
        engine.categories(),
        [
            (Some(DINING.0), None, Some(rule.0)),
            (Some(GROCERIES.0), Some(batch.0), None),
            (Some(DINING.0), None, Some(rule.0)),
        ]
    );
    let _ = other;
}

#[tokio::test]
async fn rules_made_in_one_call_sweep_the_queue_longest_text_first() {
    let engine = engine();
    let trip = engine.add("UBER TRIP 1");
    let eats = engine.add("UBER EATS 1");
    let more_eats = engine.add("UBER EATS 2");
    let pool = engine.add("UBER POOL");
    let caller = engine.agent(KeyKind::Full).await;
    let answer = engine
        .classify(
            &caller,
            vec![
                merchant(trip, GROCERIES, "UBER"),
                merchant(eats, DINING, "UBER EATS"),
            ],
            false,
        )
        .await
        .unwrap();
    let counts: Vec<u64> = answer.rules.iter().map(|rule| rule.classified).collect();
    assert_eq!(counts, [2, 2], "{answer:?}");
    let categories: Vec<Option<i64>> = engine.categories().into_iter().map(|c| c.0).collect();
    assert_eq!(
        categories,
        [
            Some(GROCERIES.0),
            Some(DINING.0),
            Some(DINING.0),
            Some(GROCERIES.0)
        ]
    );
    let _ = (more_eats, pool);
}

#[tokio::test]
async fn items_of_one_call_with_the_same_merchant_text_and_category_make_one_rule_each_classified_as_itself()
 {
    let engine = engine();
    let first = engine.add("STARBUCKS 12");
    let second = engine.add("SQ *STARBUCKS 40");
    let waiting = engine.add("STARBUCKS RESERVE");
    let caller = engine.agent(KeyKind::Full).await;
    let answer = engine
        .classify(
            &caller,
            vec![
                merchant(first, DINING, "starbucks"),
                merchant(second, DINING, "Star\u{200b}bucks"),
            ],
            false,
        )
        .await
        .unwrap();
    let stored = testing::rules(&engine.path);
    assert_eq!(stored.len(), 1);
    let rule = stored[0].id;
    assert!(answer.skipped.is_empty(), "{answer:?}");
    assert_eq!(
        answer.rules,
        [CreatedRule {
            id: rule,
            transactions: vec![first, second],
            category: DINING,
            classified: 3
        }]
    );
    let set_by: Vec<_> = engine.categories().into_iter().map(|c| c.2).collect();
    assert_eq!(set_by, [Some(rule.0), Some(rule.0), Some(rule.0)]);
    let _ = waiting;
}

#[tokio::test]
async fn the_same_merchant_text_with_two_categories_in_one_call_is_refused_naming_the_items() {
    let engine = engine();
    let first = engine.add("STARBUCKS 12");
    let second = engine.add("STARBUCKS 40");
    let caller = engine.agent(KeyKind::Full).await;
    let before = testing::entries(&engine.path);
    let refused = engine
        .classify(
            &caller,
            vec![
                merchant(first, DINING, "starbucks"),
                merchant(second, GROCERIES, "STARBUCKS"),
            ],
            false,
        )
        .await
        .unwrap_err();
    assert!(
        matches!(refused, OpError::MerchantCategoryConflict { first: a, second: b } if a == first && b == second),
        "{refused:?}"
    );
    let message = refused.to_string();
    assert!(
        message.contains(&first.0.to_string()) && message.contains(&second.0.to_string()),
        "{message}"
    );
    assert!(!message.to_lowercase().contains("starbucks"), "{message}");
    assert_eq!(testing::entries(&engine.path), before);
    assert!(testing::rules(&engine.path).is_empty());
    assert_eq!(
        engine.categories(),
        [(None, None, None), (None, None, None)]
    );
}

#[tokio::test]
async fn bagang_classify_of_several_transactions_with_one_merchant_text_makes_one_rule() {
    // The command-line form: one category and one merchant text for every transaction named.
    let engine = engine();
    let first = engine.add("STARBUCKS 12");
    let second = engine.add("STARBUCKS 40");
    let caller = engine.agent(KeyKind::Sorter).await;
    let answer = engine
        .classify(
            &caller,
            vec![
                merchant(first, DINING, "starbucks"),
                merchant(second, DINING, "starbucks"),
            ],
            false,
        )
        .await
        .unwrap();
    assert_eq!(answer.rules.len(), 1);
    assert_eq!(answer.rules[0].transactions, [first, second]);
    assert_eq!(answer.rules[0].classified, 2);
    let again = engine
        .classify(
            &caller,
            vec![
                merchant(first, DINING, "starbucks"),
                merchant(second, DINING, "starbucks"),
            ],
            false,
        )
        .await
        .unwrap();
    assert_eq!(again.batch, None);
    assert_eq!(again.skipped.len(), 2, "a repeat skips both");
}

#[tokio::test]
async fn a_new_rule_leaves_a_waiting_transaction_to_a_longer_rule_in_force_that_matches_it() {
    let engine = engine();
    let trip = engine.add("UBER TRIP 1");
    // A transaction whose link came back after the rule was made, so no rule ran on it.
    engine.add("UBER EATS 9");
    let older = testing::add_rule(&engine.path, "UBER EATS", DINING.0);
    let caller = engine.agent(KeyKind::Full).await;
    let preview = engine
        .classify(&caller, vec![merchant(trip, GROCERIES, "UBER")], true)
        .await
        .unwrap();
    let answer = engine
        .classify(&caller, vec![merchant(trip, GROCERIES, "UBER")], false)
        .await
        .unwrap();
    assert_eq!(answer.rules[0].classified, 1);
    let swept = [RuleInForce {
        id: older,
        category: DINING,
        classified: 1,
    }];
    assert_eq!(
        answer.rules_in_force, swept,
        "the older rule's sweep is reported"
    );
    assert_eq!(
        (preview.rules, preview.rules_in_force),
        (answer.rules, answer.rules_in_force),
        "a preview reports the same sweep"
    );
    let categories = engine.categories();
    assert_eq!(categories[1], (Some(DINING.0), None, Some(older.0)));
    assert_eq!(categories[0].0, Some(GROCERIES.0));
}

#[tokio::test]
async fn the_answer_counts_every_transaction_the_call_gave_a_category() {
    let engine = engine();
    let trip = engine.add("UBER TRIP 1");
    let ride = engine.add("UBER TRIP 2");
    engine.add("UBER EATS 9");
    engine.add("UBER EATS 10");
    let cafe = engine.add("COSTA COFFEE");
    testing::add_rule(&engine.path, "UBER EATS", DINING.0);
    let caller = engine.agent(KeyKind::Full).await;
    let answer = engine
        .classify(
            &caller,
            vec![merchant(trip, GROCERIES, "UBER"), only(cafe, DINING)],
            false,
        )
        .await
        .unwrap();
    let batch = answer.batch.unwrap();
    let set = testing::entries(&engine.path)
        .into_iter()
        .filter(|entry| entry.batch == batch.0 && entry.field.as_deref() == Some("category"))
        .count();
    let reported = answer.classified.len() as u64
        + answer.rules.iter().map(|rule| rule.classified).sum::<u64>()
        + answer
            .rules_in_force
            .iter()
            .map(|rule| rule.classified)
            .sum::<u64>();
    assert_eq!(set, 5);
    assert_eq!(reported, 5, "{answer:?}");
    let _ = ride;
}

#[tokio::test]
async fn a_sorter_call_whose_rule_would_sweep_a_transaction_into_an_older_transfer_rule_is_refused()
{
    let engine = engine();
    let shop = engine.add("CARD SHOP 12");
    let payment = engine.add("CARD PAYMENT 9");
    let older = testing::add_rule(&engine.path, "CARD PAYMENT", CARD_PAYMENT.0);
    let sorter = engine.agent(KeyKind::Sorter).await;
    let before = (
        testing::entries(&engine.path),
        testing::batches(&engine.path),
    );
    for preview in [true, false] {
        let refused = engine
            .classify(&sorter, vec![merchant(shop, GROCERIES, "CARD")], preview)
            .await;
        assert!(
            matches!(refused, Err(OpError::TransferNeedsFullKey { category }) if category == CARD_PAYMENT),
            "{refused:?}"
        );
    }
    assert_eq!(
        (
            testing::entries(&engine.path),
            testing::batches(&engine.path)
        ),
        before
    );
    assert_eq!(testing::rules(&engine.path).len(), 1);
    assert_eq!(
        engine.categories(),
        [(None, None, None), (None, None, None)]
    );

    let full = engine.agent(KeyKind::Full).await;
    let answer = engine
        .classify(&full, vec![merchant(shop, GROCERIES, "CARD")], false)
        .await
        .unwrap();
    assert_eq!(
        answer.rules_in_force,
        [RuleInForce {
            id: older,
            category: CARD_PAYMENT,
            classified: 1,
        }]
    );
    assert_eq!(engine.categories()[1].0, Some(CARD_PAYMENT.0));
    let again = engine
        .classify(&full, vec![merchant(shop, GROCERIES, "CARD")], false)
        .await
        .unwrap();
    assert_eq!(again.batch, None);
    assert!(again.rules_in_force.is_empty());
    let _ = payment;
}

#[tokio::test]
async fn a_sweep_folds_case_sharp_s_spaces_and_hidden_characters_and_keeps_rule_precedence_and_date_order()
 {
    let engine = engine();
    let add = |date: &str, description: &str| {
        testing::add_transaction(&engine.path, engine.account, date, description, "posted")
    };
    let market = add("2026-12-01", "STRASSE MARKT");
    let nothing = add("2026-12-02", "NOTHING HERE");
    let capital_sharp_s = add("2026-12-06", "hauptstra\u{1e9e}e 5");
    let hidden = add("2026-12-03", "STRA\u{200b}SSE   9");
    let split = add("2026-12-04", "stra  sse 4");
    let tie = add("2026-12-07", "CAFEBAR STRASSE");
    let longer = add("2026-12-05", "Stra\u{df}e Cafe 1");
    let older_only = add("2026-12-02", "CAFEBAR ONLY");
    // Each older rule has 7 characters in its matching form, as the new rule does, or more.
    let cafebar = testing::add_rule(&engine.path, "CAFEBAR", GROCERIES.0);
    let street_cafe = testing::add_rule(&engine.path, "STRASSE CAFE", PAYCHECK.0);
    let caller = engine.agent(KeyKind::Full).await;

    let answer = engine
        .classify(
            &caller,
            vec![merchant(market, DINING, "Stra\u{df}e")],
            false,
        )
        .await
        .unwrap();
    let rule = testing::rules(&engine.path)[2].id;
    assert_eq!(
        answer.rules,
        [CreatedRule {
            id: rule,
            transactions: vec![market],
            category: DINING,
            classified: 3
        }]
    );
    assert_eq!(
        answer.rules_in_force,
        [
            RuleInForce {
                id: street_cafe,
                category: PAYCHECK,
                classified: 1,
            },
            RuleInForce {
                id: cafebar,
                category: GROCERIES,
                classified: 1,
            },
        ],
        "each older rule is reported in the order it first classified one"
    );
    let by_rule =
        |id: crate::storage::RuleId, category: CategoryId| (Some(category.0), None, Some(id.0));
    assert_eq!(
        engine.categories(),
        [
            by_rule(rule, DINING),
            (None, None, None),
            by_rule(rule, DINING),
            by_rule(rule, DINING),
            (None, None, None),
            by_rule(cafebar, GROCERIES),
            by_rule(street_cafe, PAYCHECK),
            (None, None, None),
        ],
        "a row no rule matches, a row whose spaces split the text, and a row only an older rule matches stay in the queue"
    );
    let set: Vec<i64> = testing::entries(&engine.path)
        .into_iter()
        .filter(|entry| entry.batch == answer.batch.unwrap().0)
        .skip(1)
        .map(|entry| entry.record.1)
        .collect();
    assert_eq!(
        set,
        [market.0, hidden.0, longer.0, capital_sharp_s.0, tie.0],
        "the sweep journals the queue in date order"
    );
    let _ = (nothing, split, older_only);
}
