use super::{
    MarkDuplicateRequest, MarkedDuplicate, SeparatePurchasesRequest, Separated, mark_duplicate,
    separate_purchases,
};
use crate::ops::{
    Agent, Caller, CreateKeyRequest, OpError, OwnerUndoRequest, UndoRequest, create_key,
    owner_undo, undo,
};
use crate::storage::testing::{
    add_account, add_connection, add_transaction, batch_ids, duplicates, end_links, transactions,
};
use crate::storage::{self, AccountId, BatchId, DATABASE_FILE, Database, KeyKind, Opened};
use crate::storage::{KeyId, TransactionId};
use std::path::PathBuf;
use tempfile::TempDir;

struct Fixture {
    database: Database,
    path: PathBuf,
    _dir: TempDir,
    account: AccountId,
}

fn now() -> jiff::Timestamp {
    jiff::Timestamp::from_millisecond(1_765_000_000_000).unwrap()
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(DATABASE_FILE);
    let Opened::Ready(database) = storage::open(&path).unwrap() else {
        panic!("a new database is never newer");
    };
    let connection = add_connection(&path, "item-1", "token");
    let account = add_account(&path, connection, "account-1");
    Fixture {
        database,
        path,
        _dir: dir,
        account,
    }
}

impl Fixture {
    /// A posted purchase of 12.34 with a live link, posted on `date`.
    fn posted(&self, date: &str) -> TransactionId {
        add_transaction(&self.path, self.account, date, "COFFEE", "posted")
    }

    async fn mark(
        &self,
        caller: Caller,
        transaction: TransactionId,
        of: TransactionId,
    ) -> Result<MarkedDuplicate, OpError> {
        let request = MarkDuplicateRequest { transaction, of };
        mark_duplicate(&self.database, caller, request, now()).await
    }

    async fn separate(
        &self,
        caller: Caller,
        transaction: TransactionId,
        from: TransactionId,
    ) -> Result<Separated, OpError> {
        let request = SeparatePurchasesRequest { transaction, from };
        separate_purchases(&self.database, caller, request, now()).await
    }

    fn counted(&self) -> Vec<bool> {
        transactions(&self.path)
            .iter()
            .map(|transaction| transaction.counted)
            .collect()
    }
}

fn agent(kind: KeyKind) -> Caller {
    Caller::Agent(Agent {
        id: KeyId(1),
        name: "agent".to_owned(),
        kind,
    })
}

#[tokio::test]
async fn the_owner_marks_a_duplicate_which_stops_being_counted_until_the_owner_undoes_the_mark() {
    let fixture = fixture();
    let kept = fixture.posted("2026-12-01");
    let copy = fixture.posted("2026-12-03");
    let answer = fixture.mark(Caller::Owner, copy, kept).await.unwrap();
    let marked = BatchId(*batch_ids(&fixture.path).last().unwrap());
    assert_eq!(
        answer,
        MarkedDuplicate {
            marked: true,
            batch: Some(marked)
        }
    );
    assert_eq!(
        serde_json::to_value(&answer).unwrap(),
        serde_json::json!({"marked": true, "batch": marked.0})
    );
    assert_eq!(fixture.counted(), [true, false]);

    let again = fixture.mark(Caller::Owner, copy, kept).await.unwrap();
    assert_eq!(
        again,
        MarkedDuplicate {
            marked: false,
            batch: None
        }
    );
    assert_eq!(*batch_ids(&fixture.path).last().unwrap(), marked.0);

    let request = OwnerUndoRequest { batch: marked };
    let undone = owner_undo(&fixture.database, Caller::Owner, request, now())
        .await
        .unwrap();
    assert_eq!(undone.restored, 1);
    assert_eq!(fixture.counted(), [true, true]);
    assert_eq!(duplicates(&fixture.path), [None, None]);
}

#[tokio::test]
async fn each_refusal_answers_with_its_code() {
    let fixture = fixture();
    let kept = fixture.posted("2026-12-01");
    let copy = fixture.posted("2026-12-03");
    let other = fixture.posted("2026-12-04");
    let unlinked = fixture.posted("2026-12-05");
    let pending = add_transaction(
        &fixture.path,
        fixture.account,
        "2026-12-06",
        "COFFEE",
        "pending",
    );
    end_links(&fixture.path, unlinked);
    fixture.mark(Caller::Owner, copy, kept).await.unwrap();
    for (transaction, of, code) in [
        (other, unlinked, "kept_not_counted"),
        (other, copy, "kept_not_counted"),
        (kept, kept, "duplicate_of_itself"),
        (pending, kept, "transaction_pending"),
        (copy, other, "already_marked"),
        (TransactionId(99), kept, "transaction_not_found"),
        (other, TransactionId(99), "transaction_not_found"),
    ] {
        let error = fixture
            .mark(Caller::Owner, transaction, of)
            .await
            .unwrap_err();
        assert_eq!(error.code(), code, "{transaction:?} of {of:?}");
    }
}

#[tokio::test]
async fn no_agent_key_marks_a_duplicate_and_the_agent_undo_refuses_the_owner_s_mark() {
    let fixture = fixture();
    let request = CreateKeyRequest {
        name: "agent".to_owned(),
        kind: KeyKind::Full,
    };
    create_key(&fixture.database, Caller::Owner, request, now())
        .await
        .unwrap();
    let kept = fixture.posted("2026-12-01");
    let copy = fixture.posted("2026-12-03");
    for kind in [KeyKind::ReadOnly, KeyKind::Sorter, KeyKind::Full] {
        let error = fixture.mark(agent(kind), copy, kept).await.unwrap_err();
        assert!(matches!(error, OpError::NotAllowed), "{kind:?}: {error:?}");
    }
    assert_eq!(fixture.counted(), [true, true]);
    fixture.mark(Caller::Owner, copy, kept).await.unwrap();
    let marked = BatchId(*batch_ids(&fixture.path).last().unwrap());
    let request = UndoRequest {
        batch: marked,
        preview: false,
    };
    let error = undo(&fixture.database, agent(KeyKind::Full), request, now())
        .await
        .unwrap_err();
    assert_eq!(error.code(), "batch_not_undoable");
    assert_eq!(fixture.counted(), [true, false]);
}

#[test]
fn the_request_names_both_transactions_and_takes_no_preview_flag() {
    let request: MarkDuplicateRequest =
        serde_json::from_str(r#"{"transaction": 7, "of": 3}"#).unwrap();
    assert_eq!(
        (request.transaction, request.of),
        (TransactionId(7), TransactionId(3))
    );
    for refused in [
        r#"{"transaction": 7, "of": 3, "preview": true}"#,
        r#"{"transaction": 7}"#,
        r#"{"of": 3}"#,
    ] {
        assert!(
            serde_json::from_str::<MarkDuplicateRequest>(refused).is_err(),
            "{refused}"
        );
    }
}

#[tokio::test]
async fn the_owner_separates_two_purchases_a_mark_joined_answers_with_the_batch_and_undoes_it() {
    let fixture = fixture();
    let request = CreateKeyRequest {
        name: "agent".to_owned(),
        kind: KeyKind::Full,
    };
    create_key(&fixture.database, Caller::Owner, request, now())
        .await
        .unwrap();
    let kept = fixture.posted("2026-12-01");
    let copy = fixture.posted("2026-12-03");
    fixture.mark(Caller::Owner, copy, kept).await.unwrap();
    for kind in [KeyKind::ReadOnly, KeyKind::Sorter, KeyKind::Full] {
        let error = fixture.separate(agent(kind), copy, kept).await.unwrap_err();
        assert!(matches!(error, OpError::NotAllowed), "{kind:?}: {error:?}");
    }
    let refused = fixture
        .separate(Caller::Owner, copy, copy)
        .await
        .unwrap_err();
    assert_eq!(refused.code(), "not_separable");
    assert_eq!(fixture.counted(), [true, false]);

    let answer = fixture.separate(Caller::Owner, copy, kept).await.unwrap();

    let separated = BatchId(*batch_ids(&fixture.path).last().unwrap());
    assert_eq!(
        serde_json::to_value(&answer).unwrap(),
        serde_json::json!({"separated": true, "batch": separated.0})
    );
    assert_eq!(fixture.counted(), [true, true]);
    assert_eq!(
        fixture.separate(Caller::Owner, copy, kept).await.unwrap(),
        Separated {
            separated: false,
            batch: None
        }
    );
    let request = UndoRequest {
        batch: separated,
        preview: false,
    };
    let error = undo(&fixture.database, agent(KeyKind::Full), request, now())
        .await
        .unwrap_err();
    assert_eq!(error.code(), "batch_not_undoable");
    let request = OwnerUndoRequest { batch: separated };
    let undone = owner_undo(&fixture.database, Caller::Owner, request, now())
        .await
        .unwrap();
    assert_eq!(undone.restored, 1);
    assert_eq!(fixture.counted(), [true, false]);
    assert_eq!(duplicates(&fixture.path), [None, Some(kept)]);
}

#[test]
fn the_separation_names_both_transactions_and_takes_no_preview_flag() {
    let request: SeparatePurchasesRequest =
        serde_json::from_str(r#"{"transaction": 7, "from": 3}"#).unwrap();
    assert_eq!(
        (request.transaction, request.from),
        (TransactionId(7), TransactionId(3))
    );
    for refused in [
        r#"{"transaction": 7, "from": 3, "preview": true}"#,
        r#"{"transaction": 7}"#,
        r#"{"from": 3}"#,
    ] {
        assert!(
            serde_json::from_str::<SeparatePurchasesRequest>(refused).is_err(),
            "{refused}"
        );
    }
}

#[tokio::test]
async fn the_owner_s_undo_of_a_separation_is_refused_after_the_kept_transaction_was_marked_onto_the_separated_one()
 {
    let fixture = fixture();
    let kept = fixture.posted("2026-12-01");
    let copy = fixture.posted("2026-12-03");
    fixture.mark(Caller::Owner, copy, kept).await.unwrap();
    let answer = fixture.separate(Caller::Owner, copy, kept).await.unwrap();
    let separated = answer.batch.unwrap();
    fixture.mark(Caller::Owner, kept, copy).await.unwrap();
    let batches = batch_ids(&fixture.path).len();

    let request = OwnerUndoRequest { batch: separated };
    let error = owner_undo(&fixture.database, Caller::Owner, request, now())
        .await
        .unwrap_err();

    assert_eq!(error.code(), "undo_kept_not_counted");
    assert!(
        matches!(
            error,
            OpError::UndoKeptNotCounted { batch, transaction, of }
                if batch == separated && transaction == copy && of == kept
        ),
        "{error:?}"
    );
    assert_eq!(fixture.counted(), [false, true], "the purchase counts once");
    assert_eq!(duplicates(&fixture.path), [Some(copy), None]);
    assert_eq!(
        batch_ids(&fixture.path).len(),
        batches,
        "no batch is written"
    );
}
