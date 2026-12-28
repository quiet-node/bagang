use super::{UndoRequest, Undone, undo};
use crate::bank_text::BankText;
use crate::money::Cents;
use crate::ops::owner_undo::OwnerUndone;
use crate::ops::{
    Agent, AnswerCategoryRequest, Caller, Change, Classification, ClassifyRequest, CorrectRequest,
    Correction, CreateKeyRequest, EditCategoriesRequest, HistoryRequest, OpError, OwnerUndoRequest,
    approve_category_request, classify, correct, create_key, edit_categories, history, owner_undo,
};
use crate::plaid::{Changes, History, Removed, Skipped, Transaction};
use crate::storage::{
    self, AccountId, BatchId, CategoryId, CategoryKind, ConnectionId, DATABASE_FILE, Database,
    KeyKind, Opened, Record, RuleId, TransactionId, testing,
};
use serde_json::json;
use std::path::PathBuf;

/// Starter categories (step 3).
const GROCERIES: CategoryId = CategoryId(1);
const DINING: CategoryId = CategoryId(2);
const HOUSING: CategoryId = CategoryId(3);

fn now() -> jiff::Timestamp {
    jiff::Timestamp::from_millisecond(1_765_000_000_000).unwrap()
}

struct Engine {
    _dir: tempfile::TempDir,
    path: PathBuf,
    database: Database,
    connection: ConnectionId,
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
        connection,
        account,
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

/// A transaction of the provider's account `account-1`.
fn provided(id: &str, description: &str, pending: bool) -> Transaction {
    Transaction {
        transaction_id: id.to_owned(),
        account_id: "account-1".to_owned(),
        amount: Cents::new(1234),
        date: "2026-12-02".parse().unwrap(),
        authorized_date: None,
        description: BankText::new(description.to_owned()),
        pending,
        pending_transaction_id: None,
    }
}

/// What set each transaction's category, in the order stored: the category, the batch, and the rule.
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

    /// Corrects one category, and returns the batch.
    async fn correct(&self, caller: &Caller, correction: Correction) -> BatchId {
        let request = CorrectRequest {
            correction,
            preview: false,
        };
        correct(&self.database, caller.clone(), request, now())
            .await
            .unwrap()
            .batch
            .unwrap()
    }

    /// Corrects rule `rule` from `expected` to `category`, and returns the batch.
    async fn correct_rule(
        &self,
        caller: &Caller,
        rule: RuleId,
        expected: CategoryId,
        category: CategoryId,
    ) -> BatchId {
        let correction = Correction::Rule {
            rule,
            expected,
            category,
        };
        self.correct(caller, correction).await
    }

    /// Corrects transaction `transaction` from `expected` to `category`, and returns the batch.
    async fn correct_transaction(
        &self,
        caller: &Caller,
        transaction: TransactionId,
        expected: CategoryId,
        category: CategoryId,
    ) -> BatchId {
        let correction = Correction::Transaction {
            transaction,
            expected,
            category,
        };
        self.correct(caller, correction).await
    }

    /// The category of each rule and whether it is in force, in the order made.
    fn rules(&self) -> Vec<(i64, bool)> {
        testing::rules(&self.path)
            .into_iter()
            .map(|rule| (rule.category, rule.in_force))
            .collect()
    }

    async fn undo(
        &self,
        caller: &Caller,
        batch: BatchId,
        preview: bool,
    ) -> Result<Undone, OpError> {
        undo(
            &self.database,
            caller.clone(),
            UndoRequest { batch, preview },
            now(),
        )
        .await
    }

    /// Applies one update from the provider with `added` and `removed`, and returns its batch.
    async fn sync(&self, added: Vec<Transaction>, removed: &[&str]) -> Option<BatchId> {
        let from = testing::connection(&self.path, self.connection).cursor;
        let changes = Changes {
            added,
            modified: vec![],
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
            .unwrap()
            .batch
    }

    /// Imports a file of one row of the purchase `provided` reports, with `description`.
    async fn import(&self, description: &str) {
        let account = self.account;
        let rows = vec![storage::ImportedRow {
            identifier: None,
            posted: "2026-12-02".parse().unwrap(),
            amount: Cents::new(1234),
            description: BankText::new(description.to_owned()),
        }];
        self.database
            .write(
                storage::NewBatch {
                    actor: storage::Actor::Owner,
                    operation: storage::Operation::ImportFile,
                    now: now(),
                },
                storage::Mode::Save,
                move |journal| {
                    journal.import_file(account, "march.csv", storage::Format::Csv, &rows)
                },
            )
            .await
            .unwrap()
            .unwrap();
    }

    /// Whether each transaction is counted, in the order stored.
    fn counted(&self) -> Vec<bool> {
        testing::transactions(&self.path)
            .into_iter()
            .map(|stored| stored.counted)
            .collect()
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

    /// The category of `transaction` and what set it.
    fn category_of(
        &self,
        transaction: TransactionId,
    ) -> (Option<i64>, Option<BatchId>, Option<RuleId>) {
        testing::transactions(&self.path)
            .into_iter()
            .find(|stored| stored.id == transaction)
            .map(|stored| {
                (
                    stored.category,
                    stored.category_set_by,
                    stored.category_set_by_rule,
                )
            })
            .unwrap()
    }

    /// Merges `category` into `into` on a request from `caller` that the owner approves, and returns the batch that applied it.
    async fn merged(&self, caller: &Caller, category: CategoryId, into: CategoryId) -> BatchId {
        let request = EditCategoriesRequest {
            change: Change::Merge,
            category: Some(category),
            into: Some(into),
            name: None,
            kind: None,
            preview: false,
        };
        let id = edit_categories(&self.database, caller.clone(), request, now())
            .await
            .unwrap()
            .id;
        approve_category_request(
            &self.database,
            Caller::Owner,
            AnswerCategoryRequest { id },
            now(),
        )
        .await
        .unwrap()
        .batch
    }

    /// The owner's undo of `batch`.
    async fn owner_undo(&self, batch: BatchId) -> Result<OwnerUndone, OpError> {
        owner_undo(
            &self.database,
            Caller::Owner,
            OwnerUndoRequest { batch },
            now(),
        )
        .await
    }

    fn id_of(&self, description: &str) -> TransactionId {
        testing::transactions(&self.path)
            .into_iter()
            .find(|stored| stored.description == description)
            .unwrap()
            .id
    }
}

fn parsed(text: Option<&String>) -> Option<serde_json::Value> {
    text.map(|text| serde_json::from_str(text).unwrap())
}

#[tokio::test]
async fn undo_restores_each_old_value_in_a_new_agent_batch_with_its_journal_entries() {
    let e = engine();
    let full = e.agent("claude", KeyKind::Full).await;
    let (grocer, diner) = (e.add("GROCER"), e.add("DINER"));
    let classified = e
        .classify(
            &full,
            vec![direct(grocer, GROCERIES), direct(diner, DINING)],
        )
        .await;
    let written = testing::entries(&e.path).len();

    let undone = e.undo(&full, classified, false).await.unwrap();

    let made = undone.batch.unwrap();
    assert!(made > classified);
    assert_eq!(
        undone,
        Undone {
            batch: Some(made),
            preview: false,
            undid: classified,
            restored: 2,
            left: vec![],
        }
    );
    assert_eq!(e.categories(), vec![(None, None, None); 2]);
    let batch = testing::batches(&e.path).pop().unwrap();
    assert_eq!(
        (batch.actor.as_str(), batch.operation.as_str()),
        ("agent", "undo")
    );
    let entries = testing::entries(&e.path);
    assert_eq!(entries.len(), written + 2);
    for (entry, (transaction, category)) in entries[written..]
        .iter()
        .zip([(grocer, GROCERIES), (diner, DINING)])
    {
        assert_eq!(entry.batch, made.0);
        assert_eq!(entry.record, ("transaction_id", transaction.0));
        assert_eq!(entry.field.as_deref(), Some("category"));
        assert_eq!(
            parsed(entry.old.as_ref()),
            Some(json!({"category": category.0, "set_by": {"batch": classified.0}}))
        );
        assert_eq!(entry.new, None);
    }
}

#[tokio::test]
async fn undo_sent_twice_is_refused_the_second_time_naming_the_batch_that_undid_it() {
    let e = engine();
    let full = e.agent("claude", KeyKind::Full).await;
    let grocer = e.add("GROCER");
    let classified = e.classify(&full, vec![direct(grocer, GROCERIES)]).await;
    let first = e.undo(&full, classified, false).await.unwrap();
    let written = testing::entries(&e.path).len();
    let batches = testing::batches(&e.path).len();

    let error = e.undo(&full, classified, false).await.unwrap_err();

    assert!(
        matches!(error, OpError::AlreadyUndone { batch, by } if batch == classified && Some(by) == first.batch),
        "{error:?}"
    );
    assert_eq!(error.code(), "already_undone");
    assert_eq!(testing::entries(&e.path).len(), written);
    assert_eq!(testing::batches(&e.path).len(), batches);
}

#[tokio::test]
async fn a_preview_sent_twice_answers_as_the_undo_would_and_saves_nothing() {
    let e = engine();
    let full = e.agent("claude", KeyKind::Full).await;
    let grocer = e.add("GROCER");
    let classified = e.classify(&full, vec![direct(grocer, GROCERIES)]).await;
    let categories = e.categories();
    let written = testing::entries(&e.path).len();
    let batches = testing::batches(&e.path).len();

    for _ in 0..2 {
        let preview = e.undo(&full, classified, true).await.unwrap();
        assert_eq!(
            preview,
            Undone {
                batch: None,
                preview: true,
                undid: classified,
                restored: 1,
                left: vec![],
            }
        );
        assert_eq!(e.categories(), categories);
        assert_eq!(testing::entries(&e.path).len(), written);
        assert_eq!(testing::batches(&e.path).len(), batches);
    }
    assert!(
        e.undo(&full, classified, false)
            .await
            .unwrap()
            .batch
            .is_some()
    );
}

#[tokio::test]
async fn undoing_a_batch_that_made_a_rule_returns_every_transaction_the_rule_set_to_the_queue() {
    let e = engine();
    let full = e.agent("claude", KeyKind::Full).await;
    let first = e.add("COFFEE SHOP 1");
    let swept = e.add("COFFEE SHOP 2");
    let tea = e.add("TEA HOUSE");
    let made = e
        .classify(&full, vec![merchant(first, DINING, "COFFEE SHOP")])
        .await;
    let direct_batch = e.classify(&full, vec![direct(tea, GROCERIES)]).await;
    // A later sync adds a transaction the rule classifies as it arrives.
    e.sync(vec![provided("t-1", "COFFEE SHOP 3", false)], &[])
        .await
        .unwrap();
    let later = e.id_of("COFFEE SHOP 3");
    let rule = testing::rules(&e.path)[0].id;
    assert_eq!(
        e.categories()[2],
        (Some(GROCERIES.0), Some(direct_batch), None)
    );
    assert_eq!(e.categories()[3], (Some(DINING.0), None, Some(rule)));

    let undone = e.undo(&full, made, false).await.unwrap();

    assert_eq!(undone.restored, 4, "the rule and its three transactions");
    assert!(undone.left.is_empty());
    assert!(!testing::rules(&e.path)[0].in_force);
    for transaction in [first, swept, later] {
        let stored = testing::transactions(&e.path)
            .into_iter()
            .find(|stored| stored.id == transaction)
            .unwrap();
        assert_eq!(stored.category, None, "{transaction:?}");
    }
    assert_eq!(
        e.categories()[2],
        (Some(GROCERIES.0), Some(direct_batch), None)
    );
    let rule_entry = testing::entries(&e.path)
        .into_iter()
        .find(|entry| entry.batch == undone.batch.unwrap().0 && entry.record.0 == "rule_id")
        .unwrap();
    assert_eq!(rule_entry.field.as_deref(), Some("in_force"));
    assert_eq!(parsed(rule_entry.old.as_ref()), Some(json!(true)));
    assert_eq!(parsed(rule_entry.new.as_ref()), Some(json!(false)));
}

#[tokio::test]
async fn undo_of_an_undo_restores_the_batch_and_leaves_and_reports_a_record_changed_since() {
    let e = engine();
    let full = e.agent("claude", KeyKind::Full).await;
    let (grocer, diner) = (e.add("GROCER"), e.add("DINER"));
    let classified = e
        .classify(
            &full,
            vec![direct(grocer, GROCERIES), direct(diner, DINING)],
        )
        .await;
    let first_undo = e
        .undo(&full, classified, false)
        .await
        .unwrap()
        .batch
        .unwrap();
    let again = e.classify(&full, vec![direct(grocer, DINING)]).await;

    let undone = e.undo(&full, first_undo, false).await.unwrap();

    assert_eq!(undone.restored, 1);
    assert_eq!(undone.left, vec![Record::Transaction(grocer)]);
    assert_eq!(
        e.categories(),
        vec![
            (Some(DINING.0), Some(again), None),
            (Some(DINING.0), Some(classified), None),
        ]
    );
    let error = e.undo(&full, first_undo, false).await.unwrap_err();
    assert!(
        matches!(error, OpError::AlreadyUndone { by, .. } if Some(by) == undone.batch),
        "{error:?}"
    );
}

/// The third change an undo of an undo leaves, beside a rule and a carry: a direct correction made since (ADR-0003 decision 5).
#[tokio::test]
async fn undo_of_an_undo_leaves_and_reports_a_transaction_corrected_since() {
    let e = engine();
    let full = e.agent("claude", KeyKind::Full).await;
    let coffee = third(&e);
    let grocer = e.add("GROCER");
    e.classify(&full, vec![direct(grocer, GROCERIES)]).await;
    let corrected = e
        .correct_transaction(&full, grocer, GROCERIES, DINING)
        .await;
    let first_undo = e
        .undo(&full, corrected, false)
        .await
        .unwrap()
        .batch
        .unwrap();
    let again = e
        .correct_transaction(&full, grocer, GROCERIES, coffee)
        .await;
    let batches = testing::batches(&e.path).len();

    let undone = e.undo(&full, first_undo, false).await.unwrap();

    assert_eq!(undone.batch, None);
    assert_eq!(undone.restored, 0);
    assert_eq!(undone.left, vec![Record::Transaction(grocer)]);
    assert_eq!(e.category_of(grocer), (Some(coffee.0), Some(again), None));
    assert_eq!(testing::batches(&e.path).len(), batches);
}

#[tokio::test]
async fn an_undo_that_finds_every_record_changed_since_saves_nothing_and_reports_them() {
    let e = engine();
    let full = e.agent("claude", KeyKind::Full).await;
    let grocer = e.add("GROCER");
    let classified = e.classify(&full, vec![direct(grocer, GROCERIES)]).await;
    let first_undo = e
        .undo(&full, classified, false)
        .await
        .unwrap()
        .batch
        .unwrap();
    let again = e.classify(&full, vec![direct(grocer, DINING)]).await;
    let batches = testing::batches(&e.path).len();

    let undone = e.undo(&full, first_undo, false).await.unwrap();

    assert_eq!(
        undone,
        Undone {
            batch: None,
            preview: false,
            undid: first_undo,
            restored: 0,
            left: vec![Record::Transaction(grocer)],
        }
    );
    assert_eq!(e.categories(), vec![(Some(DINING.0), Some(again), None)]);
    assert_eq!(testing::batches(&e.path).len(), batches);
}

#[tokio::test]
async fn an_agent_undoes_only_a_batch_an_agent_made_by_classify_or_undo() {
    let e = engine();
    let full = e.agent("claude", KeyKind::Full).await;
    let synced = e
        .sync(vec![provided("t-1", "GROCER", false)], &[])
        .await
        .unwrap();
    let owner_batch = testing::classify(&e.path, e.id_of("GROCER"), GROCERIES.0);
    let request = EditCategoriesRequest {
        change: Change::Create,
        category: None,
        into: None,
        name: Some("Pets".to_owned()),
        kind: Some(CategoryKind::Spending),
        preview: false,
    };
    let edit = edit_categories(&e.database, full.clone(), request, now())
        .await
        .unwrap()
        .batch
        .unwrap();
    // Batch 1 created the agent's key, an owner command.
    let key_batch = BatchId(1);
    let categories = e.categories();
    let batches = testing::batches(&e.path).len();

    for refused in [synced, owner_batch, edit, key_batch] {
        let error = e.undo(&full, refused, false).await.unwrap_err();
        assert!(
            matches!(error, OpError::BatchNotUndoable { batch, .. } if batch == refused),
            "{refused:?}: {error:?}"
        );
        assert_eq!(error.code(), "batch_not_undoable");
    }
    let error = e.undo(&full, BatchId(999), false).await.unwrap_err();
    assert!(
        matches!(
            error,
            OpError::BatchNotFound {
                batch: BatchId(999)
            }
        ),
        "{error:?}"
    );
    assert_eq!(e.categories(), categories);
    assert_eq!(testing::batches(&e.path).len(), batches);
}

#[tokio::test]
async fn an_undo_of_a_batch_that_does_not_exist_is_not_found_and_changes_nothing() {
    let e = engine();
    let full = e.agent("claude", KeyKind::Full).await;
    let (grocer, _) = (e.add("GROCER"), e.add("DINER"));
    let last = e.classify(&full, vec![direct(grocer, GROCERIES)]).await;
    let categories = e.categories();
    let entries = testing::entries(&e.path).len();
    let batches = testing::batch_ids(&e.path);
    assert_eq!(batches.last(), Some(&last.0));

    // The next number is the one the undo's own batch takes.
    for unknown in [last.0 + 1, last.0 + 2, 0, -1, i64::MAX] {
        for preview in [false, true] {
            let error = e.undo(&full, BatchId(unknown), preview).await.unwrap_err();
            assert!(
                matches!(error, OpError::BatchNotFound { batch } if batch.0 == unknown),
                "{unknown}, preview {preview}: {error:?}"
            );
            assert_eq!(e.categories(), categories);
            assert_eq!(testing::entries(&e.path).len(), entries);
            assert_eq!(testing::batch_ids(&e.path), batches);
        }
    }
    // The refusals used no number, and the newest batch can still be undone.
    let undone = e.undo(&full, last, false).await.unwrap();
    assert_eq!(undone.batch, Some(BatchId(last.0 + 1)));
}

#[tokio::test]
async fn only_a_full_key_undoes() {
    let e = engine();
    let full = e.agent("claude", KeyKind::Full).await;
    let grocer = e.add("GROCER");
    let classified = e.classify(&full, vec![direct(grocer, GROCERIES)]).await;
    let reader = e.agent("reader", KeyKind::ReadOnly).await;
    let sorter = e.agent("sorter", KeyKind::Sorter).await;
    for caller in [reader, sorter, Caller::Owner] {
        let error = e.undo(&caller, classified, false).await.unwrap_err();
        assert!(
            matches!(error, OpError::NotAllowed),
            "{caller:?}: {error:?}"
        );
        // Refused before the batch is read: an unknown batch answers the same.
        let error = e.undo(&caller, BatchId(999), false).await.unwrap_err();
        assert!(
            matches!(error, OpError::NotAllowed),
            "{caller:?}: {error:?}"
        );
    }
    assert_eq!(e.categories()[0].0, Some(GROCERIES.0));
}

#[tokio::test]
async fn one_full_key_undoes_a_batch_another_full_key_made() {
    let e = engine();
    let first = e.agent("claude", KeyKind::Full).await;
    let second = e.agent("codex", KeyKind::Full).await;
    let grocer = e.add("GROCER");
    let classified = e.classify(&first, vec![direct(grocer, GROCERIES)]).await;
    assert_eq!(
        e.undo(&second, classified, false).await.unwrap().restored,
        1
    );
}

#[tokio::test]
async fn the_undo_of_an_undo_that_took_a_rule_out_of_force_is_refused_and_changes_nothing() {
    let e = engine();
    let full = e.agent("claude", KeyKind::Full).await;
    let first = e.add("COFFEE SHOP 1");
    let made = e
        .classify(&full, vec![merchant(first, DINING, "COFFEE SHOP")])
        .await;
    let first_undo = e.undo(&full, made, false).await.unwrap().batch.unwrap();
    let categories = e.categories();
    let batches = testing::batches(&e.path).len();

    let error = e.undo(&full, first_undo, false).await.unwrap_err();

    assert!(
        matches!(error, OpError::BatchNotUndoable { batch, .. } if batch == first_undo),
        "{error:?}"
    );
    assert!(!testing::rules(&e.path)[0].in_force);
    assert_eq!(e.categories(), categories);
    assert_eq!(testing::batches(&e.path).len(), batches);
}

#[tokio::test]
async fn an_undo_that_would_restore_a_category_merged_since_is_refused_naming_the_merge_until_the_owner_undoes_it()
 {
    let e = engine();
    let full = e.agent("claude", KeyKind::Full).await;
    let pets = CategoryId(testing::add_spending_category(&e.path, "Pets"));
    let grocer = e.add("PET STORE");
    let classified = e.classify(&full, vec![direct(grocer, pets)]).await;
    let first_undo = e
        .undo(&full, classified, false)
        .await
        .unwrap()
        .batch
        .unwrap();
    let merge = e.merged(&full, pets, GROCERIES).await;
    let batches = testing::batches(&e.path).len();

    for preview in [true, false] {
        let error = e.undo(&full, first_undo, preview).await.unwrap_err();
        assert_eq!(error.code(), "category_merged");
        assert!(
            matches!(error, OpError::CategoryMerged { category, merge: by } if category == pets && by == merge),
            "{error:?}"
        );
    }
    assert_eq!(e.categories(), vec![(None, None, None)]);
    assert_eq!(testing::batches(&e.path).len(), batches);

    e.owner_undo(merge).await.unwrap();
    e.undo(&full, first_undo, false).await.unwrap();
    assert_eq!(e.categories(), vec![(Some(pets.0), Some(classified), None)]);
}

#[tokio::test]
async fn undo_follows_a_pending_transaction_to_its_posted_version() {
    let e = engine();
    let full = e.agent("claude", KeyKind::Full).await;
    e.sync(vec![provided("p-1", "CAFE", true)], &[])
        .await
        .unwrap();
    let pending = e.id_of("CAFE");
    let classified = e.classify(&full, vec![direct(pending, DINING)]).await;
    let mut posted = provided("t-1", "CAFE POSTED", false);
    posted.pending_transaction_id = Some("p-1".to_owned());
    e.sync(vec![posted], &["p-1"]).await.unwrap();
    let posted = e.id_of("CAFE POSTED");
    assert_eq!(e.categories()[1], (Some(DINING.0), Some(classified), None));

    let undone = e.undo(&full, classified, false).await.unwrap();

    assert_eq!(undone.restored, 2);
    assert!(undone.left.is_empty());
    assert_eq!(e.categories(), vec![(None, None, None); 2]);
    let entry = testing::entries(&e.path)
        .into_iter()
        .rfind(|entry| entry.record == ("transaction_id", posted.0))
        .unwrap();
    assert_eq!(entry.batch, undone.batch.unwrap().0);
    assert_eq!(entry.new, None);
}

#[tokio::test]
async fn undo_follows_a_category_a_moved_link_carried_to_the_copy_that_stays_counted() {
    let e = engine();
    let full = e.agent("claude", KeyKind::Full).await;
    e.sync(
        vec![
            provided("p-1", "CAFE", false),
            provided("p-2", "CAFE 2", false),
        ],
        &[],
    )
    .await
    .unwrap();
    e.import("CAFE").await;
    let second = e.id_of("CAFE 2");
    let classified = e.classify(&full, vec![direct(second, DINING)]).await;
    e.sync(vec![], &["p-1"]).await.unwrap();
    assert_eq!(
        e.categories(),
        vec![(Some(DINING.0), Some(classified), None); 2]
    );

    let undone = e.undo(&full, classified, false).await.unwrap();

    assert_eq!(undone.restored, 2);
    assert!(undone.left.is_empty());
    assert_eq!(e.categories(), vec![(None, None, None); 2]);
}

/// A posted purchase a file also reports, then a pending one classified by an agent, and the batch of that classify.
async fn pending_classified_beside_a_purchase_a_file_reports(e: &Engine, full: &Caller) -> BatchId {
    e.sync(
        vec![
            provided("p-1", "CAFE", false),
            provided("p-2", "CAFE PENDING", true),
        ],
        &[],
    )
    .await
    .unwrap();
    e.import("CAFE").await;
    let pending = e.id_of("CAFE PENDING");
    e.classify(full, vec![direct(pending, DINING)]).await
}

/// The posted version of the pending purchase `p-2`, sent by the provider as `p-3`.
fn posted_version() -> Transaction {
    let mut posted = provided("p-3", "CAFE POSTED", false);
    posted.pending_transaction_id = Some("p-2".to_owned());
    posted
}

#[tokio::test]
async fn undo_follows_a_category_carried_twice_to_the_copy_that_stays_counted() {
    let e = engine();
    let full = e.agent("claude", KeyKind::Full).await;
    let classified = pending_classified_beside_a_purchase_a_file_reports(&e, &full).await;
    e.sync(vec![posted_version()], &["p-2"]).await.unwrap();
    e.sync(vec![], &["p-1"]).await.unwrap();
    assert_eq!(e.counted(), [true, false, false]);
    assert_eq!(
        e.categories(),
        vec![(Some(DINING.0), Some(classified), None); 3],
        "the pending category carried to the posted version, then to the copy that stays counted"
    );

    let undone = e.undo(&full, classified, false).await.unwrap();

    assert_eq!(undone.restored, 3);
    assert!(undone.left.is_empty());
    assert_eq!(e.categories(), vec![(None, None, None); 3]);
}

#[tokio::test]
async fn a_pending_category_carried_in_the_update_that_removes_the_purchase_reaches_the_counted_copy()
 {
    let e = engine();
    let full = e.agent("claude", KeyKind::Full).await;
    let classified = pending_classified_beside_a_purchase_a_file_reports(&e, &full).await;
    e.sync(vec![posted_version()], &["p-1", "p-2"])
        .await
        .unwrap();
    assert_eq!(
        e.counted(),
        [true, false],
        "the posted version links to the copy the file reports, and no new transaction is added"
    );
    assert_eq!(
        e.categories(),
        vec![(Some(DINING.0), Some(classified), None); 2],
        "the counted copy holds the category the update carried"
    );

    let undone = e.undo(&full, classified, false).await.unwrap();

    assert_eq!(undone.restored, 2);
    assert!(undone.left.is_empty());
    assert_eq!(e.categories(), vec![(None, None, None); 2]);
}

#[tokio::test]
async fn a_posted_version_whose_category_changed_since_is_left_and_reported() {
    let e = engine();
    let full = e.agent("claude", KeyKind::Full).await;
    e.sync(vec![provided("p-1", "CAFE", true)], &[])
        .await
        .unwrap();
    let pending = e.id_of("CAFE");
    let classified = e.classify(&full, vec![direct(pending, DINING)]).await;
    let mut posted = provided("t-1", "CAFE POSTED", false);
    posted.pending_transaction_id = Some("p-1".to_owned());
    e.sync(vec![posted], &["p-1"]).await.unwrap();
    let posted = e.id_of("CAFE POSTED");
    let changed = testing::classify(&e.path, posted, GROCERIES.0);

    let undone = e.undo(&full, classified, false).await.unwrap();

    assert_eq!(undone.restored, 1);
    assert_eq!(undone.left, vec![Record::Transaction(posted)]);
    assert_eq!(
        e.categories(),
        vec![(None, None, None), (Some(GROCERIES.0), Some(changed), None)]
    );
}

/// A pending purchase `p-1`, then its posted version `t-1` that replaces it, sent in one update.
async fn post_the_pending_purchase(e: &Engine) -> TransactionId {
    let mut posted = provided("t-1", "CAFE POSTED", false);
    posted.pending_transaction_id = Some("p-1".to_owned());
    e.sync(vec![posted], &["p-1"]).await.unwrap();
    e.id_of("CAFE POSTED")
}

#[tokio::test]
async fn undoing_a_correction_keeps_the_restored_category_following_its_pending_transaction() {
    let e = engine();
    let full = e.agent("claude", KeyKind::Full).await;
    e.sync(vec![provided("p-1", "CAFE", true)], &[])
        .await
        .unwrap();
    let pending = e.id_of("CAFE");
    let classified = e.classify(&full, vec![direct(pending, DINING)]).await;
    let corrected = e
        .correct_transaction(&full, pending, DINING, GROCERIES)
        .await;
    post_the_pending_purchase(&e).await;
    assert_eq!(
        e.categories(),
        vec![(Some(GROCERIES.0), Some(corrected), None); 2]
    );

    let undone = e.undo(&full, corrected, false).await.unwrap();
    assert_eq!((undone.restored, undone.left.len()), (2, 0));
    assert_eq!(
        e.categories(),
        vec![(Some(DINING.0), Some(classified), None); 2],
        "the posted version gets the category the undo restores on its pending version"
    );

    let undone = e.undo(&full, classified, false).await.unwrap();
    assert_eq!((undone.restored, undone.left.len()), (2, 0));
    assert_eq!(
        e.categories(),
        vec![(None, None, None); 2],
        "undoing the first batch reaches the posted version too"
    );
}

#[tokio::test]
async fn after_a_chain_of_three_undos_undoing_the_first_batch_still_reaches_the_posted_version() {
    let e = engine();
    let full = e.agent("claude", KeyKind::Full).await;
    e.sync(vec![provided("p-1", "CAFE", true)], &[])
        .await
        .unwrap();
    let pending = e.id_of("CAFE");
    let classified = e.classify(&full, vec![direct(pending, DINING)]).await;
    let corrected = e
        .correct_transaction(&full, pending, DINING, GROCERIES)
        .await;
    post_the_pending_purchase(&e).await;
    let mut target = corrected;
    for expected in [DINING, GROCERIES, DINING] {
        let undone = e.undo(&full, target, false).await.unwrap();
        assert_eq!((undone.restored, undone.left.len()), (2, 0));
        assert_eq!(e.categories()[0].0, e.categories()[1].0);
        assert_eq!(e.categories()[1].0, Some(expected.0));
        target = undone.batch.unwrap();
    }

    let undone = e.undo(&full, classified, false).await.unwrap();

    assert_eq!((undone.restored, undone.left.len()), (2, 0));
    assert_eq!(
        e.categories(),
        vec![(None, None, None); 2],
        "the posted version holds no category the undone first batch set"
    );
}

#[tokio::test]
async fn undoing_an_undo_never_reaches_a_posted_version_the_undone_batch_never_set() {
    let e = engine();
    let full = e.agent("claude", KeyKind::Full).await;
    e.sync(vec![provided("p-1", "CAFE", true)], &[])
        .await
        .unwrap();
    let pending = e.id_of("CAFE");
    e.classify(&full, vec![merchant(pending, DINING, "CAFE")])
        .await;
    let rule = RuleId(1);
    post_the_pending_purchase(&e).await;
    let corrected = e
        .correct_transaction(&full, pending, DINING, GROCERIES)
        .await;
    let undone = e.undo(&full, corrected, false).await.unwrap();
    let undo = undone.batch.unwrap();
    assert_eq!(
        e.categories(),
        vec![(Some(DINING.0), None, Some(rule)); 2],
        "the posted version kept the category its rule carried; the correction never reached it"
    );

    let undone = e.undo(&full, undo, false).await.unwrap();

    assert_eq!((undone.restored, undone.left.len()), (1, 0));
    assert_eq!(
        e.categories(),
        vec![
            (Some(GROCERIES.0), Some(corrected), None),
            (Some(DINING.0), None, Some(rule))
        ],
        "the undo of the undo changes only what that undo changed"
    );
}

#[tokio::test]
async fn an_undo_never_reaches_a_transaction_through_a_carry_that_an_earlier_undo_reversed() {
    let e = engine();
    let full = e.agent("claude", KeyKind::Full).await;
    e.sync(
        vec![
            provided("p-1", "CAFE", false),
            provided("p-2", "CAFE 2", false),
        ],
        &[],
    )
    .await
    .unwrap();
    e.import("CAFE").await;
    let (kept, copy) = (e.id_of("CAFE"), e.id_of("CAFE 2"));
    let first = e.classify(&full, vec![direct(copy, DINING)]).await;
    e.sync(vec![], &["p-1"]).await.unwrap();
    e.undo(&full, first, false).await.unwrap();
    assert_eq!(e.categories(), vec![(None, None, None); 2]);
    let other = e.classify(&full, vec![direct(kept, DINING)]).await;
    // A file of two rows links the copy the moved link left, so it is counted and waits in the queue again.
    let account = e.account;
    let rows: Vec<_> = (0..2)
        .map(|_| storage::ImportedRow {
            identifier: None,
            posted: "2026-12-02".parse().unwrap(),
            amount: Cents::new(1234),
            description: BankText::new("CAFE".to_owned()),
        })
        .collect();
    let owner = storage::NewBatch {
        actor: storage::Actor::Owner,
        operation: storage::Operation::ImportFile,
        now: now(),
    };
    e.database
        .write(owner, storage::Mode::Save, move |journal| {
            journal.import_file(account, "april.csv", storage::Format::Csv, &rows)
        })
        .await
        .unwrap()
        .unwrap();
    let third = e.classify(&full, vec![direct(copy, DINING)]).await;

    let undone = e.undo(&full, third, false).await.unwrap();

    assert_eq!((undone.restored, undone.left.len()), (1, 0));
    assert_eq!(
        e.categories(),
        vec![(Some(DINING.0), Some(other), None), (None, None, None)],
        "the copy that stays, set by another batch since, is never reached"
    );
}

#[test]
fn the_undo_request_names_one_batch_and_refuses_an_unknown_field() {
    let request: UndoRequest = serde_json::from_value(json!({"batch": 4})).unwrap();
    assert_eq!(request.batch, BatchId(4));
    assert!(!request.preview);
    assert!(serde_json::from_value::<UndoRequest>(json!({})).is_err());
    assert!(serde_json::from_value::<UndoRequest>(json!({"batch": 4, "last": true})).is_err());
}

#[test]
fn the_answer_names_each_left_record_by_its_identifier() {
    let answer = Undone {
        batch: Some(BatchId(7)),
        preview: false,
        undid: BatchId(5),
        restored: 1,
        left: vec![
            Record::Transaction(TransactionId(3)),
            Record::Rule(RuleId(2)),
        ],
    };
    assert_eq!(
        serde_json::to_value(answer).unwrap(),
        json!({
            "batch": 7,
            "preview": false,
            "undid": 5,
            "restored": 1,
            "left": [{"transaction": 3}, {"rule": 2}],
        })
    );
}

/// A third spending category, for corrections.
fn third(e: &Engine) -> CategoryId {
    CategoryId(testing::add_spending_category(&e.path, "Coffee"))
}

#[tokio::test]
async fn undoing_a_rule_correction_moves_back_every_transaction_the_rule_still_sets() {
    let e = engine();
    let full = e.agent("claude", KeyKind::Full).await;
    let coffee = third(&e);
    let first = e.add("COFFEE SHOP 1");
    e.classify(&full, vec![merchant(first, GROCERIES, "COFFEE SHOP")])
        .await;
    let rule = testing::rules(&e.path)[0].id;
    let corrected = e.correct_rule(&full, rule, GROCERIES, DINING).await;
    // A later sync adds two transactions the rule classifies as DINING; one is then corrected by hand.
    e.sync(
        vec![
            provided("t-1", "COFFEE SHOP 2", false),
            provided("t-2", "COFFEE SHOP 3", false),
        ],
        &[],
    )
    .await
    .unwrap();
    let (synced, hand) = (e.id_of("COFFEE SHOP 2"), e.id_of("COFFEE SHOP 3"));
    assert_eq!(e.categories()[1], (Some(DINING.0), None, Some(rule)));
    let by_hand = e.correct_transaction(&full, hand, DINING, coffee).await;

    let undone = e.undo(&full, corrected, false).await.unwrap();

    assert_eq!(
        undone.restored, 3,
        "the rule, its first and its synced transaction"
    );
    // The hand-corrected transaction is no record of the batch: no longer set by the rule, it is out of the undo's reach.
    assert!(undone.left.is_empty());
    assert_eq!(e.rules(), vec![(GROCERIES.0, true)]);
    assert_eq!(
        e.categories(),
        vec![
            (Some(GROCERIES.0), None, Some(rule)),
            (Some(GROCERIES.0), None, Some(rule)),
            (Some(coffee.0), Some(by_hand), None),
        ]
    );
    let batch = undone.batch.unwrap().0;
    let entries: Vec<_> = testing::entries(&e.path)
        .into_iter()
        .filter(|entry| entry.batch == batch)
        .collect();
    assert_eq!(entries[0].record, ("rule_id", rule.0));
    assert_eq!(entries[0].field.as_deref(), Some("category"));
    assert_eq!(
        parsed(entries[0].old.as_ref()),
        Some(json!({"category": DINING.0}))
    );
    assert_eq!(
        parsed(entries[0].new.as_ref()),
        Some(json!({"category": GROCERIES.0}))
    );
    let moved: Vec<_> = entries[1..].iter().map(|entry| entry.record.1).collect();
    assert_eq!(moved, vec![first.0, synced.0]);
    let error = e.undo(&full, corrected, false).await.unwrap_err();
    assert!(matches!(error, OpError::AlreadyUndone { .. }), "{error:?}");
}

#[tokio::test]
async fn a_rule_corrected_again_since_is_left_with_its_transactions_and_reported() {
    let e = engine();
    let full = e.agent("claude", KeyKind::Full).await;
    let coffee = third(&e);
    let first = e.add("COFFEE SHOP 1");
    e.classify(&full, vec![merchant(first, GROCERIES, "COFFEE SHOP")])
        .await;
    let rule = testing::rules(&e.path)[0].id;
    let corrected = e.correct_rule(&full, rule, GROCERIES, DINING).await;
    e.sync(vec![provided("t-1", "COFFEE SHOP 2", false)], &[])
        .await
        .unwrap();
    let synced = e.id_of("COFFEE SHOP 2");
    e.correct_rule(&full, rule, DINING, coffee).await;
    let categories = e.categories();
    let batches = testing::batches(&e.path).len();

    let undone = e.undo(&full, corrected, false).await.unwrap();

    assert_eq!(
        undone.batch, None,
        "nothing was restored, so nothing is saved"
    );
    assert_eq!(undone.restored, 0);
    assert_eq!(
        undone.left,
        vec![
            Record::Rule(rule),
            Record::Transaction(first),
            Record::Transaction(synced),
        ]
    );
    assert_eq!(e.rules(), vec![(coffee.0, true)]);
    assert_eq!(e.categories(), categories);
    assert_eq!(testing::batches(&e.path).len(), batches);
}

#[tokio::test]
async fn a_rule_corrected_away_and_back_since_is_left_as_changed_since() {
    let e = engine();
    let full = e.agent("claude", KeyKind::Full).await;
    let coffee = third(&e);
    let first = e.add("COFFEE SHOP 1");
    e.classify(&full, vec![merchant(first, GROCERIES, "COFFEE SHOP")])
        .await;
    let rule = testing::rules(&e.path)[0].id;
    let corrected = e.correct_rule(&full, rule, GROCERIES, DINING).await;
    e.correct_rule(&full, rule, DINING, coffee).await;
    let back = e.correct_rule(&full, rule, coffee, DINING).await;

    let undone = e.undo(&full, corrected, false).await.unwrap();

    assert_eq!(undone.batch, None);
    assert_eq!(
        undone.left,
        vec![Record::Rule(rule), Record::Transaction(first)]
    );
    assert_eq!(e.rules(), vec![(DINING.0, true)]);
    // The batch that last changed the rule undoes it.
    let undone = e.undo(&full, back, false).await.unwrap();
    assert_eq!(undone.restored, 2);
    assert_eq!(e.rules(), vec![(coffee.0, true)]);
    assert_eq!(e.categories()[0], (Some(coffee.0), None, Some(rule)));
}

#[tokio::test]
async fn the_undo_of_a_batch_that_made_a_rule_corrected_since_waits_for_the_correction_to_be_undone()
 {
    let e = engine();
    let full = e.agent("claude", KeyKind::Full).await;
    let first = e.add("COFFEE SHOP 1");
    let grocer = e.add("GROCER");
    let made = e
        .classify(
            &full,
            vec![
                merchant(first, GROCERIES, "COFFEE SHOP"),
                direct(grocer, GROCERIES),
            ],
        )
        .await;
    let rule = testing::rules(&e.path)[0].id;
    let corrected = e.correct_rule(&full, rule, GROCERIES, DINING).await;
    let categories = e.categories();
    let batches = testing::batches(&e.path).len();

    let error = e.undo(&full, made, false).await.unwrap_err();

    assert!(
        matches!(error, OpError::BatchNotUndoable { batch, .. } if batch == made),
        "{error:?}"
    );
    assert_eq!(e.rules(), vec![(DINING.0, true)]);
    assert_eq!(e.categories(), categories);
    assert_eq!(testing::batches(&e.path).len(), batches);

    e.undo(&full, corrected, false).await.unwrap();
    let undone = e.undo(&full, made, false).await.unwrap();
    assert_eq!(undone.restored, 3, "the rule and both transactions");
    assert_eq!(e.rules(), vec![(GROCERIES.0, false)]);
    assert_eq!(e.categories(), vec![(None, None, None); 2]);
}

#[tokio::test]
async fn undoing_a_transaction_correction_gives_back_the_category_its_rule_set() {
    let e = engine();
    let full = e.agent("claude", KeyKind::Full).await;
    let first = e.add("COFFEE SHOP 1");
    let second = e.add("COFFEE SHOP 2");
    e.classify(&full, vec![merchant(first, GROCERIES, "COFFEE SHOP")])
        .await;
    let rule = testing::rules(&e.path)[0].id;
    let corrected = e
        .correct_transaction(&full, second, GROCERIES, DINING)
        .await;
    assert_eq!(e.categories()[1], (Some(DINING.0), Some(corrected), None));

    let undone = e.undo(&full, corrected, false).await.unwrap();

    assert_eq!(undone.restored, 1);
    assert_eq!(e.categories()[1], (Some(GROCERIES.0), None, Some(rule)));
}

#[tokio::test]
async fn a_transaction_whose_rule_has_another_category_since_is_left_and_reported() {
    let e = engine();
    let full = e.agent("claude", KeyKind::Full).await;
    let coffee = third(&e);
    let first = e.add("COFFEE SHOP 1");
    let second = e.add("COFFEE SHOP 2");
    e.classify(&full, vec![merchant(first, GROCERIES, "COFFEE SHOP")])
        .await;
    let rule = testing::rules(&e.path)[0].id;
    let corrected = e
        .correct_transaction(&full, second, GROCERIES, DINING)
        .await;
    e.correct_rule(&full, rule, GROCERIES, coffee).await;
    let categories = e.categories();

    let undone = e.undo(&full, corrected, false).await.unwrap();

    assert_eq!(undone.batch, None);
    assert_eq!(undone.left, vec![Record::Transaction(second)]);
    assert_eq!(e.categories(), categories);
}

/// ADR-0003 decision 5: a transaction whose old category was set by a rule that a merge re-pointed since is left and reported, as for any rule with another category since. The undo never gives it the merged category, so it is not refused with `category_merged`.
#[tokio::test]
async fn a_transaction_whose_rule_a_merge_re_pointed_since_is_left_and_reported_and_the_undo_is_not_refused()
 {
    let e = engine();
    let full = e.agent("claude", KeyKind::Full).await;
    let coffee = third(&e);
    let first = e.add("COFFEE SHOP 1");
    let second = e.add("COFFEE SHOP 2");
    e.classify(&full, vec![merchant(first, coffee, "COFFEE SHOP")])
        .await;
    let rule = testing::rules(&e.path)[0].id;
    let corrected = e.correct_transaction(&full, second, coffee, DINING).await;
    e.merged(&full, coffee, GROCERIES).await;
    let categories = e.categories();
    let batches = testing::batches(&e.path).len();

    for preview in [true, false] {
        let undone = e.undo(&full, corrected, preview).await.unwrap();
        assert_eq!(
            undone.batch, None,
            "nothing was restored, so nothing is saved"
        );
        assert_eq!(undone.restored, 0);
        assert_eq!(undone.left, vec![Record::Transaction(second)]);
    }
    assert_eq!(e.rules(), vec![(GROCERIES.0, true)]);
    assert_eq!(
        categories,
        vec![
            (Some(GROCERIES.0), None, Some(rule)),
            (Some(DINING.0), Some(corrected), None),
        ]
    );
    assert_eq!(e.categories(), categories);
    assert_eq!(testing::batches(&e.path).len(), batches);
}

/// ADR-0004 decision 5: a transaction whose old category was set by a rule out of force refuses the undo for the rule, even where that category was merged away since, because undoing the merge would not clear the refusal.
#[tokio::test]
async fn a_rule_out_of_force_refuses_the_undo_before_a_category_merged_since_does() {
    let e = engine();
    let full = e.agent("claude", KeyKind::Full).await;
    let coffee = third(&e);
    let first = e.add("COFFEE SHOP 1");
    let second = e.add("COFFEE SHOP 2");
    e.classify(&full, vec![merchant(first, coffee, "COFFEE SHOP")])
        .await;
    let rule = testing::rules(&e.path)[0].id;
    let corrected = e.correct_transaction(&full, second, coffee, DINING).await;
    testing::undo_rule(&e.path, rule);
    e.merged(&full, coffee, GROCERIES).await;
    let categories = e.categories();
    let batches = testing::batches(&e.path).len();

    let error = e.undo(&full, corrected, false).await.unwrap_err();

    assert!(
        matches!(error, OpError::BatchNotUndoable { batch, reason } if batch == corrected && reason.contains("no longer in force")),
        "{error:?}"
    );
    assert_eq!(e.categories(), categories);
    assert_eq!(testing::batches(&e.path).len(), batches);
}

#[tokio::test]
async fn the_undo_of_an_undo_of_a_rule_correction_applies_the_correction_again() {
    let e = engine();
    let full = e.agent("claude", KeyKind::Full).await;
    let first = e.add("COFFEE SHOP 1");
    e.classify(&full, vec![merchant(first, GROCERIES, "COFFEE SHOP")])
        .await;
    let rule = testing::rules(&e.path)[0].id;
    let corrected = e.correct_rule(&full, rule, GROCERIES, DINING).await;
    let first_undo = e
        .undo(&full, corrected, false)
        .await
        .unwrap()
        .batch
        .unwrap();

    let undone = e.undo(&full, first_undo, false).await.unwrap();

    assert_eq!(undone.restored, 2);
    assert_eq!(e.rules(), vec![(DINING.0, true)]);
    assert_eq!(e.categories(), vec![(Some(DINING.0), None, Some(rule))]);
}

#[tokio::test]
async fn an_undo_never_changes_a_rule_out_of_force() {
    let e = engine();
    let full = e.agent("claude", KeyKind::Full).await;
    let first = e.add("COFFEE SHOP 1");
    let made = e
        .classify(&full, vec![merchant(first, GROCERIES, "COFFEE SHOP")])
        .await;
    let rule = testing::rules(&e.path)[0].id;
    let corrected = e.correct_rule(&full, rule, GROCERIES, DINING).await;
    let first_undo = e
        .undo(&full, corrected, false)
        .await
        .unwrap()
        .batch
        .unwrap();
    e.undo(&full, made, false).await.unwrap();

    let undone = e.undo(&full, first_undo, false).await.unwrap();

    assert_eq!(undone.batch, None);
    assert_eq!(
        undone.left,
        vec![Record::Rule(rule), Record::Transaction(first)]
    );
    assert_eq!(e.rules(), vec![(GROCERIES.0, false)]);
    assert_eq!(e.categories(), vec![(None, None, None)]);
}

#[tokio::test]
async fn an_undo_that_would_give_a_rule_a_category_merged_since_is_refused_naming_the_merge_until_the_owner_undoes_it()
 {
    let e = engine();
    let full = e.agent("claude", KeyKind::Full).await;
    let coffee = third(&e);
    let first = e.add("COFFEE SHOP 1");
    e.classify(&full, vec![merchant(first, coffee, "COFFEE SHOP")])
        .await;
    let rule = testing::rules(&e.path)[0].id;
    let corrected = e.correct_rule(&full, rule, coffee, DINING).await;
    let merge = e.merged(&full, coffee, GROCERIES).await;
    let categories = e.categories();
    let batches = testing::batches(&e.path).len();

    let error = e.undo(&full, corrected, false).await.unwrap_err();

    assert!(
        matches!(error, OpError::CategoryMerged { category, merge: by } if category == coffee && by == merge),
        "{error:?}"
    );
    assert!(
        error.to_string().contains(&format!("batch {}", merge.0)),
        "{error}"
    );
    assert!(error.hint().contains("--owner"), "{}", error.hint());
    assert_eq!(e.rules(), vec![(DINING.0, true)]);
    assert_eq!(e.categories(), categories);
    assert_eq!(testing::batches(&e.path).len(), batches);

    e.owner_undo(merge).await.unwrap();
    e.undo(&full, corrected, false).await.unwrap();
    assert_eq!(e.rules(), vec![(coffee.0, true)]);
    assert_eq!(e.categories(), vec![(Some(coffee.0), None, Some(rule))]);
}

#[tokio::test]
async fn the_undo_of_a_batch_that_made_a_rule_a_merge_re_pointed_since_waits_for_the_owner_to_undo_the_merge()
 {
    let e = engine();
    let full = e.agent("claude", KeyKind::Full).await;
    let coffee = third(&e);
    let first = e.add("COFFEE SHOP 1");
    let made = e
        .classify(&full, vec![merchant(first, coffee, "COFFEE SHOP")])
        .await;
    let merge = e.merged(&full, coffee, DINING).await;
    let categories = e.categories();
    let batches = testing::batches(&e.path).len();

    let error = e.undo(&full, made, false).await.unwrap_err();

    // Undoing the batch gives no rule and no transaction the merged category: it takes the rule out of force. The merge depends on the rule it re-pointed, so the undo is refused as for any later change to the rule's category.
    assert!(
        matches!(error, OpError::BatchNotUndoable { batch, reason } if batch == made && reason == crate::storage::RULE_CHANGED),
        "{error:?}"
    );
    assert_eq!(e.rules(), vec![(DINING.0, true)]);
    assert_eq!(e.categories(), categories);
    assert_eq!(testing::batches(&e.path).len(), batches);

    e.owner_undo(merge).await.unwrap();
    e.undo(&full, made, false).await.unwrap();
    assert_eq!(e.rules(), vec![(coffee.0, false)]);
    assert_eq!(e.categories(), vec![(None, None, None)]);
}

/// Each counted transaction's total by category, and the grand total of every counted transaction, categorized or not.
fn totals(e: &Engine) -> (std::collections::BTreeMap<i64, i64>, i64) {
    let grand = testing::transactions(&e.path)
        .iter()
        .filter(|stored| stored.counted)
        .map(|stored| stored.amount)
        .sum();
    (testing::counted_totals(&e.path).0, grand)
}

#[tokio::test]
async fn the_owner_undoes_an_approved_merge_and_every_total_adds_up_to_the_same_sum() {
    let e = engine();
    let full = e.agent("claude", KeyKind::Full).await;
    // A is Coffee, merged into B, Dining out; C is Groceries.
    let coffee = third(&e);
    let by_rule = e.add("COFFEE SHOP 1");
    let beans = testing::add_amount(&e.path, e.account, 500, "posted");
    let tea = testing::add_amount(&e.path, e.account, 700, "posted");
    let unreported = testing::add_amount(&e.path, e.account, 700, "posted");
    let diner = testing::add_amount(&e.path, e.account, 2_000, "posted");
    e.sync(vec![provided("p-1", "CAFE", true)], &[])
        .await
        .unwrap();
    let pending = e.id_of("CAFE");
    let classified = e
        .classify(
            &full,
            vec![
                merchant(by_rule, coffee, "COFFEE SHOP"),
                direct(beans, coffee),
                direct(tea, coffee),
                direct(unreported, coffee),
                direct(pending, coffee),
                direct(diner, DINING),
            ],
        )
        .await;
    testing::end_links(&e.path, unreported);
    let rule = testing::rules(&e.path)[0].id;
    assert_eq!(
        totals(&e),
        ([(DINING.0, 2_000), (coffee.0, 2_434)].into(), 4_434)
    );

    let merge = e.merged(&full, coffee, DINING).await;
    assert_eq!(totals(&e), ([(DINING.0, 4_434)].into(), 4_434));

    // The pending purchase posts, a sync adds two transactions the rule classifies as B, an agent corrects one of them and a transaction the merge moved to C, and a new transaction is classified into B.
    let posted = post_the_pending_purchase(&e).await;
    e.sync(
        vec![
            provided("t-2", "COFFEE SHOP 2", false),
            provided("t-3", "COFFEE SHOP 3", false),
        ],
        &[],
    )
    .await
    .unwrap();
    let (synced, hand) = (e.id_of("COFFEE SHOP 2"), e.id_of("COFFEE SHOP 3"));
    assert_eq!(e.category_of(synced), (Some(DINING.0), None, Some(rule)));
    let corrected = e.correct_transaction(&full, beans, DINING, GROCERIES).await;
    let by_hand = e.correct_transaction(&full, hand, DINING, GROCERIES).await;
    let bistro = testing::add_amount(&e.path, e.account, 300, "posted");
    let later = e.classify(&full, vec![direct(bistro, DINING)]).await;
    assert_eq!(
        totals(&e),
        ([(GROCERIES.0, 1_734), (DINING.0, 6_702)].into(), 8_436)
    );

    let undone = e.owner_undo(merge).await.unwrap();

    assert_eq!(undone.left, vec![Record::Transaction(beans)]);
    assert_eq!(
        undone.restored, 8,
        "the category, the rule, the two transactions the rule sets, the two direct ones, the pending one and its posted version"
    );
    assert_eq!(
        totals(&e),
        (
            [(GROCERIES.0, 1_734), (DINING.0, 2_300), (coffee.0, 4_402)].into(),
            8_436
        )
    );
    assert_eq!(
        testing::folded_names(&e.path)[usize::try_from(coffee.0 - 1).unwrap()].2,
        None
    );
    assert_eq!(e.rules(), vec![(coffee.0, true)]);
    for (transaction, category) in [
        (by_rule, (Some(coffee.0), None, Some(rule))),
        (synced, (Some(coffee.0), None, Some(rule))),
        (tea, (Some(coffee.0), Some(classified), None)),
        (unreported, (Some(coffee.0), Some(classified), None)),
        (pending, (Some(coffee.0), Some(classified), None)),
        (posted, (Some(coffee.0), Some(classified), None)),
        (beans, (Some(GROCERIES.0), Some(corrected), None)),
        (hand, (Some(GROCERIES.0), Some(by_hand), None)),
        (diner, (Some(DINING.0), Some(classified), None)),
        (bistro, (Some(DINING.0), Some(later), None)),
    ] {
        assert_eq!(e.category_of(transaction), category, "{transaction:?}");
    }
    let error = e.owner_undo(merge).await.unwrap_err();
    assert!(matches!(error, OpError::AlreadyUndone { .. }), "{error:?}");
    let error = e.undo(&full, merge, false).await.unwrap_err();
    assert!(
        matches!(error, OpError::BatchNotUndoable { .. }),
        "{error:?}"
    );
}

#[test]
fn the_already_undone_hint_asks_for_nothing_an_undo_refuses() {
    let error = OpError::AlreadyUndone {
        batch: BatchId(2),
        by: BatchId(3),
    };
    assert!(!error.hint().contains("undo the batch"), "{}", error.hint());
}

#[tokio::test]
async fn the_batch_that_made_a_rule_corrected_away_and_back_since_is_undone() {
    let e = engine();
    let full = e.agent("claude", KeyKind::Full).await;
    let first = e.add("COFFEE SHOP 1");
    let made = e
        .classify(&full, vec![merchant(first, GROCERIES, "COFFEE SHOP")])
        .await;
    let rule = testing::rules(&e.path)[0].id;
    let away = e.correct_rule(&full, rule, GROCERIES, DINING).await;
    e.correct_rule(&full, rule, DINING, GROCERIES).await;

    // The rule holds the category it was made with, so taking it out of force undoes no later value.
    let undone = e.undo(&full, made, false).await.unwrap();

    assert_eq!(undone.restored, 2);
    assert_eq!(e.rules(), vec![(GROCERIES.0, false)]);
    assert_eq!(e.categories(), vec![(None, None, None)]);
    let later = e.undo(&full, away, false).await.unwrap();
    assert_eq!(later.batch, None);
    assert_eq!(later.left[0], Record::Rule(rule));
}

#[tokio::test]
async fn two_rule_corrections_undone_newest_first_restore_each_step_and_then_the_rule_leaves_force()
{
    let e = engine();
    let full = e.agent("claude", KeyKind::Full).await;
    let coffee = third(&e);
    let first = e.add("COFFEE SHOP 1");
    let made = e
        .classify(&full, vec![merchant(first, GROCERIES, "COFFEE SHOP")])
        .await;
    let rule = testing::rules(&e.path)[0].id;
    let one = e.correct_rule(&full, rule, GROCERIES, DINING).await;
    let two = e.correct_rule(&full, rule, DINING, coffee).await;

    let undone = e.undo(&full, two, false).await.unwrap();
    assert_eq!(undone.restored, 2, "the rule and its transaction");
    assert_eq!(e.rules(), vec![(DINING.0, true)]);

    let undone = e.undo(&full, one, false).await.unwrap();
    assert_eq!(undone.restored, 2, "the rule and its transaction");
    assert!(undone.left.is_empty());
    assert_eq!(e.rules(), vec![(GROCERIES.0, true)]);
    assert_eq!(e.categories(), vec![(Some(GROCERIES.0), None, Some(rule))]);

    let undone = e.undo(&full, made, false).await.unwrap();
    assert_eq!(undone.restored, 2);
    assert_eq!(e.rules(), vec![(GROCERIES.0, false)]);
    assert_eq!(e.categories(), vec![(None, None, None)]);
}

#[tokio::test]
async fn a_rule_correction_that_stands_again_after_the_undo_of_its_undo_leaves_the_rule_as_changed_since()
 {
    let e = engine();
    let full = e.agent("claude", KeyKind::Full).await;
    let coffee = third(&e);
    let first = e.add("COFFEE SHOP 1");
    e.classify(&full, vec![merchant(first, GROCERIES, "COFFEE SHOP")])
        .await;
    let rule = testing::rules(&e.path)[0].id;
    let corrected = e.correct_rule(&full, rule, GROCERIES, DINING).await;
    let again = e.correct_rule(&full, rule, DINING, coffee).await;
    let undo = e.undo(&full, again, false).await.unwrap().batch.unwrap();
    e.undo(&full, undo, false).await.unwrap();
    assert_eq!(e.rules(), vec![(coffee.0, true)]);

    let undone = e.undo(&full, corrected, false).await.unwrap();

    assert_eq!(undone.batch, None);
    assert_eq!(
        undone.left,
        vec![Record::Rule(rule), Record::Transaction(first)]
    );
    // Back to Dining out, and that correction's undo undone too: both later corrections stand, and the rule holds the category `corrected` gave it.
    let back = e.correct_rule(&full, rule, coffee, DINING).await;
    let undo = e.undo(&full, back, false).await.unwrap().batch.unwrap();
    e.undo(&full, undo, false).await.unwrap();
    assert_eq!(e.rules(), vec![(DINING.0, true)]);
    let categories = e.categories();
    let batches = testing::batches(&e.path).len();

    let undone = e.undo(&full, corrected, false).await.unwrap();

    assert_eq!(
        undone.batch, None,
        "nothing was restored, so nothing is saved"
    );
    assert_eq!(undone.restored, 0);
    assert_eq!(
        undone.left,
        vec![Record::Rule(rule), Record::Transaction(first)]
    );
    assert_eq!(e.rules(), vec![(DINING.0, true)]);
    assert_eq!(e.categories(), categories);
    assert_eq!(testing::batches(&e.path).len(), batches);
}

#[tokio::test]
async fn a_transaction_correction_that_stands_again_after_the_undo_of_its_undo_leaves_the_transaction_as_changed_since()
 {
    let e = engine();
    let full = e.agent("claude", KeyKind::Full).await;
    let coffee = third(&e);
    let grocer = e.add("GROCER");
    e.classify(&full, vec![direct(grocer, GROCERIES)]).await;
    let corrected = e
        .correct_transaction(&full, grocer, GROCERIES, DINING)
        .await;
    let again = e.correct_transaction(&full, grocer, DINING, coffee).await;
    let undo = e.undo(&full, again, false).await.unwrap().batch.unwrap();
    e.undo(&full, undo, false).await.unwrap();
    assert_eq!(e.category_of(grocer), (Some(coffee.0), Some(again), None));

    let undone = e.undo(&full, corrected, false).await.unwrap();

    assert_eq!(undone.batch, None);
    assert_eq!(undone.left, vec![Record::Transaction(grocer)]);
    // Back to Dining out, and that correction's undo undone too: the transaction holds the category `corrected` gave it, set by a later batch that stands.
    let back = e.correct_transaction(&full, grocer, coffee, DINING).await;
    let undo = e.undo(&full, back, false).await.unwrap().batch.unwrap();
    e.undo(&full, undo, false).await.unwrap();
    assert_eq!(e.category_of(grocer), (Some(DINING.0), Some(back), None));
    let batches = testing::batches(&e.path).len();

    let undone = e.undo(&full, corrected, false).await.unwrap();

    assert_eq!(undone.batch, None);
    assert_eq!(undone.restored, 0);
    assert_eq!(undone.left, vec![Record::Transaction(grocer)]);
    assert_eq!(e.category_of(grocer), (Some(DINING.0), Some(back), None));
    assert_eq!(testing::batches(&e.path).len(), batches);
}

#[tokio::test]
async fn the_owner_s_undo_of_a_merge_leaves_a_rule_corrected_since_with_its_transactions_and_totals_stay()
 {
    let e = engine();
    let full = e.agent("claude", KeyKind::Full).await;
    let coffee = third(&e);
    let by_rule = e.add("COFFEE SHOP 1");
    let tea = testing::add_amount(&e.path, e.account, 700, "posted");
    let classified = e
        .classify(
            &full,
            vec![
                merchant(by_rule, coffee, "COFFEE SHOP"),
                direct(tea, coffee),
            ],
        )
        .await;
    let rule = testing::rules(&e.path)[0].id;
    let merge = e.merged(&full, coffee, DINING).await;
    assert_eq!(totals(&e), ([(DINING.0, 1_934)].into(), 1_934));
    e.correct_rule(&full, rule, DINING, GROCERIES).await;
    assert_eq!(
        totals(&e),
        ([(GROCERIES.0, 1_234), (DINING.0, 700)].into(), 1_934)
    );

    let undone = e.owner_undo(merge).await.unwrap();

    assert_eq!(
        undone.left,
        vec![Record::Rule(rule), Record::Transaction(by_rule)]
    );
    assert_eq!(
        undone.restored, 2,
        "the category and the direct transaction"
    );
    assert_eq!(e.rules(), vec![(GROCERIES.0, true)]);
    assert_eq!(
        e.category_of(by_rule),
        (Some(GROCERIES.0), None, Some(rule))
    );
    assert_eq!(e.category_of(tea), (Some(coffee.0), Some(classified), None));
    assert_eq!(
        totals(&e),
        ([(GROCERIES.0, 1_234), (coffee.0, 700)].into(), 1_934)
    );
}

#[tokio::test]
async fn undoing_a_correction_never_gives_back_a_category_from_a_batch_whose_undo_stands() {
    let e = engine();
    let full = e.agent("claude", KeyKind::Full).await;
    let grocer = e.add("GROCER");
    let rent = e.add("RENT");
    let classified = e
        .classify(&full, vec![direct(grocer, GROCERIES), direct(rent, DINING)])
        .await;
    let corrected = e
        .correct_transaction(&full, grocer, GROCERIES, DINING)
        .await;
    let first = e.undo(&full, classified, false).await.unwrap();
    assert_eq!(first.left, vec![Record::Transaction(grocer)]);
    let grand = totals(&e).1;

    let undone = e.undo(&full, corrected, false).await.unwrap();

    // The undo of the classify stands, so the grocer goes back to the work queue, as that undo would have left it.
    assert_eq!(undone.restored, 1);
    assert!(undone.left.is_empty());
    assert_eq!(e.category_of(grocer), (None, None, None));
    assert_eq!(e.category_of(rent), (None, None, None));
    assert_eq!(totals(&e), ([].into(), grand));
}

#[tokio::test]
async fn an_undo_that_was_undone_no_longer_stands_and_its_batch_s_category_comes_back() {
    let e = engine();
    let full = e.agent("claude", KeyKind::Full).await;
    let grocer = e.add("GROCER");
    let rent = e.add("RENT");
    let classified = e
        .classify(&full, vec![direct(grocer, GROCERIES), direct(rent, DINING)])
        .await;
    let corrected = e
        .correct_transaction(&full, grocer, GROCERIES, DINING)
        .await;
    let first = e
        .undo(&full, classified, false)
        .await
        .unwrap()
        .batch
        .unwrap();
    e.undo(&full, first, false).await.unwrap();
    assert_eq!(
        e.category_of(rent),
        (Some(DINING.0), Some(classified), None)
    );

    e.undo(&full, corrected, false).await.unwrap();

    assert_eq!(
        e.category_of(grocer),
        (Some(GROCERIES.0), Some(classified), None)
    );
}

#[tokio::test]
async fn the_owner_s_undo_of_a_merge_never_gives_back_a_category_from_a_batch_whose_undo_stands() {
    let e = engine();
    let full = e.agent("claude", KeyKind::Full).await;
    let coffee = third(&e);
    let t = e.add("CAFE ONE");
    let u = e.add("CAFE TWO");
    let rent = e.add("RENT");
    let classified = e
        .classify(
            &full,
            vec![direct(t, coffee), direct(u, coffee), direct(rent, DINING)],
        )
        .await;
    let merge = e.merged(&full, coffee, GROCERIES).await;
    let first = e.undo(&full, classified, false).await.unwrap();
    assert_eq!(
        first.left,
        vec![Record::Transaction(t), Record::Transaction(u)]
    );
    let grand = totals(&e).1;

    let undone = e.owner_undo(merge).await.unwrap();

    assert_eq!(undone.restored, 3, "the category and both transactions");
    assert!(undone.left.is_empty());
    for transaction in [t, u] {
        assert_eq!(e.category_of(transaction), (None, None, None));
    }
    assert_eq!(totals(&e), ([].into(), grand));
}

/// The category of the pending purchase and of its posted copy, which must always agree after an undo reaches both.
fn pending_and_posted(
    e: &Engine,
    pending: TransactionId,
    posted: TransactionId,
) -> [(Option<i64>, Option<BatchId>, Option<RuleId>); 2] {
    [e.category_of(pending), e.category_of(posted)]
}

#[tokio::test]
async fn a_pending_purchase_corrected_twice_and_posted_keeps_its_posted_copy_beside_it_through_the_undo()
 {
    let e = engine();
    let full = e.agent("claude", KeyKind::Full).await;
    let coffee = third(&e);
    e.sync(vec![provided("p-1", "CAFE", true)], &[])
        .await
        .unwrap();
    let pending = e.id_of("CAFE");
    e.classify(&full, vec![direct(pending, GROCERIES)]).await;
    let first = e
        .correct_transaction(&full, pending, GROCERIES, coffee)
        .await;
    let second = e.correct_transaction(&full, pending, coffee, DINING).await;
    // Every record of the first correction changed since, so its undo saves nothing and does not stand.
    let left = e.undo(&full, first, false).await.unwrap();
    assert_eq!(left.batch, None);
    let posted = post_the_pending_purchase(&e).await;

    e.undo(&full, second, false).await.unwrap();

    let both = (Some(coffee.0), Some(first), None);
    assert_eq!(pending_and_posted(&e, pending, posted), [both, both]);
}

/// A pending purchase and a second transaction classified into Coffee, then merged into Dining out by the owner; returns the classify batch, the merge, the pending purchase, and the second transaction.
async fn classified_and_merged(
    e: &Engine,
    full: &Caller,
    coffee: CategoryId,
) -> (BatchId, BatchId, TransactionId, TransactionId) {
    e.sync(vec![provided("p-1", "CAFE", true)], &[])
        .await
        .unwrap();
    let pending = e.id_of("CAFE");
    let tea = e.add("TEA");
    let classified = e
        .classify(full, vec![direct(pending, coffee), direct(tea, coffee)])
        .await;
    let merge = e.merged(full, coffee, DINING).await;
    (classified, merge, pending, tea)
}

#[tokio::test]
async fn after_the_owner_s_standing_undo_of_a_merge_a_correction_carried_to_the_posted_copy_is_undone_on_both_alike()
 {
    let e = engine();
    let full = e.agent("claude", KeyKind::Full).await;
    let coffee = third(&e);
    let (classified, merge, pending, tea) = classified_and_merged(&e, &full, coffee).await;
    let corrected = e
        .correct_transaction(&full, pending, DINING, GROCERIES)
        .await;
    let first = e.owner_undo(merge).await.unwrap();
    assert_eq!(first.left, vec![Record::Transaction(pending)]);
    assert_eq!(e.category_of(tea), (Some(coffee.0), Some(classified), None));
    // The posted copy takes the correction after the merge's undo, which stands.
    let posted = post_the_pending_purchase(&e).await;
    assert_eq!(
        e.category_of(posted),
        (Some(GROCERIES.0), Some(corrected), None)
    );
    let grand = totals(&e).1;

    let undone = e.undo(&full, corrected, false).await.unwrap();

    let both = (Some(coffee.0), Some(classified), None);
    assert_eq!(pending_and_posted(&e, pending, posted), [both, both]);
    assert_eq!(undone.restored, 2);
    assert_eq!(totals(&e).1, grand);
    let entry = testing::entries(&e.path)
        .into_iter()
        .rfind(|entry| entry.record == ("transaction_id", posted.0))
        .unwrap();
    assert_eq!(entry.batch, undone.batch.unwrap().0);
    assert_eq!(
        parsed(entry.new.as_ref()),
        Some(
            json!({"category": coffee.0, "set_by": {"batch": classified.0}, "carried_from": pending.0})
        )
    );
}

#[tokio::test]
async fn a_correction_carried_before_the_owner_s_standing_undo_of_a_merge_is_undone_on_both_alike()
{
    let e = engine();
    let full = e.agent("claude", KeyKind::Full).await;
    let coffee = third(&e);
    let (classified, merge, pending, _) = classified_and_merged(&e, &full, coffee).await;
    let corrected = e
        .correct_transaction(&full, pending, DINING, GROCERIES)
        .await;
    let posted = post_the_pending_purchase(&e).await;
    let first = e.owner_undo(merge).await.unwrap();
    assert_eq!(first.left, vec![Record::Transaction(pending)]);

    e.undo(&full, corrected, false).await.unwrap();

    let both = (Some(coffee.0), Some(classified), None);
    assert_eq!(pending_and_posted(&e, pending, posted), [both, both]);
}

#[tokio::test]
async fn a_correction_of_the_posted_copy_undone_after_a_standing_undo_gives_back_what_its_pending_version_got()
 {
    let e = engine();
    let full = e.agent("claude", KeyKind::Full).await;
    let coffee = third(&e);
    let (classified, merge, pending, _) = classified_and_merged(&e, &full, coffee).await;
    // The merge's category reaches the posted copy by a carry, then an agent corrects the copy itself.
    let posted = post_the_pending_purchase(&e).await;
    let corrected = e
        .correct_transaction(&full, posted, DINING, GROCERIES)
        .await;
    let first = e.owner_undo(merge).await.unwrap();
    assert_eq!(first.left, vec![Record::Transaction(posted)]);

    e.undo(&full, corrected, false).await.unwrap();

    let both = (Some(coffee.0), Some(classified), None);
    assert_eq!(pending_and_posted(&e, pending, posted), [both, both]);
    // The copy's value names the pending purchase it came from, so undoing the classify reaches both.
    let undone = e.undo(&full, classified, false).await.unwrap();
    assert!(undone.left.is_empty(), "{:?}", undone.left);
    assert_eq!(
        pending_and_posted(&e, pending, posted),
        [(None, None, None); 2]
    );
}

#[tokio::test]
async fn a_value_given_back_through_a_carry_names_it_so_undoing_the_batch_that_set_it_reaches_the_posted_copy()
 {
    let e = engine();
    let full = e.agent("claude", KeyKind::Full).await;
    let coffee = third(&e);
    e.sync(vec![provided("p-1", "CAFE", true)], &[])
        .await
        .unwrap();
    let pending = e.id_of("CAFE");
    let classified = e.classify(&full, vec![direct(pending, GROCERIES)]).await;
    let corrected = e
        .correct_transaction(&full, pending, GROCERIES, coffee)
        .await;
    let posted = post_the_pending_purchase(&e).await;
    let by_hand = e.correct_transaction(&full, posted, coffee, DINING).await;
    let first = e.undo(&full, corrected, false).await.unwrap();
    assert_eq!(first.left, vec![Record::Transaction(posted)]);
    let second = e.undo(&full, by_hand, false).await.unwrap();
    let both = (Some(GROCERIES.0), Some(classified), None);
    assert_eq!(pending_and_posted(&e, pending, posted), [both, both]);
    let entry = testing::entries(&e.path)
        .into_iter()
        .rfind(|entry| entry.record == ("transaction_id", posted.0))
        .unwrap();
    assert_eq!(entry.batch, second.batch.unwrap().0);
    assert_eq!(
        parsed(entry.new.as_ref()),
        Some(
            json!({"category": GROCERIES.0, "set_by": {"batch": classified.0}, "carried_from": pending.0})
        )
    );

    let undone = e.undo(&full, classified, false).await.unwrap();

    assert!(undone.left.is_empty(), "{:?}", undone.left);
    assert_eq!(
        pending_and_posted(&e, pending, posted),
        [(None, None, None); 2]
    );
}

#[tokio::test]
async fn the_owner_s_undo_of_a_merge_after_the_classify_s_undo_stands_queues_the_pending_purchase_and_its_posted_copy()
 {
    let e = engine();
    let full = e.agent("claude", KeyKind::Full).await;
    let coffee = third(&e);
    e.sync(vec![provided("p-1", "CAFE", true)], &[])
        .await
        .unwrap();
    let pending = e.id_of("CAFE");
    let rent = e.add("RENT");
    let classified = e
        .classify(&full, vec![direct(pending, coffee), direct(rent, HOUSING)])
        .await;
    let posted = post_the_pending_purchase(&e).await;
    let merge = e.merged(&full, coffee, DINING).await;
    let first = e.undo(&full, classified, false).await.unwrap();
    assert_eq!(
        first.left,
        vec![Record::Transaction(pending), Record::Transaction(posted)]
    );

    let undone = e.owner_undo(merge).await.unwrap();

    assert_eq!(undone.restored, 3, "the category and both transactions");
    assert_eq!(
        pending_and_posted(&e, pending, posted),
        [(None, None, None); 2]
    );
}

#[tokio::test]
async fn a_walk_back_through_a_merge_to_a_category_set_by_a_rule_out_of_force_returns_the_transaction_to_the_work_queue()
 {
    let e = engine();
    let full = e.agent("claude", KeyKind::Full).await;
    let coffee = third(&e);
    let cafe = e.add("COFFEE SHOP 1");
    let tea = e.add("TEA");
    let classified = e
        .classify(
            &full,
            vec![merchant(cafe, coffee, "COFFEE SHOP"), direct(tea, coffee)],
        )
        .await;
    let rule = testing::rules(&e.path)[0].id;
    // The rule leaves force while the transaction keeps the category it set, then the merge moves the transaction directly.
    testing::undo_rule(&e.path, rule);
    let merge = e.merged(&full, coffee, DINING).await;
    let corrected = e.correct_transaction(&full, cafe, DINING, GROCERIES).await;
    let first = e.owner_undo(merge).await.unwrap();
    assert_eq!(first.left, vec![Record::Transaction(cafe)]);

    let undone = e.undo(&full, corrected, false).await.unwrap();

    assert_eq!(undone.restored, 1);
    assert!(undone.left.is_empty());
    assert_eq!(e.category_of(cafe), (None, None, None));
    assert_eq!(e.category_of(tea), (Some(coffee.0), Some(classified), None));
}

#[tokio::test]
async fn a_walk_back_to_a_category_set_by_a_rule_out_of_force_returns_the_posted_copy_to_the_work_queue()
 {
    let e = engine();
    let full = e.agent("claude", KeyKind::Full).await;
    let coffee = third(&e);
    e.sync(vec![provided("p-1", "CAFE", true)], &[])
        .await
        .unwrap();
    let pending = e.id_of("CAFE");
    let made = e
        .classify(&full, vec![merchant(pending, coffee, "CAFE")])
        .await;
    let rule = testing::rules(&e.path)[0].id;
    let corrected = e
        .correct_transaction(&full, pending, coffee, GROCERIES)
        .await;
    let posted = post_the_pending_purchase(&e).await;
    assert_eq!(
        e.category_of(posted),
        (Some(GROCERIES.0), Some(corrected), None)
    );
    let by_hand = e
        .correct_transaction(&full, posted, GROCERIES, DINING)
        .await;
    let first = e.undo(&full, corrected, false).await.unwrap();
    assert_eq!(first.left, vec![Record::Transaction(posted)]);
    assert_eq!(e.category_of(pending), (Some(coffee.0), None, Some(rule)));
    e.undo(&full, made, false).await.unwrap();
    assert!(!testing::rules(&e.path)[0].in_force);
    let grand = totals(&e).1;

    let undone = e.undo(&full, by_hand, false).await.unwrap();

    // The undo of the correction stands, and so does the undo of the batch that made the rule, which would have returned the copy to the work queue.
    assert_eq!(undone.restored, 1);
    assert!(undone.left.is_empty());
    assert_eq!(
        pending_and_posted(&e, pending, posted),
        [(None, None, None); 2]
    );
    assert_eq!(totals(&e), ([].into(), grand));
}

#[tokio::test]
async fn an_undo_whose_own_entry_gives_back_a_category_set_by_a_rule_out_of_force_is_refused_and_nothing_changes()
 {
    let e = engine();
    let full = e.agent("claude", KeyKind::Full).await;
    let cafe = e.add("COFFEE SHOP 1");
    let made = e
        .classify(&full, vec![merchant(cafe, DINING, "COFFEE SHOP")])
        .await;
    let corrected = e.correct_transaction(&full, cafe, DINING, GROCERIES).await;
    let first = e.undo(&full, made, false).await.unwrap();
    assert_eq!(first.left, vec![Record::Transaction(cafe)]);
    let categories = e.categories();
    let batches = testing::batches(&e.path).len();

    let error = e.undo(&full, corrected, false).await.unwrap_err();

    assert!(
        matches!(error, OpError::BatchNotUndoable { batch, reason } if batch == corrected && reason.contains("no longer in force")),
        "{error:?}"
    );
    assert_eq!(e.categories(), categories);
    assert_eq!(testing::batches(&e.path).len(), batches);
}

#[tokio::test]
async fn a_value_read_from_a_merge_s_old_value_names_its_carry_so_undoing_the_batch_that_set_it_reaches_the_posted_copy()
 {
    let e = engine();
    let full = e.agent("claude", KeyKind::Full).await;
    let coffee = third(&e);
    e.sync(vec![provided("p-1", "CAFE", true)], &[])
        .await
        .unwrap();
    let pending = e.id_of("CAFE");
    let classified = e.classify(&full, vec![direct(pending, coffee)]).await;
    let corrected = e
        .correct_transaction(&full, pending, coffee, GROCERIES)
        .await;
    let posted = post_the_pending_purchase(&e).await;
    // The agent's undo gives the classify's category back to both, the copy's as carried from the pending purchase.
    let agents_undo = e.undo(&full, corrected, false).await.unwrap();
    assert_eq!(agents_undo.restored, 2);
    let merge = e.merged(&full, coffee, DINING).await;
    let by_hand = e
        .correct_transaction(&full, posted, DINING, GROCERIES)
        .await;
    let owners_undo = e.owner_undo(merge).await.unwrap();
    assert_eq!(owners_undo.left, vec![Record::Transaction(posted)]);
    let undo_of_undo = e
        .undo(&full, agents_undo.batch.unwrap(), false)
        .await
        .unwrap();
    assert_eq!(undo_of_undo.left, vec![Record::Transaction(posted)]);
    // The merge's undo stands, so this undo reads the copy's value from the merge's old value.
    let read = e.undo(&full, by_hand, false).await.unwrap();
    assert_eq!(
        e.category_of(posted),
        (Some(coffee.0), Some(classified), None)
    );

    let undone = e.undo(&full, classified, false).await.unwrap();

    assert_eq!(undone.left, vec![Record::Transaction(pending)]);
    assert_eq!(undone.restored, 1);
    assert_eq!(e.category_of(posted), (None, None, None));
    assert_eq!(
        e.category_of(pending),
        (Some(GROCERIES.0), Some(corrected), None)
    );
    let entry = testing::entries(&e.path)
        .into_iter()
        .find(|entry| entry.batch == read.batch.unwrap().0)
        .unwrap();
    assert_eq!(
        parsed(entry.new.as_ref()),
        Some(
            json!({"category": coffee.0, "set_by": {"batch": classified.0}, "carried_from": pending.0})
        )
    );
}

/// Coffee, with a rule and a transaction classified directly, merged into Snacks and Snacks into Dining out by the owner, with an agent's correction of the rule, undone, between the merges when `corrected_between`; returns Coffee, the classify batch, the two merges, the rule, the transaction the rule set, and the direct one.
async fn merged_twice(
    e: &Engine,
    full: &Caller,
    corrected_between: bool,
) -> (
    CategoryId,
    BatchId,
    [BatchId; 2],
    RuleId,
    TransactionId,
    TransactionId,
) {
    let coffee = third(e);
    let snacks = CategoryId(testing::add_spending_category(&e.path, "Snacks"));
    let by_rule = e.add("COFFEE SHOP 1");
    let cup = e.add("CUP");
    let classified = e
        .classify(
            full,
            vec![
                merchant(by_rule, coffee, "COFFEE SHOP"),
                direct(cup, coffee),
            ],
        )
        .await;
    let rule = testing::rules(&e.path)[0].id;
    let first = e.merged(full, coffee, snacks).await;
    if corrected_between {
        // The undo gives the rule back Snacks, which the first merge set, not the undo.
        let corrected = e.correct_rule(full, rule, snacks, GROCERIES).await;
        e.undo(full, corrected, false).await.unwrap();
        assert_eq!(e.rules(), vec![(snacks.0, true)]);
    }
    let second = e.merged(full, snacks, DINING).await;
    assert_eq!(e.rules(), vec![(DINING.0, true)]);
    (coffee, classified, [first, second], rule, by_rule, cup)
}

#[tokio::test]
async fn two_merges_undone_in_either_order_give_the_rule_and_its_transactions_back_the_same_category()
 {
    the_rule_is_back_on_coffee_after_both_merges_are_undone_in_either_order(false).await;
}

#[tokio::test]
async fn a_rule_category_an_undo_gave_back_between_two_merges_was_set_by_the_first_merge() {
    the_rule_is_back_on_coffee_after_both_merges_are_undone_in_either_order(true).await;
}

/// Undoes the two merges of [`merged_twice`], newest first and then oldest first, and checks that both orders give the rule and the transactions back their first category.
async fn the_rule_is_back_on_coffee_after_both_merges_are_undone_in_either_order(
    corrected_between: bool,
) {
    for newest_first in [true, false] {
        let e = engine();
        let full = e.agent("claude", KeyKind::Full).await;
        let (coffee, classified, [first, second], rule, by_rule, cup) =
            merged_twice(&e, &full, corrected_between).await;

        if newest_first {
            e.owner_undo(second).await.unwrap();
            e.owner_undo(first).await.unwrap();
        } else {
            let left = e.owner_undo(first).await.unwrap().left;
            assert_eq!(
                left,
                vec![
                    Record::Rule(rule),
                    Record::Transaction(by_rule),
                    Record::Transaction(cup)
                ]
            );
            e.owner_undo(second).await.unwrap();
        }

        assert_eq!(e.rules(), vec![(coffee.0, true)], "{newest_first}");
        assert_eq!(
            e.category_of(by_rule),
            (Some(coffee.0), None, Some(rule)),
            "{newest_first}"
        );
        assert_eq!(
            e.category_of(cup),
            (Some(coffee.0), Some(classified), None),
            "{newest_first}"
        );
    }
}

/// Starter income categories (step 3).
const PAYCHECK: CategoryId = CategoryId(17);
const OTHER_INCOME: CategoryId = CategoryId(19);

/// What the owner sees: the rules, each transaction's category and what set it, each category's kind and the category it is merged into, and the counted totals by category and by kind.
type Seen = (
    Vec<(i64, bool)>,
    Categories,
    Vec<(String, Option<i64>)>,
    (
        std::collections::BTreeMap<i64, i64>,
        std::collections::BTreeMap<String, i64>,
    ),
);

fn seen(e: &Engine) -> Seen {
    let categories = testing::categories(&e.path)
        .into_iter()
        .zip(testing::folded_names(&e.path))
        .map(|((_, _, kind), (_, _, merged))| (kind, merged))
        .collect();
    (
        e.rules(),
        e.categories(),
        categories,
        testing::counted_totals(&e.path),
    )
}

/// Changes the kind of `category` to `kind` on a request from `caller` that the owner approves, and returns the batch that applied it.
async fn kind_changed(
    e: &Engine,
    caller: &Caller,
    category: CategoryId,
    kind: CategoryKind,
) -> BatchId {
    let request = EditCategoriesRequest {
        change: Change::Kind,
        category: Some(category),
        into: None,
        name: None,
        kind: Some(kind),
        preview: false,
    };
    let id = edit_categories(&e.database, caller.clone(), request, now())
        .await
        .unwrap()
        .id;
    approve_category_request(
        &e.database,
        Caller::Owner,
        AnswerCategoryRequest { id },
        now(),
    )
    .await
    .unwrap()
    .batch
}

/// Paycheck (income) holds a rule with the two pay transactions it set and one transaction classified directly, Refunds is spending, and Other income is income. The owner approves a change of Refunds to income (K), a merge of Paycheck into Refunds (M1), and a merge of Refunds into Other income (M2). Returns what the owner saw before K, and K, M1 and M2.
async fn a_change_of_kind_and_two_merges(e: &Engine) -> (Seen, [BatchId; 3]) {
    let full = e.agent("claude", KeyKind::Full).await;
    let refunds = CategoryId(testing::add_spending_category(&e.path, "Refunds"));
    let pay = testing::add_amount(&e.path, e.account, -4_500, "posted");
    let more_pay = testing::add_amount(&e.path, e.account, -4_500, "posted");
    e.classify(&full, vec![merchant(pay, PAYCHECK, "PURCHASE")])
        .await;
    let rule = testing::rules(&e.path)[0].id;
    assert_eq!(
        e.category_of(more_pay),
        (Some(PAYCHECK.0), None, Some(rule))
    );
    let tip = testing::add_amount(&e.path, e.account, -1_000, "posted");
    e.classify(&full, vec![direct(tip, PAYCHECK)]).await;
    let start = seen(e);
    assert_eq!(start.3.1, [("income".to_owned(), -10_000)].into());
    let kind = kind_changed(e, &full, refunds, CategoryKind::Income).await;
    let first = e.merged(&full, PAYCHECK, refunds).await;
    let second = e.merged(&full, refunds, OTHER_INCOME).await;
    assert_eq!(e.rules(), vec![(OTHER_INCOME.0, true)]);
    (start, [kind, first, second])
}

#[tokio::test]
async fn the_owner_s_undos_of_a_change_of_kind_and_two_merges_in_every_order_end_where_the_chain_began_or_name_what_to_undo_first()
 {
    for order in [
        [0, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ] {
        let e = engine();
        let (start, batches) = a_change_of_kind_and_two_merges(&e).await;
        let mut pending = order.map(|index| batches[index]).to_vec();
        let mut refused = Vec::new();
        while let Some(&batch) = pending.first() {
            let before = seen(&e);
            let Err(error) = e.owner_undo(batch).await else {
                pending.remove(0);
                continue;
            };
            // A refusal changes nothing and names a batch of the chain that is still to be undone, which the owner then undoes first, as its hint says.
            let (OpError::CategoryMerged { merge, .. } | OpError::CategoryHoldsMerge { merge, .. }) =
                error
            else {
                panic!("{order:?}, {batch:?}: {error:?}");
            };
            assert_eq!(seen(&e), before, "{order:?}, {batch:?}");
            let named = pending[1..]
                .iter()
                .position(|later| *later == merge)
                .unwrap_or_else(|| panic!("{order:?}, {batch:?}: {merge:?}"));
            pending.remove(named + 1);
            pending.insert(0, merge);
            refused.push((error.code(), batch, merge));
            assert!(refused.len() < batches.len(), "{order:?}: {refused:?}");
        }
        assert_eq!(seen(&e), start, "{order:?}");
        // Paycheck is merged into Refunds while M1 stands, so K's undo waits until M1 is undone (ADR-0009 decision 7).
        let [kind, first, _] = batches;
        let expected = if order.iter().position(|index| *index == 0)
            < order.iter().position(|index| *index == 1)
        {
            vec![("category_holds_merge", kind, first)]
        } else {
            Vec::new()
        };
        assert_eq!(refused, expected, "{order:?}");
    }
}

#[tokio::test]
async fn an_undo_that_would_give_a_rule_back_the_category_it_holds_writes_no_entry_and_still_counts_as_done()
 {
    let e = engine();
    let full = e.agent("claude", KeyKind::Full).await;
    let coffee = third(&e);
    let by_rule = e.add("COFFEE SHOP 1");
    e.classify(&full, vec![merchant(by_rule, coffee, "COFFEE SHOP")])
        .await;
    let rule = testing::rules(&e.path)[0].id;
    let first = e.merged(&full, coffee, DINING).await;
    let second = e.merged(&full, DINING, GROCERIES).await;
    e.owner_undo(first).await.unwrap();
    let corrected = e.correct_rule(&full, rule, GROCERIES, coffee).await;
    e.owner_undo(second).await.unwrap();
    assert_eq!(e.rules(), vec![(coffee.0, true)]);
    let categories = e.categories();
    let entries = testing::entries(&e.path).len();
    let batches = testing::batches(&e.path).len();

    // Both merges' undos stand, so the category the undo would give the rule back is Coffee, the one it holds.
    let undone = e.undo(&full, corrected, false).await.unwrap();

    let undo = undone
        .batch
        .expect("the undo is saved, so the correction counts as undone");
    assert_eq!(undone.restored, 0);
    assert!(undone.left.is_empty(), "{:?}", undone.left);
    assert_eq!(e.rules(), vec![(coffee.0, true)]);
    assert_eq!(e.categories(), categories);
    assert_eq!(e.category_of(by_rule), (Some(coffee.0), None, Some(rule)));
    assert_eq!(testing::entries(&e.path).len(), entries);
    assert_eq!(testing::batches(&e.path).len(), batches + 1);
    let error = e.undo(&full, corrected, false).await.unwrap_err();
    assert!(
        matches!(error, OpError::AlreadyUndone { batch, by } if batch == corrected && by == undo),
        "{error:?}"
    );
    // Undoing that undo writes no entry either, and counts as done in turn.
    let again = e.undo(&full, undo, false).await.unwrap();
    let by = again.batch.expect("the undo of the undo is saved");
    assert_eq!((again.restored, again.left.len()), (0, 0));
    assert_eq!(e.rules(), vec![(coffee.0, true)]);
    assert_eq!(e.categories(), categories);
    assert_eq!(testing::entries(&e.path).len(), entries);
    let error = e.undo(&full, undo, false).await.unwrap_err();
    assert!(
        matches!(error, OpError::AlreadyUndone { batch, by: done } if batch == undo && done == by),
        "{error:?}"
    );
}

/// The sequence of the review of #170 after a rule made on `start` and corrected to Coffee: Coffee merged into Dining out (M0) and Dining out into Groceries (M1), the owner's undo of M0, and an agent's correction of the rule from Groceries to Coffee (T).
struct CorrectedAndMerged {
    full: Caller,
    coffee: CategoryId,
    /// What the owner saw before the rule was made.
    before: Seen,
    made: BatchId,
    to_coffee: BatchId,
    second: BatchId,
    corrected: BatchId,
    rule: RuleId,
    by_rule: TransactionId,
}

async fn corrected_to_coffee_and_merged_twice(e: &Engine, start: CategoryId) -> CorrectedAndMerged {
    let full = e.agent("claude", KeyKind::Full).await;
    let coffee = third(e);
    let by_rule = e.add("COFFEE SHOP 1");
    let before = seen(e);
    let made = e
        .classify(&full, vec![merchant(by_rule, start, "COFFEE SHOP")])
        .await;
    let rule = testing::rules(&e.path)[0].id;
    let to_coffee = e.correct_rule(&full, rule, start, coffee).await;
    let first = e.merged(&full, coffee, DINING).await;
    let second = e.merged(&full, DINING, GROCERIES).await;
    e.owner_undo(first).await.unwrap();
    let corrected = e.correct_rule(&full, rule, GROCERIES, coffee).await;
    CorrectedAndMerged {
        full,
        coffee,
        before,
        made,
        to_coffee,
        second,
        corrected,
        rule,
        by_rule,
    }
}

#[tokio::test]
async fn every_change_before_an_undo_that_finds_its_rule_settled_undoes_back_to_the_start_as_newest_first_does()
 {
    for start in [HOUSING, GROCERIES] {
        for newest_first in [true, false] {
            let e = engine();
            let s = corrected_to_coffee_and_merged_twice(&e, start).await;
            if newest_first {
                e.undo(&s.full, s.corrected, false).await.unwrap();
                e.owner_undo(s.second).await.unwrap();
            } else {
                e.owner_undo(s.second).await.unwrap();
                let settled = e.undo(&s.full, s.corrected, false).await.unwrap();
                assert_eq!(settled.restored, 0, "{start:?}");
            }
            let at = format!("{start:?}, newest first: {newest_first}");
            assert_eq!(e.rules(), vec![(s.coffee.0, true)], "{at}");

            let undone = e.undo(&s.full, s.to_coffee, false).await.unwrap();

            assert!(undone.left.is_empty(), "{at}: {:?}", undone.left);
            assert_eq!(e.rules(), vec![(start.0, true)], "{at}");
            assert_eq!(
                e.category_of(s.by_rule),
                (Some(start.0), None, Some(s.rule)),
                "{at}"
            );
            e.undo(&s.full, s.made, false).await.unwrap();
            assert_eq!(e.rules(), vec![(start.0, false)], "{at}");
            let after = seen(&e);
            assert_eq!(
                (after.1, after.2, after.3),
                (s.before.1, s.before.2, s.before.3),
                "{at}"
            );
        }
    }
}

#[tokio::test]
async fn a_correction_that_stands_again_after_the_undo_of_its_settled_undo_leaves_the_rule_as_changed_since()
 {
    let e = engine();
    let s = corrected_to_coffee_and_merged_twice(&e, HOUSING).await;
    e.owner_undo(s.second).await.unwrap();
    let settled = e
        .undo(&s.full, s.corrected, false)
        .await
        .unwrap()
        .batch
        .unwrap();
    // The undo of the settled undo writes no entry either, and the correction stands again.
    e.undo(&s.full, settled, false).await.unwrap();
    assert_eq!(e.rules(), vec![(s.coffee.0, true)]);
    let categories = e.categories();
    let batches = testing::batches(&e.path).len();

    let undone = e.undo(&s.full, s.to_coffee, false).await.unwrap();

    assert_eq!(
        undone.batch, None,
        "nothing was restored, so nothing is saved"
    );
    assert_eq!(undone.restored, 0);
    assert_eq!(
        undone.left,
        vec![Record::Rule(s.rule), Record::Transaction(s.by_rule)]
    );
    assert_eq!(e.rules(), vec![(s.coffee.0, true)]);
    assert_eq!(e.categories(), categories);
    assert_eq!(testing::batches(&e.path).len(), batches);
}

/// Every row History lists, read page by page with the cursor each page gives, and the total of the first page.
async fn every_history_row(e: &Engine, caller: &Caller) -> (Vec<serde_json::Value>, u64) {
    let mut rows = Vec::new();
    let mut cursor = None;
    let mut total = None;
    loop {
        let request = HistoryRequest {
            cursor,
            ..HistoryRequest::default()
        };
        let page = history(&e.database, caller.clone(), request).await.unwrap();
        assert!(page.entries.len() <= 50);
        assert_eq!(*total.get_or_insert(page.total), page.total);
        rows.extend(
            page.entries
                .iter()
                .map(|entry| serde_json::to_value(entry).unwrap()),
        );
        cursor = page.cursor;
        if cursor.is_none() {
            return (rows, page.total);
        }
    }
}

/// How many rows History lists in all, read from the stored journal: one for each entry, and one for each batch that wrote none, such as the connection the engine was set up with.
fn history_rows(e: &Engine) -> usize {
    let entries = testing::entries(&e.path);
    let written: std::collections::BTreeSet<_> = entries.iter().map(|entry| entry.batch).collect();
    entries.len() + testing::batches(&e.path).len() - written.len()
}

/// The row History lists for `batch` when the batch wrote no entry, without its time.
fn batch_row(batch: BatchId, undone_by: Option<BatchId>) -> serde_json::Value {
    json!({
        "id": null,
        "batch": batch.0,
        "actor": "agent",
        "agent": "claude",
        "operation": "undo",
        "record": null,
        "field": null,
        "old": null,
        "new": null,
        "undone_by": undone_by.map(|by| by.0),
    })
}

/// `rows` without the time of each, which the test does not set.
fn untimed(rows: &[serde_json::Value]) -> Vec<serde_json::Value> {
    rows.iter()
        .map(|row| {
            let mut row = row.clone();
            row.as_object_mut().unwrap().remove("at");
            row
        })
        .collect()
}

#[tokio::test]
async fn history_lists_an_undo_saved_with_no_entry_and_the_undo_of_it_each_with_the_batch_that_undid_it()
 {
    let e = engine();
    let s = corrected_to_coffee_and_merged_twice(&e, HOUSING).await;
    e.owner_undo(s.second).await.unwrap();
    let settled = e
        .undo(&s.full, s.corrected, false)
        .await
        .unwrap()
        .batch
        .unwrap();
    let again = e
        .undo(&s.full, settled, false)
        .await
        .unwrap()
        .batch
        .unwrap();
    let all = history_rows(&e);

    let (rows, total) = every_history_row(&e, &s.full).await;

    // The correction reads as applied, undone by `settled`, and applied again, since `again` undid `settled`.
    assert_eq!(
        untimed(&rows[..2]),
        vec![batch_row(again, None), batch_row(settled, Some(again))]
    );
    let corrected: Vec<_> = rows
        .iter()
        .filter(|row| row["batch"] == json!(s.corrected.0))
        .collect();
    assert!(!corrected.is_empty());
    assert!(
        corrected
            .iter()
            .all(|row| row["undone_by"] == json!(settled.0)),
        "{corrected:?}"
    );
    assert_eq!(rows.len(), all);
    assert_eq!(total, u64::try_from(all).unwrap());
}

#[tokio::test]
async fn history_pages_through_a_chain_of_undos_with_no_entry_without_skipping_or_repeating_a_row()
{
    // A chain of 50 fills the first page, so the next starts at an entry below rows with no entry; a chain of 53 ends the first page between two rows with no entry.
    for length in [50, 53] {
        let e = engine();
        let s = corrected_to_coffee_and_merged_twice(&e, HOUSING).await;
        e.owner_undo(s.second).await.unwrap();
        let mut chain = vec![
            e.undo(&s.full, s.corrected, false)
                .await
                .unwrap()
                .batch
                .unwrap(),
        ];
        // Each undo of the one before writes no entry.
        while chain.len() < length {
            let last = *chain.last().unwrap();
            chain.push(e.undo(&s.full, last, false).await.unwrap().batch.unwrap());
        }
        let all = history_rows(&e);

        let (rows, total) = every_history_row(&e, &s.full).await;

        let mut expected: Vec<_> = chain
            .windows(2)
            .map(|pair| batch_row(pair[0], Some(pair[1])))
            .collect();
        expected.push(batch_row(*chain.last().unwrap(), None));
        expected.reverse();
        assert_eq!(rows.len(), all, "{length}");
        assert_eq!(untimed(&rows[..length]), expected, "{length}");
        assert_eq!(total, u64::try_from(all).unwrap(), "{length}");
        // Newest first: by batch, then by entry, with no row twice.
        let places: Vec<_> = rows
            .iter()
            .map(|row| (row["batch"].as_i64().unwrap(), row["id"].as_i64()))
            .collect();
        assert!(
            places.windows(2).all(|pair| {
                (pair[0].0, pair[0].1.unwrap_or(i64::MAX))
                    > (pair[1].0, pair[1].1.unwrap_or(i64::MAX))
            }),
            "{length}: {places:?}"
        );
    }
}

/// What every sequence of corrections and undos changes: a rule's category, with the transaction it set, or a transaction's category set directly.
#[derive(Clone, Copy, Debug)]
enum Subject {
    Rule,
    Transaction,
}

/// One step of a sequence: a correction, or an undo of the batch saved at this place in the order saved.
#[derive(Clone, Copy, Debug)]
enum Step {
    Correct,
    Undo(usize),
}

/// A batch the sequence saved, the place of the batch it undid if it is an undo, and the place of the batch that undid it.
struct Saved {
    batch: BatchId,
    undid: Option<usize>,
    undone_by: Option<usize>,
}

/// Whether the change of the batch saved at `place` stands: it does exactly when its undo does not.
fn stands(saved: &[Saved], place: usize) -> bool {
    saved[place]
        .undone_by
        .is_none_or(|undo| !stands(saved, undo))
}

/// Runs `steps` on `subject` and checks each undo: it leaves the record as it is, reports it, and saves nothing exactly when a later change to the record still stands, a correction or the undo of an earlier batch, while the undo of a later batch cancels out with it (ADR-0003 decision 5). Then undoes every correction that stands, newest first, through the last undo in its chain, and finds the state the sequence started from. Returns the steps that may follow, or none when the last step saved nothing and so changed nothing to follow.
async fn run_sequence(subject: Subject, steps: &[Step]) -> Vec<Step> {
    let e = engine();
    let full = e.agent("claude", KeyKind::Full).await;
    let coffee = third(&e);
    let shop = e.add("COFFEE SHOP 1");
    let classification = match subject {
        Subject::Rule => merchant(shop, GROCERIES, "COFFEE SHOP"),
        Subject::Transaction => direct(shop, GROCERIES),
    };
    e.classify(&full, vec![classification]).await;
    let rule = testing::rules(&e.path).first().map(|rule| rule.id);
    let start = (e.rules(), e.categories());
    let mut saved: Vec<Saved> = Vec::new();
    let mut changed = true;
    for (at, step) in steps.iter().enumerate() {
        let shown = format!("{subject:?} {:?}", &steps[..=at]);
        match *step {
            Step::Correct => {
                let held = match subject {
                    Subject::Rule => e.rules()[0].0,
                    Subject::Transaction => e.category_of(shop).0.unwrap(),
                };
                let held = CategoryId(held);
                // Dining out and Coffee in turn, so a correction can go away from a category and back.
                let to = if held == DINING { coffee } else { DINING };
                let batch = match (subject, rule) {
                    (Subject::Rule, Some(rule)) => e.correct_rule(&full, rule, held, to).await,
                    _ => e.correct_transaction(&full, shop, held, to).await,
                };
                saved.push(Saved {
                    batch,
                    undid: None,
                    undone_by: None,
                });
                changed = true;
            }
            Step::Undo(place) => {
                let later = (place + 1..saved.len()).any(|later| {
                    saved[later].undid.is_none_or(|undid| undid < place) && stands(&saved, later)
                });
                let before = (e.rules(), e.categories());
                let undone = e.undo(&full, saved[place].batch, false).await.unwrap();
                assert_eq!(!undone.left.is_empty(), later, "{shown}: {undone:?}");
                if later {
                    assert_eq!(undone.batch, None, "{shown}");
                    assert_eq!((e.rules(), e.categories()), before, "{shown}");
                } else {
                    assert!(undone.batch.is_some(), "{shown}: {undone:?}");
                }
                changed = undone.batch.is_some();
                if let Some(batch) = undone.batch {
                    saved[place].undone_by = Some(saved.len());
                    saved.push(Saved {
                        batch,
                        undid: Some(place),
                        undone_by: None,
                    });
                }
            }
        }
    }
    let mut next = Vec::new();
    if changed {
        next.push(Step::Correct);
        next.extend(
            (0..saved.len())
                .filter(|place| saved[*place].undone_by.is_none())
                .map(Step::Undo),
        );
    }
    let shown = format!("{subject:?} {steps:?}");
    for place in (0..saved.len()).rev() {
        if !(saved[place].undid.is_none() && stands(&saved, place)) {
            continue;
        }
        let mut last = place;
        while let Some(undo) = saved[last].undone_by {
            last = undo;
        }
        let undone = e.undo(&full, saved[last].batch, false).await.unwrap();
        assert!(undone.left.is_empty(), "{shown}: {undone:?}");
        assert!(undone.batch.is_some(), "{shown}");
    }
    assert_eq!((e.rules(), e.categories()), start, "{shown}");
    next
}

#[tokio::test]
async fn every_four_steps_of_corrections_undos_and_undos_of_undos_after_each_start_leave_what_stands_and_undo_back_to_the_start()
 {
    // From the first correction, and from a second correction whose undo was undone in turn, so that four more steps reach a correction back to the first one's category that stands again too.
    let starts = [
        vec![Step::Correct],
        vec![Step::Correct, Step::Correct, Step::Undo(1), Step::Undo(2)],
    ];
    for (subject, start) in [Subject::Rule, Subject::Transaction]
        .into_iter()
        .flat_map(|subject| starts.iter().map(move |start| (subject, start)))
    {
        let mut pending = vec![start.clone()];
        let mut runs = 0;
        while let Some(steps) = pending.pop() {
            let next = run_sequence(subject, &steps).await;
            runs += 1;
            if steps.len() < start.len() + 4 {
                pending.extend(next.into_iter().map(|step| {
                    let mut longer = steps.clone();
                    longer.push(step);
                    longer
                }));
            }
        }
        assert!(runs > 50, "{subject:?} {start:?}: {runs}");
    }
}
