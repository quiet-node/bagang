use super::NOT_AN_OWNER_UNDO;
use crate::bank_text::BankText;
use crate::money::Cents;
use crate::storage::testing::{
    StoredEntry, account_closed, batches, duplicates, entries, file_imports, transactions,
};
use crate::storage::undo::Undone;
use crate::storage::{
    AccountId, Actor, BatchId, DATABASE_FILE, Database, Format, ImportId, ImportedRow, KeyId, Mode,
    NewBatch, Opened, Operation, Record, StorageError, TransactionId, open,
};
use proptest::prelude::*;
use rusqlite::{Connection, params};
use std::path::{Path, PathBuf};

struct Setup {
    _dir: tempfile::TempDir,
    path: PathBuf,
    database: Database,
    accounts: Vec<AccountId>,
}

fn now() -> jiff::Timestamp {
    jiff::Timestamp::from_millisecond(1_765_000_000_000).unwrap()
}

/// A database with `count` open accounts that no provider supplies, each made by the owner.
fn setup(count: usize) -> Setup {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(DATABASE_FILE);
    let Opened::Ready(database) = open(&path).unwrap() else {
        panic!("a new database is never newer");
    };
    let mut setup = Setup {
        _dir: dir,
        path,
        database,
        accounts: Vec::new(),
    };
    for index in 0..count {
        let name = format!("Account {index}");
        let (_, account) = setup
            .write(Actor::Owner, Operation::CreateAccount, move |journal| {
                journal.create_account(&name)
            })
            .unwrap();
        setup.accounts.push(account);
    }
    setup
}

impl Setup {
    fn write<T: Send + 'static>(
        &self,
        actor: Actor,
        operation: Operation,
        change: impl FnOnce(&mut crate::storage::Journal<'_>) -> Result<T, StorageError>
        + Send
        + 'static,
    ) -> Result<(Option<BatchId>, T), StorageError> {
        let batch = NewBatch {
            actor,
            operation,
            now: now(),
        };
        self.database
            .write(batch, Mode::Save, change)
            .blocking_recv()
            .unwrap()
    }

    /// Imports one row of `amount` cents into `account` and returns the import.
    fn import(&self, account: AccountId, amount: i64) -> ImportId {
        self.import_on(account, amount, "2026-12-01")
    }

    /// Imports one row of `amount` cents posted on `posted` into `account` and returns the import.
    fn import_on(&self, account: AccountId, amount: i64, posted: &str) -> ImportId {
        let rows = vec![ImportedRow {
            identifier: None,
            posted: posted.parse().unwrap(),
            amount: Cents::new(amount),
            description: BankText::new("COFFEE".to_owned()),
        }];
        self.write(Actor::Owner, Operation::ImportFile, move |journal| {
            journal.import_file(account, "april.csv", Format::Csv, &rows)
        })
        .unwrap()
        .1
        .import
    }

    fn exclude(&self, import: ImportId) -> BatchId {
        let (batch, excluded) = self
            .write(Actor::Owner, Operation::ExcludeImport, move |journal| {
                journal.exclude_import(import)
            })
            .unwrap();
        assert!(excluded);
        batch.unwrap()
    }

    fn close(&self, account: AccountId) -> BatchId {
        let (batch, closed) = self
            .write(Actor::Owner, Operation::CloseAccount, move |journal| {
                journal.close_account(account)
            })
            .unwrap();
        assert!(closed);
        batch.unwrap()
    }

    /// Marks `transaction` as a duplicate of `of`, and returns the batch, or none when the mark changes nothing.
    fn mark(
        &self,
        transaction: TransactionId,
        of: TransactionId,
    ) -> Result<Option<BatchId>, StorageError> {
        self.write(Actor::Owner, Operation::MarkDuplicate, move |journal| {
            journal.mark_duplicate(transaction, of)
        })
        .map(|(batch, _)| batch)
    }

    fn undo(&self, target: BatchId) -> Result<(Option<BatchId>, Undone), StorageError> {
        self.write(Actor::Owner, Operation::Undo, move |journal| {
            journal.owner_undo(target)
        })
    }

    fn raw(&self) -> Connection {
        Connection::open(&self.path).unwrap()
    }

    /// Writes a batch with no entries, as `actor` and named `operation`, and returns it.
    fn seed(&self, actor: &str, key: Option<KeyId>, operation: &str) -> BatchId {
        let conn = self.raw();
        conn.execute(
            "INSERT INTO batches (created_at, actor, agent_key_id, operation) VALUES (1, ?1, ?2, ?3)",
            params![actor, key.map(|key| key.0), operation],
        )
        .unwrap();
        BatchId(conn.last_insert_rowid())
    }
}

/// What an owner batch changes: whether each import is excluded, whether each account is closed, the transaction each transaction is marked as a duplicate of, and whether each transaction is counted.
#[derive(Debug, PartialEq, Eq)]
struct State {
    excluded: Vec<bool>,
    closed: Vec<bool>,
    duplicates: Vec<Option<TransactionId>>,
    counted: Vec<bool>,
}

fn state(path: &Path, accounts: &[AccountId]) -> State {
    State {
        excluded: file_imports(path)
            .iter()
            .map(|import| import.excluded)
            .collect(),
        closed: accounts
            .iter()
            .map(|account| account_closed(path, *account))
            .collect(),
        duplicates: duplicates(path),
        counted: transactions(path)
            .iter()
            .map(|transaction| transaction.counted)
            .collect(),
    }
}

#[test]
fn undoing_an_exclusion_counts_the_import_s_transactions_again_and_journals_it_in_a_new_batch() {
    let setup = setup(1);
    let import = setup.import(setup.accounts[0], 1234);
    let excluded = setup.exclude(import);
    assert!(!transactions(&setup.path)[0].counted);
    let (batch, undone) = setup.undo(excluded).unwrap();
    let batch = batch.unwrap();
    assert_eq!(
        undone,
        Undone {
            restored: 1,
            left: Vec::new()
        }
    );
    assert!(transactions(&setup.path)[0].counted);
    assert!(!file_imports(&setup.path)[0].excluded);
    assert_eq!(
        entries(&setup.path).last().unwrap(),
        &StoredEntry {
            batch: batch.0,
            record: ("file_import_id", import.0),
            field: Some("excluded".to_owned()),
            old: Some("true".to_owned()),
            new: Some("false".to_owned()),
        }
    );
    let stored = batches(&setup.path);
    let made = &stored[usize::try_from(batch.0 - 1).unwrap()];
    assert_eq!(
        (made.actor.as_str(), made.operation.as_str()),
        ("owner", "undo")
    );
    let undone_by: Option<i64> = setup
        .raw()
        .query_row(
            "SELECT undone_by_batch_id FROM batches WHERE id = ?1",
            [excluded.0],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(undone_by, Some(batch.0));
}

#[test]
fn an_import_whose_exclusion_was_undone_can_be_excluded_again() {
    let setup = setup(1);
    let import = setup.import(setup.accounts[0], 1234);
    let excluded = setup.exclude(import);
    setup.undo(excluded).unwrap();
    let again = setup.exclude(import);
    assert!(again > excluded);
    assert!(!transactions(&setup.path)[0].counted);
    setup.undo(again).unwrap();
    assert!(transactions(&setup.path)[0].counted);
}

#[test]
fn undoing_the_close_of_an_account_opens_it_again() {
    let setup = setup(1);
    let account = setup.accounts[0];
    let closed = setup.close(account);
    let (batch, undone) = setup.undo(closed).unwrap();
    assert_eq!(undone.restored, 1);
    assert!(!account_closed(&setup.path, account));
    assert_eq!(
        entries(&setup.path).last().unwrap(),
        &StoredEntry {
            batch: batch.unwrap().0,
            record: ("account_id", account.0),
            field: Some("closed".to_owned()),
            old: Some("true".to_owned()),
            new: Some("false".to_owned()),
        }
    );
    setup.import(account, 1234);
}

#[test]
fn undoing_a_duplicate_mark_counts_the_transaction_again_and_journals_it_in_a_new_batch() {
    let setup = setup(1);
    let account = setup.accounts[0];
    setup.import_on(account, 1234, "2026-12-01");
    setup.import_on(account, 1234, "2026-12-03");
    let held = transactions(&setup.path);
    let (kept, copy) = (held[0].id, held[1].id);
    let marked = setup.mark(copy, kept).unwrap().unwrap();
    assert!(!transactions(&setup.path)[1].counted);

    let (batch, undone) = setup.undo(marked).unwrap();
    assert_eq!(
        undone,
        Undone {
            restored: 1,
            left: Vec::new()
        }
    );
    assert!(transactions(&setup.path)[1].counted);
    assert_eq!(duplicates(&setup.path), [None, None]);
    assert_eq!(
        entries(&setup.path).last().unwrap(),
        &StoredEntry {
            batch: batch.unwrap().0,
            record: ("transaction_id", copy.0),
            field: Some("duplicate_of".to_owned()),
            old: Some(kept.0.to_string()),
            new: None,
        }
    );
    let again = setup.undo(marked).unwrap_err();
    assert!(
        matches!(again, StorageError::AlreadyUndone { batch, by } if batch == marked && Some(by) == undone_batch(&setup, marked)),
        "{again:?}"
    );
    let remarked = setup.mark(copy, kept).unwrap().unwrap();
    assert!(remarked > marked, "a mark undone can be made again");
    assert!(!transactions(&setup.path)[1].counted);
}

/// The batch that undid `batch`, if any.
fn undone_batch(setup: &Setup, batch: BatchId) -> Option<BatchId> {
    setup
        .raw()
        .query_row(
            "SELECT undone_by_batch_id FROM batches WHERE id = ?1",
            [batch.0],
            |row| row.get::<_, Option<i64>>(0),
        )
        .unwrap()
        .map(BatchId)
}

#[test]
fn a_batch_undone_already_is_refused_with_the_batch_that_undid_it_and_nothing_is_written() {
    let setup = setup(1);
    let closed = setup.close(setup.accounts[0]);
    let (by, _) = setup.undo(closed).unwrap();
    let before = entries(&setup.path).len();
    let error = setup.undo(closed).unwrap_err();
    assert!(
        matches!(error, StorageError::AlreadyUndone { batch, by: undid } if batch == closed && Some(undid) == by),
        "{error:?}"
    );
    assert_eq!(entries(&setup.path).len(), before);
}

#[test]
fn an_unknown_batch_is_refused() {
    let setup = setup(0);
    let error = setup.undo(BatchId(99)).unwrap_err();
    assert!(
        matches!(error, StorageError::BatchNotFound(BatchId(99))),
        "{error:?}"
    );
}

#[test]
fn every_batch_but_an_owner_s_exclusion_or_close_is_refused_and_nothing_is_written() {
    let setup = setup(0);
    let conn = setup.raw();
    let created = setup.seed("owner", None, "create_key");
    conn.execute(
        "INSERT INTO keys (name, kind, hash, created_batch_id) VALUES ('claude', 'full', zeroblob(32), ?1)",
        [created.0],
    )
    .unwrap();
    let key = KeyId(conn.last_insert_rowid());
    let mut refused = vec![created];
    for operation in [
        "create_key",
        "remove_key",
        "edit_categories",
        "restore",
        "create_account",
        "import_file",
        "connect_bank",
        "repair_connection",
        "remove_connection",
        "undo",
    ] {
        refused.push(setup.seed("owner", None, operation));
    }
    refused.push(setup.seed("engine", None, "provider_sync"));
    refused.push(setup.seed("engine", None, "restore"));
    for operation in [
        "classify",
        "correct",
        "undo",
        "exclude_import",
        "close_account",
        "mark_duplicate",
    ] {
        refused.push(setup.seed("agent", Some(key), operation));
    }
    let before = (entries(&setup.path).len(), batches(&setup.path).len());
    for target in refused {
        let error = setup.undo(target).unwrap_err();
        assert!(
            matches!(error, StorageError::BatchNotUndoable { batch, reason } if batch == target && reason == NOT_AN_OWNER_UNDO),
            "{target:?}: {error:?}"
        );
    }
    assert_eq!(
        (entries(&setup.path).len(), batches(&setup.path).len()),
        before
    );
}

#[test]
fn an_owner_undo_batch_is_not_undone_in_turn() {
    let setup = setup(1);
    let closed = setup.close(setup.accounts[0]);
    let (undo, _) = setup.undo(closed).unwrap();
    let error = setup.undo(undo.unwrap()).unwrap_err();
    assert!(
        matches!(error, StorageError::BatchNotUndoable { reason, .. } if reason == NOT_AN_OWNER_UNDO),
        "{error:?}"
    );
    assert!(!account_closed(&setup.path, setup.accounts[0]));
}

/// Changes `account`'s closed state in a new batch of the engine named `operation`, with its journal entry, as a connect that reopens it or a removal of its connection would.
fn set_closed(setup: &Setup, account: AccountId, operation: Operation, closed: bool) {
    setup
        .write(Actor::Owner, operation, move |journal| {
            journal.tx.execute(
                "UPDATE accounts SET closed = ?1 WHERE id = ?2",
                params![closed, account.0],
            )?;
            journal.record(
                Record::Account(account),
                Some("closed"),
                Some(&serde_json::json!(!closed)),
                Some(&serde_json::json!(closed)),
            )
        })
        .unwrap();
}

#[test]
fn an_account_reopened_and_closed_again_since_the_batch_is_left_as_it_is_and_reported() {
    let setup = setup(1);
    let account = setup.accounts[0];
    let closed = setup.close(account);
    set_closed(&setup, account, Operation::ConnectBank, false);
    set_closed(&setup, account, Operation::RemoveConnection, true);
    let (batch, undone) = setup.undo(closed).unwrap();
    assert_eq!(batch, None, "an undo that restores nothing saves nothing");
    assert_eq!(
        undone,
        Undone {
            restored: 0,
            left: vec![Record::Account(account)]
        }
    );
    assert!(account_closed(&setup.path, account));
}

#[test]
fn an_account_reopened_since_the_batch_is_left_as_it_is_and_reported() {
    let setup = setup(1);
    let account = setup.accounts[0];
    let closed = setup.close(account);
    set_closed(&setup, account, Operation::ConnectBank, false);
    let (_, undone) = setup.undo(closed).unwrap();
    assert_eq!(undone.left, vec![Record::Account(account)]);
    assert!(!account_closed(&setup.path, account));
}

/// One owner change of the property test: exclude the import of an account, close an account, or mark one transaction as a duplicate of another, by index.
#[derive(Clone, Copy, Debug)]
enum Step {
    Exclude(usize),
    Close(usize),
    Mark(usize, usize),
}

fn step() -> impl Strategy<Value = Step> {
    prop_oneof![
        (0..3usize).prop_map(Step::Exclude),
        (0..3usize).prop_map(Step::Close),
        (0..3usize, 0..3usize).prop_map(|(transaction, of)| Step::Mark(transaction, of)),
    ]
}

fn steps() -> impl Strategy<Value = Vec<Step>> {
    prop::collection::vec(step(), 0..6)
}

impl Setup {
    /// Applies `step` and returns its batch, or none when it changes nothing or is refused.
    fn apply(&self, step: Step, imports: &[ImportId]) -> Option<BatchId> {
        match step {
            Step::Exclude(index) => {
                let import = imports[index];
                self.write(Actor::Owner, Operation::ExcludeImport, move |journal| {
                    journal.exclude_import(import)
                })
                .unwrap()
                .0
            }
            Step::Close(index) => {
                let account = self.accounts[index];
                self.write(Actor::Owner, Operation::CloseAccount, move |journal| {
                    journal.close_account(account)
                })
                .unwrap()
                .0
            }
            Step::Mark(transaction, of) => {
                let held = transactions(&self.path);
                self.mark(held[transaction].id, held[of].id).ok().flatten()
            }
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(48))]

    /// ADR-0026 decision 2: an owner batch applied and then undone leaves the state as it was.
    #[test]
    fn an_owner_batch_applied_and_undone_leaves_the_state_as_it_was(earlier in steps(), tested in step()) {
        let setup = setup(3);
        let imports: Vec<ImportId> = setup
            .accounts
            .iter()
            .zip([1234, 1234, -500])
            .map(|(account, amount)| setup.import(*account, amount))
            .collect();
        for step in earlier {
            setup.apply(step, &imports);
        }
        let before = state(&setup.path, &setup.accounts);
        if let Some(batch) = setup.apply(tested, &imports) {
            prop_assert_ne!(&state(&setup.path, &setup.accounts), &before);
            let (_, undone) = setup.undo(batch).unwrap();
            prop_assert!(undone.left.is_empty());
        }
        prop_assert_eq!(state(&setup.path, &setup.accounts), before);
    }
}
