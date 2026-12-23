use super::NOT_AN_OWNER_UNDO;
use crate::bank_text::BankText;
use crate::money::Cents;
use crate::storage::testing::{
    self, StoredEntry, account_closed, batches, duplicates, entries, file_imports, transactions,
};
use crate::storage::undo::Undone;
use crate::storage::{
    AccountId, Actor, AnsweredBy, BatchId, CategoryChange, CategoryId, CategoryKind, DATABASE_FILE,
    Database, Format, ImportId, ImportedRow, KeyId, KeyKind, Mode, NewBatch, Opened, Operation,
    Record, StorageError, TransactionId, open,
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

/// The database at `path` in `dir`, made or upgraded as it opens.
fn opened(dir: tempfile::TempDir, path: PathBuf) -> Setup {
    let Opened::Ready(database) = open(&path).unwrap() else {
        panic!("the database is never newer than the engine");
    };
    Setup {
        _dir: dir,
        path,
        database,
        accounts: Vec::new(),
    }
}

/// A database with `count` open accounts that no provider supplies, each made by the owner.
fn setup(count: usize) -> Setup {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(DATABASE_FILE);
    let mut setup = opened(dir, path);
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
        self.import_rows(account, &[amount], posted)
    }

    /// Imports one row of each of `amounts`, in cents, posted on `posted` into `account`, in one import, and returns the import.
    fn import_rows(&self, account: AccountId, amounts: &[i64], posted: &str) -> ImportId {
        let rows: Vec<_> = amounts
            .iter()
            .map(|amount| ImportedRow {
                identifier: None,
                posted: posted.parse().unwrap(),
                amount: Cents::new(*amount),
                description: BankText::new("COFFEE".to_owned()),
            })
            .collect();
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

    /// Separates `transaction` from `from` on the owner's word, and returns the batch, or none when nothing changes, and whether the mark ended.
    fn separate(
        &self,
        transaction: TransactionId,
        from: TransactionId,
    ) -> Result<(Option<BatchId>, bool), StorageError> {
        self.write(Actor::Owner, Operation::SeparatePurchases, move |journal| {
            journal.separate_purchases(transaction, from)
        })
    }

    fn undo(&self, target: BatchId) -> Result<(Option<BatchId>, Undone), StorageError> {
        self.write(Actor::Owner, Operation::Undo, move |journal| {
            journal.owner_undo(target)
        })
    }

    /// Undoes `target`, a duplicate mark or a separation, which the owner's undo itself refuses.
    fn undo_with_marks(&self, target: BatchId) -> Result<(Option<BatchId>, Undone), StorageError> {
        self.write(Actor::Owner, Operation::Undo, move |journal| {
            journal.owner_undo_with_marks(target)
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

    let (batch, undone) = setup.undo_with_marks(marked).unwrap();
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
    let again = setup.undo_with_marks(marked).unwrap_err();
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
        "mark_duplicate",
        "separate_purchases",
    ] {
        refused.push(setup.seed("owner", None, operation));
    }
    refused.push(setup.seed("engine", None, "provider_sync"));
    refused.push(setup.seed("engine", None, "restore"));
    refused.push(setup.seed("engine", None, "end_duplicate_marks"));
    for operation in [
        "classify",
        "correct",
        "undo",
        "exclude_import",
        "close_account",
        "mark_duplicate",
        "separate_purchases",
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

/// The upgrade that ends every mark leaves the owner's old batches in the journal: none of them, nor the batch that ended the marks, can be undone, so no mark comes back and no count changes (ADR-0006 decision 9).
#[test]
fn an_old_mark_separation_or_their_undo_is_refused_after_the_upgrade_and_nothing_is_written() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(DATABASE_FILE);
    drop(testing::marked_folder(&path));
    let setup = opened(dir, path);
    let state = || {
        (
            entries(&setup.path),
            batches(&setup.path).len(),
            duplicates(&setup.path),
            transactions(&setup.path),
        )
    };
    let before = state();
    let old: Vec<(i64, String)> = setup
        .raw()
        .prepare(
            "SELECT id, operation FROM batches
             WHERE operation IN ('mark_duplicate', 'separate_purchases', 'undo', 'end_duplicate_marks')
             ORDER BY id",
        )
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(
        old.iter().map(|(batch, _)| *batch).collect::<Vec<_>>(),
        [3, 4, 5, 6, 7, 8, 10, 11, 12, 13]
    );
    for (batch, operation) in old {
        let target = BatchId(batch);
        let error = setup
            .write(Actor::Owner, Operation::Undo, move |journal| {
                journal.owner_undo(target)
            })
            .unwrap_err();
        assert!(
            matches!(error, StorageError::BatchNotUndoable { batch, reason } if batch == target && reason == NOT_AN_OWNER_UNDO),
            "{operation} {batch}: {error:?}"
        );
    }
    assert_eq!(state(), before);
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

/// One owner change of the property test: exclude the import of an account, close an account, mark one transaction as a duplicate of another, or separate one transaction from another, by index.
#[derive(Clone, Copy, Debug)]
enum Step {
    Exclude(usize),
    Close(usize),
    Mark(usize, usize),
    Separate(usize, usize),
}

fn step() -> impl Strategy<Value = Step> {
    prop_oneof![
        (0..3usize).prop_map(Step::Exclude),
        (0..3usize).prop_map(Step::Close),
        (0..3usize, 0..3usize).prop_map(|(transaction, of)| Step::Mark(transaction, of)),
        (0..3usize, 0..3usize).prop_map(|(transaction, from)| Step::Separate(transaction, from)),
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
                match self.write(Actor::Owner, Operation::ExcludeImport, move |journal| {
                    journal.exclude_import(import)
                }) {
                    Ok((batch, _)) => batch,
                    Err(StorageError::ExclusionLeavesUncounted { .. }) => None,
                    Err(error) => panic!("{error:?}"),
                }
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
            Step::Separate(transaction, from) => {
                let held = transactions(&self.path);
                self.separate(held[transaction].id, held[from].id)
                    .ok()
                    .and_then(|(batch, _)| batch)
            }
        }
    }
}

proptest! {
    #![proptest_config(crate::proptest_cases::config(48))]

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
            let applied = state(&setup.path, &setup.accounts);
            prop_assert_ne!(&applied, &before);
            let undo = match tested {
                Step::Exclude(_) | Step::Close(_) => setup.undo(batch),
                Step::Mark(..) | Step::Separate(..) => setup.undo_with_marks(batch),
            };
            match undo {
                Ok((_, undone)) => prop_assert!(undone.left.is_empty()),
                // The undo of a separation whose kept transaction is not counted, as when its import is excluded, is refused and changes nothing (ADR-0006 decision 9).
                Err(StorageError::UndoKeptNotCounted { of, .. }) => {
                    prop_assert!(matches!(tested, Step::Separate(..)));
                    prop_assert!(!transactions(&setup.path).iter().any(|stored| stored.id == of && stored.counted));
                    prop_assert_eq!(state(&setup.path, &setup.accounts), applied);
                    return Ok(());
                }
                Err(error) => prop_assert!(false, "{error:?}"),
            }
        }
        prop_assert_eq!(state(&setup.path, &setup.accounts), before);
    }

    /// ADR-0006 decision 9: after any later owner changes, the owner's undo of a separation either marks the transaction again onto a kept transaction that is counted, or leaves a transaction marked since as it is, or is refused while the kept transaction is not counted and changes nothing, so it never builds a mark onto a transaction that is not counted, such as two transactions marked as duplicates of each other.
    #[test]
    fn the_owner_s_undo_of_a_separation_after_later_changes_never_keeps_a_transaction_that_is_not_counted(
        earlier in steps(),
        (marked, kept) in (0..3usize, 0..3usize),
        later in steps(),
    ) {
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
        let Some(_) = setup.apply(Step::Mark(marked, kept), &imports) else {
            return Ok(());
        };
        let held = transactions(&setup.path);
        let (marked, kept) = (held[marked].id, held[kept].id);
        let separation = setup.separate(marked, kept).unwrap().0.unwrap();
        for step in later {
            setup.apply(step, &imports);
        }
        let before = snapshot(&setup);

        match setup.undo_with_marks(separation) {
            Ok((_, undone)) if undone.left.is_empty() => {
                prop_assert_eq!(duplicates(&setup.path)[index(marked)], Some(kept));
                prop_assert!(transactions(&setup.path)[index(kept)].counted, "the kept transaction is counted");
            }
            Ok((_, undone)) => {
                prop_assert_eq!(undone.left, [Record::Transaction(marked)]);
                prop_assert_eq!(snapshot(&setup).0, before.0, "a transaction marked since is left as it is");
            }
            Err(StorageError::UndoKeptNotCounted { batch, transaction, of }) => {
                prop_assert_eq!((batch, transaction, of), (separation, marked, kept));
                prop_assert!(!transactions(&setup.path)[index(kept)].counted);
                prop_assert_eq!(snapshot(&setup), before, "the refusal changes nothing");
                prop_assert_eq!(undone_batch(&setup, separation), None);
            }
            Err(error) => prop_assert!(false, "{error:?}"),
        }
    }
}

/// The place of `transaction` among the stored transactions, which are numbered from 1.
fn index(transaction: TransactionId) -> usize {
    usize::try_from(transaction.0 - 1).unwrap()
}

#[test]
fn the_undo_of_a_mark_whose_kept_transaction_was_marked_since_is_refused_naming_the_copies_and_nothing_changes()
 {
    let setup = setup(1);
    let account = setup.accounts[0];
    for posted in ["2026-12-01", "2026-12-02", "2026-12-03"] {
        setup.import_on(account, 1234, posted);
    }
    let held = transactions(&setup.path);
    let (a, b, c) = (held[0].id, held[1].id, held[2].id);
    let first = setup.mark(a, b).unwrap().unwrap();
    let second = setup.mark(b, c).unwrap().unwrap();
    let before = (
        state(&setup.path, &setup.accounts),
        entries(&setup.path).len(),
        batches(&setup.path).len(),
    );

    let error = setup.undo_with_marks(first).unwrap_err();

    assert!(
        matches!(&error, StorageError::UndoWouldCountTwice { batch, transactions, .. } if *batch == first && *transactions == vec![a, c]),
        "{error:?}"
    );
    assert_eq!(
        (
            state(&setup.path, &setup.accounts),
            entries(&setup.path).len(),
            batches(&setup.path).len(),
        ),
        before
    );
    setup.undo_with_marks(second).unwrap();
    let (_, undone) = setup.undo_with_marks(first).unwrap();
    assert_eq!(undone.restored, 1);
    assert_eq!(
        transactions(&setup.path)
            .iter()
            .map(|stored| stored.counted)
            .collect::<Vec<_>>(),
        [true, true, true]
    );
}

#[test]
fn the_undo_of_a_mark_whose_kept_transaction_was_marked_of_one_no_longer_counted_is_refused_too() {
    let setup = setup(2);
    // One file reports all three, so its exclusion leaves no purchase a live source reports counted nowhere (ADR-0006 decision 15).
    let other = setup.import_rows(setup.accounts[1], &[1234, 1235, 1236], "2026-12-03");
    let held = transactions(&setup.path);
    let (a, b, c) = (held[0].id, held[1].id, held[2].id);
    let first = setup.mark(a, b).unwrap().unwrap();
    setup.mark(b, c).unwrap().unwrap();
    let excluded = setup.exclude(other);
    let before = state(&setup.path, &setup.accounts);

    // The undo would count A beside C once the owner undid the exclusion.
    let error = setup.undo_with_marks(first).unwrap_err();

    assert!(
        matches!(&error, StorageError::UndoWouldCountTwice { batch, transactions, .. } if *batch == first && *transactions == vec![a, c]),
        "{error:?}"
    );
    assert_eq!(state(&setup.path, &setup.accounts), before);
    setup.undo(excluded).unwrap();
    assert_eq!(
        transactions(&setup.path)
            .iter()
            .map(|stored| stored.counted)
            .collect::<Vec<_>>(),
        [false, false, true],
        "the purchase is counted once"
    );
}

// The owner's undo of a mark between two purchases one provider connection reports, after the provider's link left the kept one (ADR-0006 decisions 6 and 9, #184).

/// The provider's purchase `id` of `amount` cents, posted on 2026-12-01 in the account `acct-1`.
fn purchase(id: &str, amount: i64) -> crate::plaid::Transaction {
    crate::plaid::Transaction {
        transaction_id: id.to_owned(),
        account_id: "acct-1".to_owned(),
        amount: Cents::new(amount),
        date: "2026-12-01".parse().unwrap(),
        authorized_date: None,
        description: BankText::new("COFFEE".to_owned()),
        pending: false,
        pending_transaction_id: None,
    }
}

impl Setup {
    /// Adds a provider connection with one account, `acct-1`, and returns both.
    fn bank(&self) -> (crate::storage::ConnectionId, AccountId) {
        let connection = testing::add_connection(&self.path, "item-1", "token");
        let account = testing::add_account(&self.path, connection, "acct-1");
        (connection, account)
    }

    /// Applies one update of `connection` that adds `added`, sends `modified` again, and removes the purchases it supplied under `removed`.
    fn provider_update(
        &self,
        connection: crate::storage::ConnectionId,
        added: Vec<crate::plaid::Transaction>,
        modified: Vec<crate::plaid::Transaction>,
        removed: &[&str],
    ) {
        let from = testing::connection(&self.path, connection).cursor;
        let changes = crate::plaid::Changes {
            added,
            modified,
            removed: removed
                .iter()
                .map(|id| crate::plaid::Removed {
                    transaction_id: (*id).to_owned(),
                })
                .collect(),
            skipped: crate::plaid::Skipped::default(),
            refused: Vec::new(),
            cursor: format!("{from}+"),
            history: crate::plaid::History::Complete,
        };
        self.database
            .apply_changes(connection, "item-1".to_owned(), from, changes, now())
            .blocking_recv()
            .unwrap()
            .unwrap();
    }

    /// The count and the total, in cents, of the counted set.
    fn counted(&self) -> (i64, i64) {
        self.raw()
            .query_row(
                "SELECT count(*), coalesce(sum(amount), 0) FROM counted_transactions",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap()
    }

    /// Each provider link as (transaction, identifier, live), in the order stored.
    fn provider_links(&self) -> Vec<(i64, String, bool)> {
        let conn = self.raw();
        let mut statement = conn
            .prepare(
                "SELECT transaction_id, source_identifier, removed_at IS NULL FROM transaction_links
                 WHERE provider_connection_id IS NOT NULL ORDER BY id",
            )
            .unwrap();
        statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }
}

/// The provider's two purchases at 1.00, `p-1` (T1) and `p-2` (T2), T1 marked by the owner as a duplicate of T2, a file's purchase at 1.01 (T3), and the provider's correction of `p-2` to 1.01, which moves its link from T2 to T3 (ADR-0006 decision 6). The provider's purchase at 1.00 is then counted nowhere. Returns the connection and the mark's batch.
fn a_provider_copy_marked_onto_its_other_copy_the_provider_corrects_onto_a_file_s_copy(
    setup: &Setup,
) -> (crate::storage::ConnectionId, BatchId) {
    let (connection, account) = setup.bank();
    setup.provider_update(
        connection,
        vec![purchase("p-1", 100), purchase("p-2", 100)],
        vec![],
        &[],
    );
    let mark = setup
        .mark(TransactionId(1), TransactionId(2))
        .unwrap()
        .unwrap();
    setup.import(account, 101);
    setup.provider_update(connection, vec![], vec![purchase("p-2", 101)], &[]);
    assert_eq!(
        setup.provider_links(),
        [
            (1, "p-1".to_owned(), true),
            (2, "p-2".to_owned(), false),
            (3, "p-2".to_owned(), true)
        ],
        "the correction moves p-2 onto T3, the file's copy"
    );
    assert_eq!(
        setup.counted(),
        (1, 101),
        "the provider's purchase at 1.00 is counted nowhere"
    );
    (connection, mark)
}

#[test]
fn undoing_a_mark_between_two_purchases_the_provider_reports_counts_both_after_its_link_left_the_kept_one()
 {
    let setup = setup(0);
    let (_, mark) =
        a_provider_copy_marked_onto_its_other_copy_the_provider_corrects_onto_a_file_s_copy(&setup);

    let (batch, undone) = setup.undo_with_marks(mark).unwrap();

    assert_eq!(
        undone,
        Undone {
            restored: 1,
            left: Vec::new()
        }
    );
    assert_eq!(undone_batch(&setup, mark), batch);
    assert_eq!(
        entries(&setup.path).last().unwrap(),
        &StoredEntry {
            batch: batch.unwrap().0,
            record: ("transaction_id", 1),
            field: Some("duplicate_of".to_owned()),
            old: Some("2".to_owned()),
            new: None,
        }
    );
    assert_eq!(
        setup.counted(),
        (2, 201),
        "the provider's purchases at 1.00 and 1.01, once each"
    );
    assert_eq!(
        setup.provider_links(),
        [
            (1, "p-1".to_owned(), true),
            (2, "p-2".to_owned(), false),
            (3, "p-2".to_owned(), true)
        ],
        "the undo moves no link"
    );
}

#[test]
fn the_undo_of_a_mark_between_two_purchases_the_provider_reports_stays_refused_once_the_provider_removed_the_marked_one()
 {
    let setup = setup(0);
    let (connection, mark) =
        a_provider_copy_marked_onto_its_other_copy_the_provider_corrects_onto_a_file_s_copy(&setup);
    setup.provider_update(connection, vec![], vec![], &["p-1"]);
    assert_eq!(setup.counted(), (1, 101));
    let before = (
        state(&setup.path, &setup.accounts),
        entries(&setup.path).len(),
        batches(&setup.path).len(),
    );

    let error = setup.undo_with_marks(mark).unwrap_err();

    assert!(
        matches!(
            &error,
            StorageError::UndoWouldCountTwice {
                batch,
                transactions,
                cause: crate::storage::CountedTwice::Moved,
            } if *batch == mark && *transactions == [TransactionId(1), TransactionId(3)]
        ),
        "no source reports T1 any longer, so the moves decide: {error:?}"
    );
    assert_eq!(
        (
            state(&setup.path, &setup.accounts),
            entries(&setup.path).len(),
            batches(&setup.path).len(),
        ),
        before,
        "the refusal changes nothing"
    );
}

#[test]
fn the_undo_of_a_mark_between_two_purchases_the_provider_reports_is_refused_when_its_purchase_would_count_beyond_what_a_source_reports()
 {
    let setup = setup(0);
    let (_, mark) =
        a_provider_copy_marked_onto_its_other_copy_the_provider_corrects_onto_a_file_s_copy(&setup);
    let account = transactions(&setup.path)[0].account;
    setup.import(account, 100);
    assert_eq!(
        setup.counted(),
        (2, 201),
        "the second file's row at 1.00 is T4: no match links the marked T1"
    );
    let before = (
        state(&setup.path, &setup.accounts),
        entries(&setup.path).len(),
        batches(&setup.path).len(),
    );

    let error = setup.undo_with_marks(mark).unwrap_err();

    assert!(
        matches!(
            &error,
            StorageError::UndoWouldCountTwice {
                batch,
                transactions,
                cause: crate::storage::CountedTwice::Reported,
            } if *batch == mark && *transactions == [TransactionId(1), TransactionId(4)]
        ),
        "the provider and the second file each report one purchase at 1.00, which T4 counts: {error:?}"
    );
    assert_eq!(
        (
            state(&setup.path, &setup.accounts),
            entries(&setup.path).len(),
            batches(&setup.path).len(),
        ),
        before,
        "the refusal changes nothing"
    );
}

#[test]
fn undoing_a_mark_of_one_of_a_file_s_two_purchases_counts_both_after_the_provider_s_link_lands_on_the_other()
 {
    let setup = setup(0);
    let (connection, account) = setup.bank();
    setup.provider_update(connection, vec![purchase("p-1", 400)], vec![], &[]);
    setup.import_rows(account, &[470, 450], "2026-12-01");
    let mark = setup
        .mark(TransactionId(2), TransactionId(1))
        .unwrap()
        .unwrap();
    setup.provider_update(connection, vec![], vec![], &["p-1"]);
    setup.provider_update(connection, vec![purchase("p-1", 450)], vec![], &[]);
    assert_eq!(
        setup.provider_links(),
        [(1, "p-1".to_owned(), false), (3, "p-1".to_owned(), true)],
        "p-1 comes back on T3, the file's row at 4.50"
    );
    assert_eq!(
        setup.counted(),
        (1, 450),
        "the file's 4.70 is counted nowhere"
    );

    let (_, undone) = setup.undo_with_marks(mark).unwrap();

    assert_eq!(undone.restored, 1);
    assert_eq!(
        setup.counted(),
        (2, 920),
        "the file's two purchases, once each"
    );
}

// The owner's separation of two purchases a duplicate mark joined through bank link moves made after it (ADR-0006 decision 9, #184, option C).

/// What a refusal tells the owner to do.
fn hint(error: StorageError) -> &'static str {
    crate::ops::OpError::from(error).hint()
}

/// What the owner's separation and its undo change: the state, the journal entries, and the batches.
fn snapshot(setup: &Setup) -> (State, usize, usize) {
    (
        state(&setup.path, &setup.accounts),
        entries(&setup.path).len(),
        batches(&setup.path).len(),
    )
}

/// The identifiers of the counted transactions.
fn counted_ids(setup: &Setup) -> Vec<i64> {
    transactions(&setup.path)
        .iter()
        .filter(|stored| stored.counted)
        .map(|stored| stored.id.0)
        .collect()
}

/// The step the refusal of the owner's undo names when bank link moves alone lead from the kept transaction (#184).
const SEPARATE: &str = "bagang separate <first> --from <second>";

/// Asserts the owner's undo of `mark` is refused, naming `marked` and `moved_to`, which link moves alone lead to, with the hint that names the separation, and that the refusal changes nothing.
fn assert_refused_naming_the_separation(
    setup: &Setup,
    mark: BatchId,
    marked: TransactionId,
    moved_to: TransactionId,
) {
    let before = snapshot(setup);

    let refused = setup.undo_with_marks(mark).unwrap_err();

    assert!(
        matches!(
            &refused,
            StorageError::UndoWouldCountTwice {
                batch,
                transactions,
                cause: crate::storage::CountedTwice::Moved,
            } if *batch == mark && *transactions == [marked, moved_to]
        ),
        "link moves alone lead from the kept transaction: {refused:?}"
    );
    assert!(
        hint(refused).contains(SEPARATE),
        "the hint names the owner's separation"
    );
    assert_eq!(snapshot(setup), before, "the refusal changes nothing");
}

/// Separates `marked` from `from`, and asserts the separation is one owner batch whose one entry ends the mark of `marked` onto `of`.
fn assert_separated(
    setup: &Setup,
    marked: TransactionId,
    from: TransactionId,
    of: TransactionId,
) -> BatchId {
    let (batch, separated) = setup.separate(marked, from).unwrap();

    assert!(separated);
    let batch = batch.unwrap();
    let last = batches(&setup.path).pop().unwrap();
    assert_eq!(
        (last.actor.as_str(), last.operation.as_str()),
        ("owner", "separate_purchases")
    );
    assert_eq!(
        entries(&setup.path)
            .into_iter()
            .filter(|entry| entry.batch == batch.0)
            .collect::<Vec<_>>(),
        [StoredEntry {
            batch: batch.0,
            record: ("transaction_id", marked.0),
            field: Some("duplicate_of".to_owned()),
            old: Some(of.0.to_string()),
            new: None,
        }]
    );
    batch
}

/// State 3 of #184: the provider's `p-1` at 4.00 (T1), a file's purchase at 4.50 (T2) that the owner marks as a duplicate of T1, a second file's purchase at 5.00 (T3), and the provider's correction of `p-1` to 5.00, which moves its link from T1 to T3 (ADR-0006 decision 6). The first file's 4.50 is then counted nowhere. Returns the mark's batch.
fn a_file_s_row_marked_onto_a_provider_copy_the_provider_corrects_onto_another_file_s_amount(
    setup: &Setup,
) -> BatchId {
    let (connection, account) = setup.bank();
    setup.provider_update(connection, vec![purchase("p-1", 400)], vec![], &[]);
    setup.import(account, 450);
    setup.import(account, 500);
    let mark = setup
        .mark(TransactionId(2), TransactionId(1))
        .unwrap()
        .unwrap();
    setup.provider_update(connection, vec![], vec![purchase("p-1", 500)], &[]);
    assert_eq!(
        setup.provider_links(),
        [(1, "p-1".to_owned(), false), (3, "p-1".to_owned(), true)],
        "the correction moves p-1 onto T3, the second file's copy"
    );
    assert_eq!(
        setup.counted(),
        (1, 500),
        "the first file's 4.50 is counted nowhere"
    );
    mark
}

#[test]
fn the_owner_separates_a_file_s_row_from_the_copy_a_correction_moved_the_provider_s_link_to_and_both_purchases_count()
 {
    let setup = setup(0);
    let mark =
        a_file_s_row_marked_onto_a_provider_copy_the_provider_corrects_onto_another_file_s_amount(
            &setup,
        );
    assert_refused_naming_the_separation(&setup, mark, TransactionId(2), TransactionId(3));

    assert_separated(&setup, TransactionId(2), TransactionId(3), TransactionId(1));

    assert_eq!(
        setup.counted(),
        (2, 950),
        "the first file's 4.50 and the 5.00 the second file and the provider report, once each"
    );
    assert_eq!(counted_ids(&setup), [2, 3]);
    assert_eq!(
        setup.provider_links(),
        [(1, "p-1".to_owned(), false), (3, "p-1".to_owned(), true)],
        "the separation moves no link"
    );
}

#[test]
fn the_owner_separates_two_purchases_the_provider_reports_after_its_correction_moved_the_kept_one_s_link()
 {
    let setup = setup(0);
    let (_, _) =
        a_provider_copy_marked_onto_its_other_copy_the_provider_corrects_onto_a_file_s_copy(&setup);

    // The owner's undo of the mark is accepted here (#211): the provider reports both purchases. The separation reaches the same count.
    assert_separated(&setup, TransactionId(1), TransactionId(3), TransactionId(2));

    assert_eq!(
        setup.counted(),
        (2, 201),
        "the provider's purchase at 1.00, and the 1.01 the provider and the file report, once each"
    );
    assert_eq!(counted_ids(&setup), [1, 3]);
    assert_eq!(
        setup.provider_links(),
        [
            (1, "p-1".to_owned(), true),
            (2, "p-2".to_owned(), false),
            (3, "p-2".to_owned(), true)
        ],
        "the separation moves no link"
    );
}

/// The removal case of #184: the provider's two purchases at 1.00, `p-1` (T1) and `p-2` (T2); a file's 1.00, which joins T1; a second file's 1.01 (T3), which the owner marks as a duplicate of T2; and the provider's removal of `p-1`, which moves the link of `p-2` from T2 to T1 (ADR-0006 decision 11). The second file's 1.01 is then counted nowhere. Returns the mark's batch.
fn a_file_s_row_marked_onto_a_provider_copy_whose_link_a_removal_moves_onto_another_file_s_copy(
    setup: &Setup,
) -> BatchId {
    let (connection, account) = setup.bank();
    setup.provider_update(
        connection,
        vec![purchase("p-1", 100), purchase("p-2", 100)],
        vec![],
        &[],
    );
    setup.import(account, 100);
    setup.import(account, 101);
    let mark = setup
        .mark(TransactionId(3), TransactionId(2))
        .unwrap()
        .unwrap();
    setup.provider_update(connection, vec![], vec![], &["p-1"]);
    assert_eq!(
        setup.provider_links(),
        [
            (1, "p-1".to_owned(), false),
            (2, "p-2".to_owned(), false),
            (1, "p-2".to_owned(), true)
        ],
        "the removal moves p-2 onto T1, which the first file reports"
    );
    assert_eq!(
        setup.counted(),
        (1, 100),
        "the second file's 1.01 is counted nowhere"
    );
    mark
}

#[test]
fn the_owner_separates_a_file_s_row_from_the_copy_a_removal_moved_the_provider_s_link_to_and_both_purchases_count()
 {
    let setup = setup(0);
    let mark =
        a_file_s_row_marked_onto_a_provider_copy_whose_link_a_removal_moves_onto_another_file_s_copy(
            &setup,
        );
    assert_refused_naming_the_separation(&setup, mark, TransactionId(3), TransactionId(1));

    assert_separated(&setup, TransactionId(3), TransactionId(1), TransactionId(2));

    assert_eq!(
        setup.counted(),
        (2, 201),
        "the 1.00 the provider and the first file report, and the second file's 1.01, once each"
    );
    assert_eq!(counted_ids(&setup), [1, 3]);
    assert_eq!(
        setup.provider_links(),
        [
            (1, "p-1".to_owned(), false),
            (2, "p-2".to_owned(), false),
            (1, "p-2".to_owned(), true)
        ],
        "the separation moves no link"
    );
}

/// Two purchases of 12.34 that one file each reports, T1 on 2026-12-01 and T2 on 2026-12-02, T2 marked by the owner as a duplicate of T1, and the owner's separation of T2 from T1 while no link moved. Returns the imports of T1 and T2, the mark's batch, and the separation's batch.
fn a_mark_separated_while_no_link_moved(setup: &Setup) -> (ImportId, ImportId, BatchId, BatchId) {
    let account = setup.accounts[0];
    let first = setup.import_on(account, 1234, "2026-12-01");
    let second = setup.import_on(account, 1234, "2026-12-02");
    let mark = setup
        .mark(TransactionId(2), TransactionId(1))
        .unwrap()
        .unwrap();
    let separation = assert_separated(setup, TransactionId(2), TransactionId(1), TransactionId(1));
    assert_eq!(counted_ids(setup), [1, 2]);
    (first, second, mark, separation)
}

/// Asserts the owner's undo of `separation` is refused, naming `transaction` and `of`, the transaction its mark kept, which is not counted, and that the refusal changes nothing.
fn assert_undo_of_separation_refused(
    setup: &Setup,
    separation: BatchId,
    transaction: TransactionId,
    of: TransactionId,
) -> StorageError {
    let before = snapshot(setup);
    let count = setup.counted();
    assert!(
        !transactions(&setup.path)
            .iter()
            .any(|stored| stored.id == of && stored.counted),
        "the kept transaction is not counted"
    );

    let refused = setup.undo_with_marks(separation).unwrap_err();

    assert!(
        matches!(
            &refused,
            StorageError::UndoKeptNotCounted { batch, transaction: named, of: kept }
                if *batch == separation && *named == transaction && *kept == of
        ),
        "the restored mark would keep a transaction that is not counted: {refused:?}"
    );
    assert_eq!(snapshot(setup), before, "the refusal changes nothing");
    assert_eq!(setup.counted(), count);
    assert_eq!(
        undone_batch(setup, separation),
        None,
        "the separation stands"
    );
    refused
}

#[test]
fn the_owner_s_undo_of_a_separation_marks_the_row_again_and_the_owner_can_separate_it_again() {
    let setup = setup(1);
    let account = setup.accounts[0];
    setup.import_on(account, 1234, "2026-12-01");
    setup.import_on(account, 1234, "2026-12-02");
    let mark = setup
        .mark(TransactionId(2), TransactionId(1))
        .unwrap()
        .unwrap();
    let marked = snapshot(&setup);
    let separation = assert_separated(&setup, TransactionId(2), TransactionId(1), TransactionId(1));
    assert_eq!(setup.counted(), (2, 2468));

    let (batch, undone) = setup.undo_with_marks(separation).unwrap();

    assert_eq!(
        undone,
        Undone {
            restored: 1,
            left: Vec::new()
        }
    );
    assert_eq!(undone_batch(&setup, separation), batch);
    assert_eq!(
        entries(&setup.path).last().unwrap(),
        &StoredEntry {
            batch: batch.unwrap().0,
            record: ("transaction_id", 2),
            field: Some("duplicate_of".to_owned()),
            old: None,
            new: Some("1".to_owned()),
        }
    );
    assert_eq!(
        state(&setup.path, &setup.accounts),
        marked.0,
        "T2 is marked as a duplicate of T1 again, which is counted, as before the separation"
    );
    assert_eq!(setup.counted(), (1, 1234), "no purchase is counted twice");
    assert_eq!(
        setup.undo_with_marks(mark).unwrap().1.left,
        [Record::Transaction(TransactionId(2))],
        "the separation and its undo changed the mark since the mark's batch"
    );
    assert_separated(&setup, TransactionId(2), TransactionId(1), TransactionId(1));
    assert_eq!(setup.counted(), (2, 2468));
}

#[test]
fn the_undo_of_a_separation_after_a_link_move_is_refused_while_the_kept_transaction_is_not_counted_and_nothing_changes()
 {
    let setup = setup(0);
    a_file_s_row_marked_onto_a_provider_copy_the_provider_corrects_onto_another_file_s_amount(
        &setup,
    );
    let separation = assert_separated(&setup, TransactionId(2), TransactionId(3), TransactionId(1));
    assert_eq!(setup.counted(), (2, 950));

    let refused =
        assert_undo_of_separation_refused(&setup, separation, TransactionId(2), TransactionId(1));

    assert_eq!(
        setup.counted(),
        (2, 950),
        "the file's 4.50 stays counted, not counted nowhere"
    );
    assert_eq!(
        setup.provider_links(),
        [(1, "p-1".to_owned(), false), (3, "p-1".to_owned(), true)]
    );
    let message = crate::ops::OpError::from(refused).to_string();
    assert!(
        message.contains("transaction 2") && message.contains("transaction 1"),
        "{message}"
    );
    assert!(!message.contains("COFFEE"), "{message}");
}

#[test]
fn after_the_refused_undo_of_a_separation_the_owner_s_step_back_is_a_new_mark_onto_the_transaction_named_which_the_owner_can_undo()
 {
    let setup = setup(0);
    a_file_s_row_marked_onto_a_provider_copy_the_provider_corrects_onto_another_file_s_amount(
        &setup,
    );
    let separation = assert_separated(&setup, TransactionId(2), TransactionId(3), TransactionId(1));
    assert_undo_of_separation_refused(&setup, separation, TransactionId(2), TransactionId(1));

    let back = setup
        .mark(TransactionId(2), TransactionId(3))
        .unwrap()
        .unwrap();

    assert_eq!(
        setup.counted(),
        (1, 500),
        "T2 is one purchase with T3 again, on the owner's word"
    );
    assert_eq!(
        setup.provider_links(),
        [(1, "p-1".to_owned(), false), (3, "p-1".to_owned(), true)],
        "the mark moves no link"
    );
    let (_, undone) = setup.undo_with_marks(back).unwrap();
    assert_eq!(
        undone,
        Undone {
            restored: 1,
            left: Vec::new()
        }
    );
    assert_eq!(setup.counted(), (2, 950));
}

#[test]
fn the_undo_of_a_separation_is_refused_after_the_kept_transaction_was_marked_onto_the_separated_one_and_nothing_changes()
 {
    let setup = setup(1);
    let (_, _, _, separation) = a_mark_separated_while_no_link_moved(&setup);
    setup
        .mark(TransactionId(1), TransactionId(2))
        .unwrap()
        .unwrap();
    assert_eq!(counted_ids(&setup), [2]);

    assert_undo_of_separation_refused(&setup, separation, TransactionId(2), TransactionId(1));

    assert_eq!(
        duplicates(&setup.path),
        [Some(TransactionId(2)), None],
        "no two transactions are duplicates of each other"
    );
    assert_eq!(counted_ids(&setup), [2], "the purchase is counted once");
}

#[test]
fn the_undo_of_a_separation_is_refused_when_later_marks_lead_from_the_kept_transaction_back_to_the_separated_one()
 {
    let setup = setup(1);
    let (_, _, _, separation) = a_mark_separated_while_no_link_moved(&setup);
    setup.import_on(setup.accounts[0], 1234, "2026-12-03");
    setup
        .mark(TransactionId(1), TransactionId(3))
        .unwrap()
        .unwrap();
    setup
        .mark(TransactionId(3), TransactionId(2))
        .unwrap()
        .unwrap();
    assert_eq!(counted_ids(&setup), [2]);

    let refused =
        assert_undo_of_separation_refused(&setup, separation, TransactionId(2), TransactionId(1));

    assert!(hint(refused).contains("newest first"));
    assert_eq!(counted_ids(&setup), [2], "the purchase is counted once");
}

#[test]
fn the_undo_of_a_separation_is_refused_when_a_later_mark_chains_through_the_separated_row_and_nothing_changes()
 {
    let setup = setup(0);
    a_file_s_row_marked_onto_a_provider_copy_the_provider_corrects_onto_another_file_s_amount(
        &setup,
    );
    let separation = assert_separated(&setup, TransactionId(2), TransactionId(3), TransactionId(1));
    let account = transactions(&setup.path)[0].account;
    setup.import_on(account, 450, "2026-12-02");
    setup
        .mark(TransactionId(4), TransactionId(2))
        .unwrap()
        .unwrap();
    assert_eq!(setup.counted(), (2, 950));

    assert_undo_of_separation_refused(&setup, separation, TransactionId(2), TransactionId(1));

    assert_eq!(
        setup.counted(),
        (2, 950),
        "the 4.50 that T2 and T4 hold stays counted once"
    );
}

#[test]
fn the_undo_of_a_separation_is_refused_while_the_kept_transaction_s_import_is_excluded_and_accepted_once_the_owner_includes_it()
 {
    let setup = setup(1);
    let (first, _, _, separation) = a_mark_separated_while_no_link_moved(&setup);
    let excluded = setup.exclude(first);
    assert_eq!(counted_ids(&setup), [2]);

    let refused =
        assert_undo_of_separation_refused(&setup, separation, TransactionId(2), TransactionId(1));
    assert!(hint(refused).contains("undo that exclusion first"));

    setup.undo(excluded).unwrap();
    let (_, undone) = setup.undo_with_marks(separation).unwrap();

    assert_eq!(
        undone,
        Undone {
            restored: 1,
            left: Vec::new()
        }
    );
    assert_eq!(duplicates(&setup.path), [None, Some(TransactionId(1))]);
    assert_eq!(counted_ids(&setup), [1]);
}

#[test]
fn the_hint_of_a_refused_undo_of_a_separation_names_the_owner_s_step_back_by_identifier_only() {
    let refused = hint(StorageError::UndoKeptNotCounted {
        batch: BatchId(5),
        transaction: TransactionId(2),
        of: TransactionId(1),
    });

    for named in [
        "nothing changed",
        "bagang duplicate <first> --of <transaction>",
        "--from",
        "undo each later mark first with bagang undo <batch> --owner, newest first",
        "undo that exclusion first",
    ] {
        assert!(refused.contains(named), "{named}: {refused}");
    }
    assert!(!refused.contains("COFFEE"));
}

#[test]
fn the_undo_of_the_mark_after_the_separation_leaves_the_transaction_as_it_is() {
    let setup = setup(0);
    let mark =
        a_file_s_row_marked_onto_a_provider_copy_the_provider_corrects_onto_another_file_s_amount(
            &setup,
        );
    assert_separated(&setup, TransactionId(2), TransactionId(3), TransactionId(1));
    let before = state(&setup.path, &setup.accounts);

    let (_, undone) = setup.undo_with_marks(mark).unwrap();

    assert_eq!(
        undone,
        Undone {
            restored: 0,
            left: vec![Record::Transaction(TransactionId(2))]
        }
    );
    assert_eq!(state(&setup.path, &setup.accounts), before);
    assert_eq!(setup.counted(), (2, 950));
}

#[test]
fn a_separation_follows_only_the_link_moves_made_after_the_newest_mark_not_those_after_an_earlier_mark_the_owner_undid()
 {
    let setup = setup(0);
    let (connection, account) = setup.bank();
    setup.provider_update(connection, vec![purchase("p-1", 400)], vec![], &[]);
    // One file reports both T1 and T2, so its exclusion leaves no purchase a live source reports counted nowhere (ADR-0006 decision 15).
    let first = setup.import_rows(account, &[400, 450], "2026-12-01");
    setup.import(account, 500);
    assert_eq!(counted_ids(&setup), [1, 2, 3], "the file's 4.00 joins T1");
    let earlier = setup
        .mark(TransactionId(2), TransactionId(1))
        .unwrap()
        .unwrap();
    setup.undo_with_marks(earlier).unwrap();
    setup.provider_update(connection, vec![], vec![purchase("p-1", 500)], &[]);
    assert_eq!(
        setup.provider_links(),
        [(1, "p-1".to_owned(), false), (3, "p-1".to_owned(), true)],
        "the correction moves p-1 onto T3, after the earlier mark"
    );
    assert_eq!(counted_ids(&setup), [1, 2, 3], "the file still counts T1");
    setup
        .mark(TransactionId(2), TransactionId(1))
        .unwrap()
        .unwrap();
    setup.exclude(first);
    assert_eq!(counted_ids(&setup), [3], "T1 is not counted");

    // No link moved after the newest mark, so the mark leads to T1 itself, not to T3.
    assert_separated(&setup, TransactionId(2), TransactionId(1), TransactionId(1));

    assert_eq!(counted_ids(&setup), [3], "T2's only file is excluded");
}

#[test]
fn a_separation_sent_again_changes_nothing_and_writes_no_batch() {
    let setup = setup(0);
    a_file_s_row_marked_onto_a_provider_copy_the_provider_corrects_onto_another_file_s_amount(
        &setup,
    );
    assert_separated(&setup, TransactionId(2), TransactionId(3), TransactionId(1));
    let before = snapshot(&setup);

    let again = setup.separate(TransactionId(2), TransactionId(3)).unwrap();

    assert_eq!(again, (None, false));
    assert_eq!(snapshot(&setup), before);
    assert_eq!(setup.counted(), (2, 950));
}

#[test]
fn a_transaction_marked_as_a_duplicate_of_none_is_not_separated_and_nothing_is_written() {
    let setup = setup(1);
    setup.import(setup.accounts[0], 1234);
    setup.import_on(setup.accounts[0], 1234, "2026-12-02");
    let before = snapshot(&setup);

    let answer = setup.separate(TransactionId(1), TransactionId(2)).unwrap();

    assert_eq!(answer, (None, false));
    assert_eq!(snapshot(&setup), before);
}

#[test]
fn a_separation_from_a_transaction_the_mark_does_not_lead_to_through_link_moves_is_refused_and_nothing_changes()
 {
    let setup = setup(0);
    a_file_s_row_marked_onto_a_provider_copy_the_provider_corrects_onto_another_file_s_amount(
        &setup,
    );
    let before = snapshot(&setup);

    for from in [TransactionId(1), TransactionId(2)] {
        let refused = setup.separate(TransactionId(2), from).unwrap_err();

        assert!(
            matches!(
                &refused,
                StorageError::NotSeparable { transaction, from: named }
                    if *transaction == TransactionId(2) && *named == from
            ),
            "the mark leads to T3: {refused:?}"
        );
        assert_eq!(snapshot(&setup), before, "the refusal changes nothing");
    }
}

#[test]
fn a_separation_is_refused_while_a_later_mark_is_on_the_path_and_nothing_changes() {
    let setup = setup(1);
    let account = setup.accounts[0];
    for posted in ["2026-12-01", "2026-12-02", "2026-12-03"] {
        setup.import_on(account, 1234, posted);
    }
    let held = transactions(&setup.path);
    let (a, b, c) = (held[0].id, held[1].id, held[2].id);
    setup.mark(a, b).unwrap().unwrap();
    setup.mark(b, c).unwrap().unwrap();
    let before = snapshot(&setup);

    let refused = setup.separate(a, c).unwrap_err();

    assert!(
        matches!(
            &refused,
            StorageError::NotSeparable { transaction, from } if *transaction == a && *from == c
        ),
        "the owner's own mark says B is C's purchase: {refused:?}"
    );
    assert!(hint(refused).contains("undo it first"));
    assert_eq!(snapshot(&setup), before, "the refusal changes nothing");
}

#[test]
fn a_separation_that_would_count_a_purchase_beyond_what_a_source_reports_is_refused_and_nothing_changes()
 {
    let setup = setup(0);
    a_provider_copy_marked_onto_its_other_copy_the_provider_corrects_onto_a_file_s_copy(&setup);
    let account = transactions(&setup.path)[0].account;
    setup.import(account, 100);
    let before = snapshot(&setup);

    let refused = setup
        .separate(TransactionId(1), TransactionId(3))
        .unwrap_err();

    assert!(
        matches!(
            &refused,
            StorageError::SeparationWouldCountTwice {
                transaction: TransactionId(1),
                from: TransactionId(3),
                transactions,
                cause: crate::storage::CountedTwice::Reported,
            } if *transactions == [TransactionId(1), TransactionId(4)]
        ),
        "the provider and the second file each report one purchase at 1.00, which T4 counts: {refused:?}"
    );
    assert_eq!(snapshot(&setup), before, "the refusal changes nothing");
    assert_eq!(setup.counted(), (2, 201));
    let refused = crate::ops::OpError::from(refused);
    assert_eq!(refused.code(), "separation_would_count_twice");
    assert_eq!(
        refused.to_string(),
        "separating transaction 1 from transaction 3 would count one purchase more often than a live source reports it, on transactions 1, 4"
    );
    let hint = refused.hint();
    assert!(hint.contains("the mark stays"), "{hint}");
    assert!(
        !hint.contains("the mark is right"),
        "the engine cannot tell the mark is right: {hint}"
    );
    assert!(
        !hint.contains("undo"),
        "the separation names no undo: {hint}"
    );
    assert!(!hint.contains("COFFEE"), "no bank text: {hint}");
}

// The owner's undo of an approved category change (ADR-0003 decision 5, ADR-0009 decision 5).

const GROCERIES: CategoryId = CategoryId(1);
const DINING: CategoryId = CategoryId(2);
const HOUSING: CategoryId = CategoryId(3);
const PAYCHECK: CategoryId = CategoryId(17);

impl Setup {
    /// A full key, made by the owner, that asks for category changes.
    fn key(&self) -> KeyId {
        self.write(Actor::Owner, Operation::CreateKey, |journal| {
            journal.create_key("agent", KeyKind::Full, &[1; 32])
        })
        .unwrap()
        .1
    }

    /// Holds `change` from `key`, and approves it by owner command, returning the batch that applied it.
    fn approved(&self, key: KeyId, change: CategoryChange) -> Result<BatchId, StorageError> {
        self.approved_by(key, change, AnsweredBy::OwnerCommand)
    }

    /// Holds `change` from `key`, and approves it by the path `by`, returning the batch that applied it.
    fn approved_by(
        &self,
        key: KeyId,
        change: CategoryChange,
        by: AnsweredBy,
    ) -> Result<BatchId, StorageError> {
        let (_, id) = self.write(
            Actor::Agent(key),
            Operation::EditCategories,
            move |journal| journal.request_category(key, &change),
        )?;
        self.write(
            Actor::Owner,
            Operation::ApproveCategoryRequest,
            move |journal| journal.approve_category_request(id, by),
        )
        .map(|(batch, _)| batch.unwrap())
    }
}

fn rename(category: CategoryId, name: &str) -> CategoryChange {
    CategoryChange::Rename {
        category,
        name: name.to_owned(),
    }
}

fn change_kind(category: CategoryId, kind: CategoryKind) -> CategoryChange {
    CategoryChange::ChangeKind { category, kind }
}

fn merge(category: CategoryId, into: CategoryId) -> CategoryChange {
    CategoryChange::Merge { category, into }
}

/// The name, folded name, and merge of `category`, and its kind.
fn category(path: &Path, category: CategoryId) -> (Names, String) {
    let index = usize::try_from(category.0 - 1).unwrap();
    (
        testing::folded_names(path)[index].clone(),
        testing::categories(path)[index].2.clone(),
    )
}

#[test]
fn undoing_an_approved_rename_gives_the_category_its_old_name_in_a_new_owner_batch_and_the_request_stays_approved()
 {
    let setup = setup(0);
    let key = setup.key();
    let before = category(&setup.path, GROCERIES);
    let approved = setup.approved(key, rename(GROCERIES, "Food")).unwrap();
    assert_eq!(category(&setup.path, GROCERIES).0.0, "Food");

    let (batch, undone) = setup.undo(approved).unwrap();

    assert_eq!(
        undone,
        Undone {
            restored: 1,
            left: Vec::new()
        }
    );
    assert_eq!(category(&setup.path, GROCERIES), before);
    assert_eq!(
        entries(&setup.path).last().unwrap(),
        &StoredEntry {
            batch: batch.unwrap().0,
            record: ("category_id", GROCERIES.0),
            field: Some("name".to_owned()),
            old: Some("\"Food\"".to_owned()),
            new: Some("\"Groceries\"".to_owned()),
        }
    );
    assert_eq!(
        testing::category_requests(&setup.path),
        [(1, "approved".to_owned())]
    );
    assert_eq!(undone_batch(&setup, approved), batch);
}

#[test]
fn undoing_an_approved_change_of_kind_gives_the_category_its_old_kind() {
    let setup = setup(0);
    let key = setup.key();
    let before = category(&setup.path, DINING);
    let approved = setup
        .approved(key, change_kind(DINING, CategoryKind::Transfer))
        .unwrap();
    assert_eq!(category(&setup.path, DINING).1, "transfer");

    let (_, undone) = setup.undo(approved).unwrap();

    assert_eq!(undone.restored, 1);
    assert_eq!(category(&setup.path, DINING), before);
}

impl Setup {
    /// A provider account holding one posted transaction classified directly into Dining out, and one into Paycheck.
    fn dining_and_paycheck(&self) {
        let connection = testing::add_connection(&self.path, "item-1", "token");
        let account = testing::add_account(&self.path, connection, "account-1");
        for (category, amount) in [(DINING, 2_000), (PAYCHECK, -9_000)] {
            let transaction = testing::add_amount(&self.path, account, amount, "posted");
            testing::classify(&self.path, transaction, category.0);
        }
    }
}

/// ADR-0009 decision 5: the owner's undo of an approved change of kind is refused while another category is merged into the category, naming the batch of that merge, because the transactions the merge moved would change kind with it. Once the owner undoes the merge, the change of kind is undone.
#[test]
fn the_undo_of_a_change_of_kind_is_refused_while_another_category_is_merged_into_it_until_the_owner_undoes_the_merge()
 {
    let setup = setup(0);
    let key = setup.key();
    setup.dining_and_paycheck();
    let before = ledger(&setup.path);
    let kind = setup
        .approved(key, change_kind(DINING, CategoryKind::Income))
        .unwrap();
    let merging = setup.approved(key, merge(PAYCHECK, DINING)).unwrap();
    let merged = ledger(&setup.path);
    let written = (entries(&setup.path).len(), batches(&setup.path).len());

    let error = setup.undo(kind).unwrap_err();

    assert!(
        matches!(error, StorageError::CategoryHoldsMerge { category, merged, batch } if category == DINING && merged == PAYCHECK && batch == merging),
        "{error:?}"
    );
    let answer = crate::ops::OpError::from(error);
    assert_eq!(answer.code(), "category_holds_merge");
    assert!(
        answer.to_string().contains(&format!("batch {}", merging.0)),
        "{answer}"
    );
    assert_eq!(
        answer.hint(),
        "nothing changed; the owner undoes the merge first, with bagang undo <merge batch> --owner, and then this can be sent again"
    );
    assert_eq!(ledger(&setup.path), merged);
    assert_eq!(
        (entries(&setup.path).len(), batches(&setup.path).len()),
        written
    );

    setup.undo(merging).unwrap();
    let (_, undone) = setup.undo(kind).unwrap();
    assert_eq!(undone.restored, 1);
    assert_eq!(ledger(&setup.path), before);
}

/// The owner's undo of an approved change of kind of a category merged into another since moves no transaction: the merge moved them all to the category it kept. The undo of that merge then gives them back under the kind restored, as before both batches.
#[test]
fn the_undo_of_a_change_of_kind_of_a_category_merged_since_moves_nothing_and_the_merge_s_undo_restores_the_rest()
 {
    let setup = setup(0);
    let key = setup.key();
    setup.dining_and_paycheck();
    let before = ledger(&setup.path);
    let kind = setup
        .approved(key, change_kind(DINING, CategoryKind::Income))
        .unwrap();
    let merging = setup.approved(key, merge(DINING, PAYCHECK)).unwrap();
    let merged = ledger(&setup.path);

    let (_, undone) = setup.undo(kind).unwrap();

    assert_eq!(undone.restored, 1);
    let after = ledger(&setup.path);
    assert_eq!(
        (after.transactions, after.totals),
        (merged.transactions, merged.totals)
    );
    assert_eq!(category(&setup.path, DINING).1, "spending");
    setup.undo(merging).unwrap();
    assert_eq!(ledger(&setup.path), before);
}

#[test]
fn a_category_renamed_again_since_is_left_as_it_is_and_reported() {
    let setup = setup(0);
    let key = setup.key();
    let approved = setup.approved(key, rename(GROCERIES, "Food")).unwrap();
    setup.approved(key, rename(GROCERIES, "Meals")).unwrap();

    let (batch, undone) = setup.undo(approved).unwrap();

    assert_eq!(
        undone,
        Undone {
            restored: 0,
            left: vec![Record::Category(GROCERIES)]
        }
    );
    assert_eq!(batch, None, "an undo that restores nothing saves nothing");
    assert_eq!(category(&setup.path, GROCERIES).0.0, "Meals");
}

#[test]
fn undoing_a_rename_whose_old_name_a_category_took_since_is_refused_and_nothing_changes() {
    let setup = setup(0);
    let key = setup.key();
    let approved = setup.approved(key, rename(GROCERIES, "Food")).unwrap();
    setup
        .approved(
            key,
            CategoryChange::Create {
                name: "groceries".to_owned(),
                kind: CategoryKind::Spending,
            },
        )
        .unwrap();
    let before = (entries(&setup.path).len(), batches(&setup.path).len());

    let error = setup.undo(approved).unwrap_err();

    assert!(
        matches!(error, StorageError::OldNameTaken(category) if category == GROCERIES),
        "{error:?}"
    );
    let answer = crate::ops::OpError::from(error);
    assert_eq!(answer.code(), "old_name_taken");
    assert_eq!(
        answer.hint(),
        "nothing changed; rename the category that holds the name now, on an approved request, then undo again"
    );
    assert_eq!(
        (entries(&setup.path).len(), batches(&setup.path).len()),
        before
    );
    assert_eq!(category(&setup.path, GROCERIES).0.0, "Food");
}

#[test]
fn the_undo_of_an_approved_creation_is_refused_and_nothing_changes() {
    let setup = setup(0);
    let key = setup.key();
    let approved = setup
        .approved(
            key,
            CategoryChange::Create {
                name: "Coffee".to_owned(),
                kind: CategoryKind::Spending,
            },
        )
        .unwrap();
    let before = (
        testing::categories(&setup.path),
        entries(&setup.path).len(),
        batches(&setup.path).len(),
    );

    let error = setup.undo(approved).unwrap_err();

    assert!(
        matches!(error, StorageError::BatchNotUndoable { batch, reason } if batch == approved && reason == super::CATEGORY_CREATED),
        "{error:?}"
    );
    assert_eq!(
        (
            testing::categories(&setup.path),
            entries(&setup.path).len(),
            batches(&setup.path).len(),
        ),
        before
    );
}

#[test]
fn the_batch_that_declined_a_request_is_refused() {
    let setup = setup(0);
    let key = setup.key();
    let (_, id) = setup
        .write(
            Actor::Agent(key),
            Operation::EditCategories,
            move |journal| journal.request_category(key, &rename(GROCERIES, "Food")),
        )
        .unwrap();
    let (declined, ()) = setup
        .write(
            Actor::Owner,
            Operation::DeclineCategoryRequest,
            move |journal| journal.decline_category_request(id, AnsweredBy::OwnerCommand),
        )
        .unwrap();
    let declined = declined.unwrap();

    let error = setup.undo(declined).unwrap_err();

    assert!(
        matches!(error, StorageError::BatchNotUndoable { batch, reason } if batch == declined && reason == NOT_AN_OWNER_UNDO),
        "{error:?}"
    );
}

/// What an approved change and its undo touch: each category's name, folded name, merge and kind; each rule's category and whether it is in force; each transaction's category, what set it, and whether it is counted; and the counted total of each category.
#[derive(Debug, PartialEq, Eq)]
struct Ledger {
    categories: Vec<(Names, String)>,
    rules: Vec<(i64, bool)>,
    transactions: Vec<Held>,
    totals: std::collections::BTreeMap<i64, i64>,
}

/// A category's name, folded name, and the category it was merged into.
type Names = (String, String, Option<i64>);

/// A transaction's category, the batch or rule that set it, and whether it is counted.
type Held = (
    Option<i64>,
    Option<BatchId>,
    Option<crate::storage::RuleId>,
    bool,
);

fn ledger(path: &Path) -> Ledger {
    Ledger {
        categories: testing::folded_names(path)
            .into_iter()
            .zip(testing::categories(path))
            .map(|(names, (_, _, kind))| (names, kind))
            .collect(),
        rules: testing::rules(path)
            .into_iter()
            .map(|rule| (rule.category, rule.in_force))
            .collect(),
        transactions: transactions(path)
            .into_iter()
            .map(|stored| {
                (
                    stored.category,
                    stored.category_set_by,
                    stored.category_set_by_rule,
                    stored.counted,
                )
            })
            .collect(),
        totals: testing::counted_totals(path).0,
    }
}

fn approved_change() -> impl Strategy<Value = CategoryChange> {
    let category = || prop_oneof![Just(GROCERIES), Just(DINING), Just(HOUSING), Just(PAYCHECK)];
    let kinds = [
        CategoryKind::Spending,
        CategoryKind::Income,
        CategoryKind::Transfer,
    ];
    prop_oneof![
        (category(), 0_usize..3)
            .prop_map(|(category, name)| rename(category, ["Food", "Meals", "Home"][name])),
        (category(), category())
            .prop_filter("a merge names two categories", |(category, into)| category
                != into)
            .prop_map(|(category, into)| merge(category, into)),
        (category(), 0_usize..3)
            .prop_map(move |(category, kind)| change_kind(category, kinds[kind])),
    ]
}

proptest! {
    #![proptest_config(crate::proptest_cases::config(32))]

    /// ADR-0026 decision 2: an approved rename, merge, or change of kind, approved by owner command or through the client's dialog, applied and then undone by the owner leaves the categories, the rules, each transaction's category and what set it, and every counted total as they were.
    #[test]
    fn an_approved_category_change_applied_and_undone_leaves_the_ledger_as_it_was(
        earlier in prop::collection::vec(approved_change(), 0..4),
        tested in approved_change(),
        through_the_client in any::<bool>(),
    ) {
        let setup = setup(0);
        let key = setup.key();
        let connection = testing::add_connection(&setup.path, "item-1", "token");
        let account = testing::add_account(&setup.path, connection, "account-1");
        for (category, amount) in [(GROCERIES, 1_000), (DINING, 2_000), (HOUSING, -500), (PAYCHECK, -9_000)] {
            let direct = testing::add_amount(&setup.path, account, amount, "posted");
            testing::classify(&setup.path, direct, category.0);
            let pending = testing::add_amount(&setup.path, account, 300, "pending");
            testing::classify(&setup.path, pending, category.0);
            let rule = testing::add_rule(&setup.path, &format!("MERCHANT {}", category.0), category.0);
            let by_rule = testing::add_amount(&setup.path, account, 100, "posted");
            testing::set_by_rule(&setup.path, by_rule, rule);
        }
        for change in earlier {
            let _ = setup.approved(key, change);
        }
        let before = ledger(&setup.path);
        let by = if through_the_client { AnsweredBy::Client } else { AnsweredBy::OwnerCommand };
        if let Ok(batch) = setup.approved_by(key, tested, by) {
            prop_assert_ne!(&ledger(&setup.path), &before);
            let (_, undone) = setup.undo(batch).unwrap();
            prop_assert!(undone.left.is_empty(), "{:?}", undone.left);
        }
        prop_assert_eq!(ledger(&setup.path), before);
    }
}

#[test]
fn history_shows_the_batch_that_undid_each_entry_of_an_undone_approval() {
    let setup = setup(0);
    let key = setup.key();
    let approved = setup.approved(key, rename(GROCERIES, "Food")).unwrap();
    let (undo, _) = setup.undo(approved).unwrap();

    let entries = setup
        .database
        .read(|reader| reader.history(&crate::storage::HistoryFilter::default(), None, 50))
        .blocking_recv()
        .unwrap()
        .unwrap();

    let of = |batch: BatchId| -> Vec<Option<BatchId>> {
        entries
            .iter()
            .filter(|entry| entry.batch == batch)
            .map(|entry| entry.undone_by)
            .collect()
    };
    let applied = of(approved);
    assert!(!applied.is_empty());
    assert!(applied.iter().all(|by| *by == undo), "{applied:?}");
    assert_eq!(of(undo.unwrap()), [None]);
}

#[test]
fn two_renames_undone_newest_first_restore_the_last_and_leave_the_first_as_changed_since() {
    let setup = setup(0);
    let key = setup.key();
    let first = setup.approved(key, rename(GROCERIES, "Food")).unwrap();
    let second = setup.approved(key, rename(GROCERIES, "Meals")).unwrap();

    setup.undo(second).unwrap();
    assert_eq!(category(&setup.path, GROCERIES).0.0, "Food");
    let (batch, undone) = setup.undo(first).unwrap();

    assert_eq!(
        undone,
        Undone {
            restored: 0,
            left: vec![Record::Category(GROCERIES)]
        }
    );
    assert_eq!(batch, None);
    assert_eq!(category(&setup.path, GROCERIES).0.0, "Food");
}

#[test]
fn a_merge_approved_through_the_client_is_undone_by_the_owner_as_one_approved_by_command() {
    let setup = setup(0);
    let key = setup.key();
    let before = (category(&setup.path, DINING), testing::rules(&setup.path));
    let approved = setup
        .approved_by(key, merge(DINING, GROCERIES), AnsweredBy::Client)
        .unwrap();
    assert_eq!(category(&setup.path, DINING).0.2, Some(GROCERIES.0));

    let (batch, undone) = setup.undo(approved).unwrap();

    assert_eq!(
        undone,
        Undone {
            restored: 1,
            left: Vec::new()
        }
    );
    assert_eq!(undone_batch(&setup, approved), batch);
    assert_eq!(
        (category(&setup.path, DINING), testing::rules(&setup.path)),
        before
    );
    assert_eq!(
        testing::category_requests(&setup.path),
        [(1, "approved".to_owned())]
    );
}
