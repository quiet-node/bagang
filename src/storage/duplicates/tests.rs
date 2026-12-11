use crate::storage::testing::{
    StoredBatch, StoredEntry, add_account, add_amount, add_connection, add_spending_category,
    add_transaction, batches, classify, duplicates, end_links, entries, links, transactions,
};
use crate::storage::{
    AccountId, Actor, BatchId, DATABASE_FILE, Database, Mode, NewBatch, Opened, Operation,
    StorageError, TransactionId, open,
};
use std::path::PathBuf;

struct Setup {
    _dir: tempfile::TempDir,
    path: PathBuf,
    database: Database,
    account: AccountId,
}

fn setup() -> Setup {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(DATABASE_FILE);
    let Opened::Ready(database) = open(&path).unwrap() else {
        panic!("a new database is never newer");
    };
    let connection = add_connection(&path, "item-1", "token");
    let account = add_account(&path, connection, "account-1");
    Setup {
        _dir: dir,
        path,
        database,
        account,
    }
}

impl Setup {
    /// A posted transaction of 12.34 with a live link, posted on `date`.
    fn posted(&self, date: &str) -> TransactionId {
        add_transaction(&self.path, self.account, date, "COFFEE", "posted")
    }

    fn mark(
        &self,
        transaction: TransactionId,
        of: TransactionId,
    ) -> Result<(Option<BatchId>, bool), StorageError> {
        let batch = NewBatch {
            actor: Actor::Owner,
            operation: Operation::MarkDuplicate,
            now: jiff::Timestamp::from_millisecond(1_765_000_000_000).unwrap(),
        };
        self.database
            .write(batch, Mode::Save, move |journal| {
                journal.mark_duplicate(transaction, of)
            })
            .blocking_recv()
            .unwrap()
    }

    /// The count of journal entries and of batches, which a refusal leaves as they were.
    fn written(&self) -> (usize, usize) {
        (entries(&self.path).len(), batches(&self.path).len())
    }
}

#[test]
fn a_marked_copy_stops_being_counted_keeps_its_row_category_and_links_and_the_mark_is_journaled_in_an_owner_batch()
 {
    let setup = setup();
    let kept = setup.posted("2026-12-01");
    let copy = setup.posted("2026-12-03");
    let category = add_spending_category(&setup.path, "Coffee");
    classify(&setup.path, copy, category);
    let links_before = links(&setup.path);

    let (batch, marked) = setup.mark(copy, kept).unwrap();
    assert!(marked);
    let stored = transactions(&setup.path);
    assert_eq!(stored.len(), 2, "the row is kept");
    assert!(stored[0].counted);
    assert!(!stored[1].counted);
    assert_eq!(
        stored[1].category,
        Some(category),
        "the copy keeps its category"
    );
    assert_eq!(duplicates(&setup.path), [None, Some(kept)]);
    assert_eq!(links(&setup.path), links_before, "every link is kept");
    let batch = batch.unwrap();
    assert_eq!(
        batches(&setup.path).last().unwrap(),
        &StoredBatch {
            actor: "owner".to_owned(),
            operation: "mark_duplicate".to_owned()
        }
    );
    let written: Vec<StoredEntry> = entries(&setup.path)
        .into_iter()
        .filter(|entry| entry.batch == batch.0)
        .collect();
    assert_eq!(
        written,
        [StoredEntry {
            batch: batch.0,
            record: ("transaction_id", copy.0),
            field: Some("duplicate_of".to_owned()),
            old: None,
            new: Some(kept.0.to_string()),
        }]
    );
}

#[test]
fn the_same_mark_sent_twice_changes_nothing_the_second_time_and_writes_no_batch() {
    let setup = setup();
    let kept = setup.posted("2026-12-01");
    let copy = setup.posted("2026-12-03");
    setup.mark(copy, kept).unwrap();
    let before = setup.written();
    assert_eq!(setup.mark(copy, kept).unwrap(), (None, false));
    assert_eq!(setup.written(), before);
    assert_eq!(duplicates(&setup.path), [None, Some(kept)]);
}

#[test]
fn the_kept_transaction_must_be_counted_and_nothing_is_written_otherwise() {
    let setup = setup();
    let copy = setup.posted("2026-12-03");
    let pending = add_transaction(
        &setup.path,
        setup.account,
        "2026-12-01",
        "COFFEE",
        "pending",
    );
    let unlinked = setup.posted("2026-12-01");
    end_links(&setup.path, unlinked);
    let kept = setup.posted("2026-12-01");
    let marked = setup.posted("2026-12-02");
    setup.mark(marked, kept).unwrap();
    let before = setup.written();
    for not_counted in [pending, unlinked, marked] {
        let error = setup.mark(copy, not_counted).unwrap_err();
        assert!(
            matches!(error, StorageError::KeptNotCounted(of) if of == not_counted),
            "{error:?}"
        );
    }
    assert_eq!(setup.written(), before);
    assert_eq!(duplicates(&setup.path)[0], None);
    assert!(transactions(&setup.path)[0].counted);
}

#[test]
fn a_pending_transaction_is_never_marked_and_no_batch_is_written() {
    let setup = setup();
    let kept = setup.posted("2026-12-01");
    let pending = add_transaction(
        &setup.path,
        setup.account,
        "2026-12-01",
        "COFFEE",
        "pending",
    );
    let before = setup.written();
    let error = setup.mark(pending, kept).unwrap_err();
    assert!(
        matches!(error, StorageError::TransactionPending(transaction) if transaction == pending),
        "{error:?}"
    );
    assert_eq!(setup.written(), before);
    assert_eq!(duplicates(&setup.path), [None, None]);
}

#[test]
fn a_copy_in_another_account_of_another_amount_is_marked_and_the_purchase_is_counted_once() {
    let setup = setup();
    let connection = add_connection(&setup.path, "item-2", "token-2");
    let other = add_account(&setup.path, connection, "account-2");
    let kept = setup.posted("2026-12-01");
    let copy = add_amount(&setup.path, other, 1250, "posted");
    let counted_total = |setup: &Setup| -> i64 {
        transactions(&setup.path)
            .iter()
            .filter(|transaction| transaction.counted)
            .map(|transaction| transaction.amount)
            .sum()
    };
    assert_eq!(counted_total(&setup), 1234 + 1250);
    assert!(setup.mark(copy, kept).unwrap().1);
    assert_eq!(counted_total(&setup), 1234);
    assert_eq!(duplicates(&setup.path), [None, Some(kept)]);
}

#[test]
fn a_transaction_is_never_marked_a_duplicate_of_itself() {
    let setup = setup();
    let kept = setup.posted("2026-12-01");
    let before = setup.written();
    let error = setup.mark(kept, kept).unwrap_err();
    assert!(
        matches!(error, StorageError::DuplicateOfItself(transaction) if transaction == kept),
        "{error:?}"
    );
    assert_eq!(setup.written(), before);
}

#[test]
fn an_unknown_transaction_on_either_side_is_refused_by_its_identifier() {
    let setup = setup();
    let kept = setup.posted("2026-12-01");
    let unknown = TransactionId(99);
    let before = setup.written();
    for (transaction, of) in [(unknown, kept), (kept, unknown)] {
        let error = setup.mark(transaction, of).unwrap_err();
        assert!(
            matches!(error, StorageError::TransactionNotFound(missing) if missing == unknown),
            "{error:?}"
        );
    }
    assert_eq!(setup.written(), before);
}

#[test]
fn a_transaction_marked_already_is_refused_with_the_transaction_it_duplicates() {
    let setup = setup();
    let first = setup.posted("2026-12-01");
    let second = setup.posted("2026-12-02");
    let copy = setup.posted("2026-12-03");
    setup.mark(copy, first).unwrap();
    let before = setup.written();
    let error = setup.mark(copy, second).unwrap_err();
    assert!(
        matches!(error, StorageError::AlreadyMarked { transaction, of } if transaction == copy && of == first),
        "{error:?}"
    );
    assert_eq!(setup.written(), before);
    assert_eq!(duplicates(&setup.path), [None, None, Some(first)]);
}

#[test]
fn a_kept_transaction_marked_later_leaves_its_own_duplicates_marked() {
    let setup = setup();
    let first = setup.posted("2026-12-01");
    let second = setup.posted("2026-12-02");
    let copy = setup.posted("2026-12-03");
    setup.mark(copy, second).unwrap();
    setup.mark(second, first).unwrap();
    assert_eq!(duplicates(&setup.path), [None, Some(first), Some(second)]);
    let counted: Vec<bool> = transactions(&setup.path)
        .iter()
        .map(|transaction| transaction.counted)
        .collect();
    assert_eq!(counted, [true, false, false]);
}
