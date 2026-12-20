use crate::bank_text::BankText;
use crate::storage::testing::{
    add_account, add_connection, add_transaction, batch_ids, batches, rules, transactions,
};
use crate::storage::{
    Actor, BatchId, CategoryId, DATABASE_FILE, Database, KeyId, Mode, NewBatch, Opened, Operation,
    RuleId, StorageError, TransactionId, open,
};
use proptest::prelude::*;
use rusqlite::{Connection, params};
use std::path::{Path, PathBuf};

struct Setup {
    _dir: tempfile::TempDir,
    path: PathBuf,
    database: Database,
    key: KeyId,
}

/// A database with one full key, made directly, and `descriptions` as transactions in the work queue.
fn setup(descriptions: &[&str]) -> Setup {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(DATABASE_FILE);
    let Opened::Ready(database) = open(&path).unwrap() else {
        panic!("a new database is never newer");
    };
    let conn = Connection::open(&path).unwrap();
    conn.execute(
        "INSERT INTO batches (created_at, actor, operation) VALUES (1, 'owner', 'create_key')",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO keys (name, kind, hash, created_batch_id) VALUES ('claude', 'full', zeroblob(32), last_insert_rowid())",
        [],
    )
    .unwrap();
    let key = KeyId(conn.last_insert_rowid());
    let connection = add_connection(&path, "item-1", "token");
    let account = add_account(&path, connection, "account-1");
    for description in descriptions {
        add_transaction(&path, account, "2026-12-01", description, "posted");
    }
    Setup {
        _dir: dir,
        path,
        database,
        key,
    }
}

impl Setup {
    fn write<T: Send + 'static>(
        &self,
        operation: Operation,
        change: impl FnOnce(&mut crate::storage::Journal<'_>) -> Result<T, StorageError>
        + Send
        + 'static,
    ) -> Result<(Option<BatchId>, T), StorageError> {
        let batch = NewBatch {
            actor: Actor::Agent(self.key),
            operation,
            now: jiff::Timestamp::from_millisecond(1_765_000_000_000).unwrap(),
        };
        self.database
            .write(batch, Mode::Save, change)
            .blocking_recv()
            .unwrap()
    }

    fn undo(&self, target: BatchId) -> Result<(Option<BatchId>, super::Undone), StorageError> {
        self.write(Operation::Undo, move |journal| journal.undo(target))
    }

    fn raw(&self) -> Connection {
        Connection::open(&self.path).unwrap()
    }
}

/// A transaction's category and the batch or the rule that set it.
type Categorized = (TransactionId, Option<i64>, Option<BatchId>, Option<RuleId>);

/// What the owner sees of the categories: each transaction's category and what set it, the rules in force, and the work queue.
#[derive(Debug, PartialEq, Eq)]
struct State {
    categories: Vec<Categorized>,
    rules_in_force: Vec<(RuleId, i64)>,
    queue: Vec<i64>,
}

fn state(path: &Path) -> State {
    let conn = Connection::open(path).unwrap();
    let mut statement = conn
        .prepare("SELECT id FROM work_queue ORDER BY id")
        .unwrap();
    let queue = statement
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    State {
        categories: transactions(path)
            .into_iter()
            .map(|stored| {
                (
                    stored.id,
                    stored.category,
                    stored.category_set_by,
                    stored.category_set_by_rule,
                )
            })
            .collect(),
        rules_in_force: rules(path)
            .into_iter()
            .filter(|rule| rule.in_force)
            .map(|rule| (rule.id, rule.category))
            .collect(),
        queue,
    }
}

const DESCRIPTIONS: [&str; 6] = [
    "SQ *STARBUCKS 1",
    "starbucks   2",
    "COSTA 3",
    "AIRPORT CAFE",
    "AIR CANADA",
    "BOOK SHOP",
];
/// The merchant texts that match each description, in its place: a rule's text is always one its transaction holds.
const TEXTS: [&[&str]; 6] = [
    &["starbucks", "sq *starbucks"],
    &["starbucks"],
    &["COSTA"],
    &["air", "airport cafe"],
    &["air", "air canada"],
    &["book shop"],
];

/// One classification: a transaction by its place, a category, and a choice among the texts that match it, or none for this transaction only.
type Item = (usize, i64, Option<usize>);

fn items() -> impl Strategy<Value = Vec<Item>> {
    prop::collection::vec(
        (0..DESCRIPTIONS.len(), 1..4i64, prop::option::of(0..2usize)),
        1..6,
    )
}

/// Classifies `items` in one agent batch, as the classify operation does: each item first, then the new rules sweep the queue. A rule's category follows its text, so one call never names a text with two categories, and an item whose text a rule in force holds classifies its transaction only, so no item is refused: an error fails the test. Returns the batch when anything changed.
fn classify(setup: &Setup, items: Vec<Item>) -> Option<BatchId> {
    let result = setup.write(Operation::Classify, move |journal| {
        let mut made = Vec::new();
        for (transaction, category, text) in items {
            let id = TransactionId(i64::try_from(transaction).unwrap() + 1);
            let choices = TEXTS[transaction];
            let merchant = text.map(|text| choices[text % choices.len()]);
            let done = match merchant {
                Some(text) => {
                    let category = CategoryId(i64::try_from(text.len() % 3).unwrap() + 1);
                    match journal.classify(id, category, Some(&BankText::new(text.to_owned()))) {
                        Err(StorageError::RuleExists(_)) => journal.classify(id, category, None)?,
                        done => done?,
                    }
                }
                None => journal.classify(id, CategoryId(category), None)?,
            };
            if let super::super::Classified::Rule { id } = done {
                made.push(id);
            }
        }
        journal.sweep_queue(&made)?;
        Ok(())
    });
    result.unwrap().0
}

proptest! {
    #![proptest_config(crate::proptest_cases::config(48))]

    /// The undo property of ADR-0026 decision 2: a batch applied and then undone leaves the state as it was before the batch.
    #[test]
    fn a_batch_applied_and_undone_leaves_the_state_as_it_was(earlier in items(), tested in items()) {
        let setup = setup(&DESCRIPTIONS);
        classify(&setup, earlier);
        let before = state(&setup.path);
        if let Some(batch) = classify(&setup, tested) {
            prop_assert_ne!(&state(&setup.path), &before);
            let (undone, answer) = setup.undo(batch).unwrap();
            prop_assert!(undone.is_some());
            prop_assert!(answer.left.is_empty());
            prop_assert_eq!(state(&setup.path), before);
        } else {
            prop_assert_eq!(state(&setup.path), before);
        }
    }
}

#[test]
fn an_undo_that_would_restore_a_category_set_by_a_rule_out_of_force_is_refused() {
    let setup = setup(&["COFFEE SHOP"]);
    let conn = setup.raw();
    let rule = crate::storage::testing::add_rule(&setup.path, "COFFEE", 2);
    // An agent's undo that cleared the transaction's category, which the rule had set.
    conn.execute(
        "INSERT INTO batches (created_at, actor, agent_key_id, operation) VALUES (5, 'agent', ?1, 'undo')",
        [setup.key.0],
    )
    .unwrap();
    let undo = BatchId(conn.last_insert_rowid());
    conn.execute(
        "INSERT INTO journal_entries (batch_id, transaction_id, field, old_value, new_value) VALUES (?1, 1, 'category', ?2, NULL)",
        params![undo.0, format!(r#"{{"category":2,"set_by":{{"rule":{}}}}}"#, rule.0)],
    )
    .unwrap();
    crate::storage::testing::undo_rule(&setup.path, rule);
    let before = state(&setup.path);

    let error = setup.undo(undo).unwrap_err();

    assert!(
        matches!(error, StorageError::BatchNotUndoable { batch, .. } if batch == undo),
        "{error:?}"
    );
    assert_eq!(state(&setup.path), before);
}

#[test]
fn the_undo_of_a_batch_that_made_a_rule_whose_category_changed_since_is_refused() {
    let setup = setup(&["COFFEE SHOP 1", "COFFEE SHOP 2", "GROCER"]);
    let (made, rule) = setup
        .write(Operation::Classify, |journal| {
            let text = BankText::new("coffee shop".to_owned());
            let super::super::Classified::Rule { id } =
                journal.classify(TransactionId(1), CategoryId(2), Some(&text))?
            else {
                panic!("the rule is made");
            };
            journal.sweep_queue(&[id])?;
            journal.classify(TransactionId(3), CategoryId(1), None)?;
            Ok(id)
        })
        .unwrap();
    setup
        .write(Operation::Correct, move |journal| {
            journal.correct_rule(rule, CategoryId(2), CategoryId(3))
        })
        .unwrap();
    let before = state(&setup.path);

    let error = setup.undo(made.unwrap()).unwrap_err();

    assert!(
        matches!(error, StorageError::BatchNotUndoable { batch, reason } if Some(batch) == made && reason == super::RULE_CHANGED),
        "{error:?}"
    );
    assert_eq!(state(&setup.path), before);
}

/// One correction: a transaction by its place, or the rule made first, and a category.
type Fix = (Option<usize>, i64);

fn fix() -> impl Strategy<Value = Fix> {
    (prop::option::of(0..DESCRIPTIONS.len()), 1..4i64)
}

/// Makes `fix` in one agent batch, expecting the category its record holds, as the correct operation does. A record with no category, or no rule in force, is passed over, so no correction is refused: an error fails the test. Returns the batch when anything changed.
fn correct(setup: &Setup, fix: Fix) -> Option<BatchId> {
    let result = setup.write(Operation::Correct, move |journal| {
        {
            let (transaction, category) = fix;
            let category = CategoryId(category);
            match transaction {
                Some(place) => {
                    let id = TransactionId(i64::try_from(place).unwrap() + 1);
                    let held: Option<i64> = journal.tx.query_row(
                        "SELECT category_id FROM transactions WHERE id = ?1",
                        [id.0],
                        |row| row.get(0),
                    )?;
                    if let Some(held) = held {
                        journal.correct_transaction(id, CategoryId(held), category)?;
                    }
                }
                None => {
                    let held: Option<(i64, i64)> = journal
                        .tx
                        .query_row(
                            "SELECT id, category_id FROM rules WHERE undone_by_batch_id IS NULL ORDER BY id LIMIT 1",
                            [],
                            |row| Ok((row.get(0)?, row.get(1)?)),
                        )
                        .ok();
                    if let Some((rule, held)) = held {
                        journal.correct_rule(RuleId(rule), CategoryId(held), category)?;
                    }
                }
            }
        }
        Ok(())
    });
    result.unwrap().0
}

proptest! {
    #![proptest_config(crate::proptest_cases::config(48))]

    /// The undo property of ADR-0026 decision 2 for a correction: a correction batch applied and then undone leaves the state as it was before the batch.
    #[test]
    fn a_correction_applied_and_undone_leaves_the_state_as_it_was(earlier in items(), tested in fix()) {
        let setup = setup(&DESCRIPTIONS);
        classify(&setup, earlier);
        let before = state(&setup.path);
        if let Some(batch) = correct(&setup, tested) {
            prop_assert_ne!(&state(&setup.path), &before);
            let (undone, answer) = setup.undo(batch).unwrap();
            prop_assert!(undone.is_some());
            prop_assert!(answer.left.is_empty());
            prop_assert_eq!(state(&setup.path), before);
        } else {
            prop_assert_eq!(state(&setup.path), before);
        }
    }
}

#[test]
fn an_entry_that_an_agent_change_never_writes_is_an_internal_error() {
    let setup = setup(&["COFFEE SHOP"]);
    let conn = setup.raw();
    conn.execute(
        "INSERT INTO batches (created_at, actor, agent_key_id, operation) VALUES (5, 'agent', ?1, 'classify')",
        [setup.key.0],
    )
    .unwrap();
    let batch = BatchId(conn.last_insert_rowid());
    conn.execute(
        "INSERT INTO journal_entries (batch_id, account_id, field, old_value, new_value) VALUES (?1, 1, 'closed', 'false', 'true')",
        [batch.0],
    )
    .unwrap();

    let error = setup.undo(batch).unwrap_err();

    assert!(matches!(error, StorageError::Internal(_)), "{error:?}");
}

#[test]
fn a_walk_back_to_a_batch_with_no_entry_on_the_transaction_and_no_carry_to_it_is_an_internal_error()
{
    let setup = setup(&["GROCER"]);
    let conn = setup.raw();
    let batch = |operation: &str| {
        conn.execute(
            "INSERT INTO batches (created_at, actor, agent_key_id, operation) VALUES (5, 'agent', ?1, ?2)",
            params![setup.key.0, operation],
        )
        .unwrap();
        conn.last_insert_rowid()
    };
    // The batch that set the category wrote no entry on the transaction and carried none to it, and its undo stands.
    let set = batch("classify");
    let undo = batch("undo");
    let corrected = batch("correct");
    conn.execute(
        "UPDATE batches SET undone_by_batch_id = ?1 WHERE id = ?2",
        [undo, set],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO journal_entries (batch_id, transaction_id, field, old_value, new_value) VALUES (?1, 1, 'category', ?2, ?3)",
        params![
            corrected,
            format!(r#"{{"category":2,"set_by":{{"batch":{set}}}}}"#),
            format!(r#"{{"category":3,"set_by":{{"batch":{corrected}}}}}"#)
        ],
    )
    .unwrap();
    conn.execute(
        "UPDATE transactions SET category_id = 3, category_set_by_batch_id = ?1 WHERE id = 1",
        [corrected],
    )
    .unwrap();
    let before = state(&setup.path);

    let error = setup.undo(BatchId(corrected)).unwrap_err();

    let StorageError::Internal(source) = &error else {
        panic!("{error:?}");
    };
    let message = source.to_string();
    assert!(
        message.contains(&format!("batch {set}")) && message.contains("transaction 1"),
        "{message}"
    );
    assert_eq!(state(&setup.path), before);
}

#[test]
fn a_repair_or_a_removal_of_a_connection_is_never_undone() {
    let setup = setup(&[]);
    let at = jiff::Timestamp::from_millisecond(1_765_000_000_000).unwrap();
    let repaired = add_connection(&setup.path, "item-repaired", "token-repaired");
    let new = crate::storage::NewSignIn {
        kind: crate::storage::SignInKind::Repair(repaired),
        link_token: crate::secret::Secret::new("link".to_owned()),
        url: crate::secret::Secret::new("https://hosted.plaid.example/link/1".to_owned()),
        expires_at: at,
        now: at,
    };
    let (session, _) = setup
        .database
        .start_sign_in(new)
        .blocking_recv()
        .unwrap()
        .unwrap();
    setup
        .database
        .finish_repair(session.id, at)
        .blocking_recv()
        .unwrap()
        .unwrap();
    let repair_batch = BatchId(*batch_ids(&setup.path).last().unwrap());
    let removed = add_connection(&setup.path, "item-removed", "token-removed");
    assert!(
        setup
            .database
            .remove_connection(removed, at)
            .blocking_recv()
            .unwrap()
            .unwrap()
    );
    let remove_batch = BatchId(*batch_ids(&setup.path).last().unwrap());
    let stored = batches(&setup.path);
    let operation = |batch: BatchId| {
        stored[usize::try_from(batch.0 - 1).unwrap()]
            .operation
            .clone()
    };
    assert_eq!(operation(repair_batch), "repair_connection");
    assert_eq!(operation(remove_batch), "remove_connection");
    let before = batch_ids(&setup.path).len();
    for refused in [repair_batch, remove_batch] {
        let error = setup.undo(refused).unwrap_err();
        assert!(
            matches!(error, StorageError::BatchNotUndoable { batch, .. } if batch == refused),
            "{error:?}"
        );
    }
    assert_eq!(batch_ids(&setup.path).len(), before);
}
