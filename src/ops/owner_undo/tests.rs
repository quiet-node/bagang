use super::{OwnerUndoRequest, OwnerUndone, owner_undo};
use crate::import::csv::{AmountColumns, DateFormat, Layout};
use crate::ops::{
    Agent, Caller, CloseAccountRequest, CreateAccountRequest, CreateKeyRequest,
    ExcludeImportRequest, ImportCsvRequest, MarkDuplicateRequest, OpError,
    SeparatePurchasesRequest, UndoRequest, close_account, create_account, create_key,
    exclude_import, import_csv, mark_duplicate, separate_purchases, undo,
};
use crate::storage::testing::{account_closed, batch_ids, transactions};
use crate::storage::{
    self, AccountId, BatchId, DATABASE_FILE, Database, ImportId, KeyKind, Opened, Record,
};
use std::path::PathBuf;
use tempfile::TempDir;

struct Fixture {
    database: Database,
    path: PathBuf,
    dir: TempDir,
    account: AccountId,
}

fn now() -> jiff::Timestamp {
    jiff::Timestamp::from_millisecond(1_765_000_000_000).unwrap()
}

async fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(DATABASE_FILE);
    let Opened::Ready(database) = storage::open(&path).unwrap() else {
        panic!("a new database is never newer");
    };
    let request = CreateAccountRequest {
        name: "Credit union checking".to_owned(),
    };
    let account = create_account(&database, Caller::Owner, request, now())
        .await
        .unwrap()
        .id;
    Fixture {
        database,
        path,
        dir,
        account,
    }
}

impl Fixture {
    fn last_batch(&self) -> BatchId {
        BatchId(*batch_ids(&self.path).last().unwrap())
    }

    /// Imports a CSV file of one purchase into the fixture's account.
    async fn import(&self) -> Result<ImportId, OpError> {
        self.import_row("12/01/2026,COFFEE,12.34,").await
    }

    /// Imports a CSV file of the one row `row` into the fixture's account.
    async fn import_row(&self, row: &str) -> Result<ImportId, OpError> {
        let file = self.dir.path().join("april.csv");
        std::fs::write(&file, format!("Date,Description,Debit,Credit\n{row}\n")).unwrap();
        let layout = Layout {
            currency: "USD".to_owned(),
            date_column: "Date".to_owned(),
            date_format: DateFormat::MonthDayYear,
            description_column: "Description".to_owned(),
            amount: AmountColumns::DebitCredit {
                debit: "Debit".to_owned(),
                credit: "Credit".to_owned(),
            },
        };
        let request = ImportCsvRequest {
            file,
            account: self.account,
            layout,
        };
        Ok(import_csv(&self.database, Caller::Owner, request, now())
            .await?
            .import)
    }

    /// Excludes `import` and returns whether that changed it.
    async fn exclude(&self, import: ImportId) -> bool {
        exclude_import(
            &self.database,
            Caller::Owner,
            ExcludeImportRequest { import },
            now(),
        )
        .await
        .unwrap()
        .excluded
    }

    async fn undo(&self, caller: Caller, batch: BatchId) -> Result<OwnerUndone, OpError> {
        owner_undo(&self.database, caller, OwnerUndoRequest { batch }, now()).await
    }

    fn counted(&self) -> bool {
        transactions(&self.path)[0].counted
    }
}

#[tokio::test]
async fn the_owner_undoes_an_exclusion_its_transactions_count_again_and_the_import_can_be_excluded_again()
 {
    let fixture = fixture().await;
    let import = fixture.import().await.unwrap();
    assert!(fixture.exclude(import).await);
    let excluded = fixture.last_batch();
    assert!(!fixture.counted());

    let undone = fixture.undo(Caller::Owner, excluded).await.unwrap();
    assert_eq!(
        undone,
        OwnerUndone {
            batch: Some(fixture.last_batch()),
            undid: excluded,
            restored: 1,
            left: Vec::new(),
        }
    );
    assert!(fixture.counted(), "the import's transaction counts again");
    assert_eq!(
        serde_json::to_value(&undone).unwrap(),
        serde_json::json!({"batch": excluded.0 + 1, "undid": excluded.0, "restored": 1, "left": []})
    );

    assert!(fixture.exclude(import).await, "excluded again");
    assert!(!fixture.counted());
}

#[tokio::test]
async fn the_owner_undoes_the_close_of_an_account_which_then_accepts_an_import() {
    let fixture = fixture().await;
    let request = CloseAccountRequest {
        id: fixture.account,
    };
    close_account(&fixture.database, Caller::Owner, request, now())
        .await
        .unwrap();
    let closed = fixture.last_batch();
    assert_eq!(fixture.import().await.unwrap_err().code(), "account_closed");

    fixture.undo(Caller::Owner, closed).await.unwrap();
    assert!(!account_closed(&fixture.path, fixture.account));
    fixture.import().await.unwrap();
}

#[tokio::test]
async fn an_owner_undo_sent_twice_is_refused_the_second_time_with_the_batch_that_undid_it() {
    let fixture = fixture().await;
    let import = fixture.import().await.unwrap();
    fixture.exclude(import).await;
    let excluded = fixture.last_batch();
    let first = fixture.undo(Caller::Owner, excluded).await.unwrap();
    let batches = batch_ids(&fixture.path).len();
    let error = fixture.undo(Caller::Owner, excluded).await.unwrap_err();
    assert_eq!(error.code(), "already_undone");
    assert!(
        matches!(error, OpError::AlreadyUndone { batch, by } if batch == excluded && Some(by) == first.batch),
        "{error:?}"
    );
    assert_eq!(batch_ids(&fixture.path).len(), batches);
    assert!(fixture.counted());
}

#[tokio::test]
async fn the_owner_undo_refuses_an_import_and_an_unknown_batch() {
    let fixture = fixture().await;
    fixture.import().await.unwrap();
    let imported = fixture.last_batch();
    let error = fixture.undo(Caller::Owner, imported).await.unwrap_err();
    assert_eq!(error.code(), "batch_not_undoable");
    let error = fixture.undo(Caller::Owner, BatchId(99)).await.unwrap_err();
    assert_eq!(error.code(), "batch_not_found");
}

#[tokio::test]
async fn no_agent_key_runs_the_owner_undo_and_the_agent_undo_refuses_an_owner_batch() {
    let fixture = fixture().await;
    let import = fixture.import().await.unwrap();
    fixture.exclude(import).await;
    let excluded = fixture.last_batch();
    let request = CreateKeyRequest {
        name: "agent".to_owned(),
        kind: KeyKind::Full,
    };
    let key = create_key(&fixture.database, Caller::Owner, request, now())
        .await
        .unwrap();
    for kind in [KeyKind::ReadOnly, KeyKind::Sorter, KeyKind::Full] {
        let agent = Caller::Agent(Agent {
            id: key.id,
            name: "agent".to_owned(),
            kind,
        });
        let error = fixture.undo(agent, excluded).await.unwrap_err();
        assert!(matches!(error, OpError::NotAllowed), "{kind:?}: {error:?}");
    }
    let full = Caller::Agent(Agent {
        id: key.id,
        name: "agent".to_owned(),
        kind: KeyKind::Full,
    });
    let request = UndoRequest {
        batch: excluded,
        preview: false,
    };
    let error = undo(&fixture.database, full, request, now())
        .await
        .unwrap_err();
    assert_eq!(error.code(), "batch_not_undoable");
    assert!(!fixture.counted());
}

#[test]
fn the_answer_names_each_record_left_by_its_kind() {
    let import = ImportId(3);
    let excluded = BatchId(4);
    let left = OwnerUndone {
        batch: None,
        undid: excluded,
        restored: 0,
        left: vec![Record::FileImport(import)],
    };
    assert_eq!(
        serde_json::to_value(&left).unwrap()["left"],
        serde_json::json!([{"file_import": import.0}])
    );
}

#[test]
fn the_request_names_the_batch_and_takes_no_preview_flag() {
    let request: OwnerUndoRequest = serde_json::from_str(r#"{"batch": 4}"#).unwrap();
    assert_eq!(request.batch, BatchId(4));
    assert!(serde_json::from_str::<OwnerUndoRequest>(r#"{"batch": 4, "preview": true}"#).is_err());
    assert!(serde_json::from_str::<OwnerUndoRequest>("{}").is_err());
}

#[tokio::test]
async fn each_owner_command_that_writes_a_batch_answers_with_it_and_with_none_when_nothing_changed()
{
    let fixture = fixture().await;
    let import = fixture.import().await.unwrap();
    fixture
        .import_row("12/03/2026,COFFEE,12.34,")
        .await
        .unwrap();
    let held = transactions(&fixture.path);
    let request = || MarkDuplicateRequest {
        transaction: held[1].id,
        of: held[0].id,
    };
    let marked = mark_duplicate(&fixture.database, Caller::Owner, request(), now())
        .await
        .unwrap();
    let mark = fixture.last_batch();
    assert_eq!(
        serde_json::to_value(&marked).unwrap(),
        serde_json::json!({"marked": true, "batch": mark.0})
    );
    let again = mark_duplicate(&fixture.database, Caller::Owner, request(), now())
        .await
        .unwrap();
    assert_eq!(
        serde_json::to_value(&again).unwrap(),
        serde_json::json!({"marked": false, "batch": null})
    );

    let separate = || SeparatePurchasesRequest {
        transaction: held[1].id,
        from: held[0].id,
    };
    let separated = separate_purchases(&fixture.database, Caller::Owner, separate(), now())
        .await
        .unwrap();
    let separation = fixture.last_batch();
    assert_eq!(
        serde_json::to_value(&separated).unwrap(),
        serde_json::json!({"separated": true, "batch": separation.0})
    );
    let again = separate_purchases(&fixture.database, Caller::Owner, separate(), now())
        .await
        .unwrap();
    assert_eq!(
        serde_json::to_value(&again).unwrap(),
        serde_json::json!({"separated": false, "batch": null})
    );

    let exclude = || ExcludeImportRequest { import };
    let excluded = exclude_import(&fixture.database, Caller::Owner, exclude(), now())
        .await
        .unwrap();
    let exclusion = fixture.last_batch();
    assert_eq!(
        serde_json::to_value(&excluded).unwrap(),
        serde_json::json!({"excluded": true, "batch": exclusion.0})
    );
    let again = exclude_import(&fixture.database, Caller::Owner, exclude(), now())
        .await
        .unwrap();
    assert_eq!(
        serde_json::to_value(&again).unwrap(),
        serde_json::json!({"excluded": false, "batch": null})
    );

    let close = || CloseAccountRequest {
        id: fixture.account,
    };
    let closed = close_account(&fixture.database, Caller::Owner, close(), now())
        .await
        .unwrap();
    let closing = fixture.last_batch();
    assert_eq!(
        serde_json::to_value(&closed).unwrap(),
        serde_json::json!({"closed": true, "batch": closing.0})
    );
    let again = close_account(&fixture.database, Caller::Owner, close(), now())
        .await
        .unwrap();
    assert_eq!(
        serde_json::to_value(&again).unwrap(),
        serde_json::json!({"closed": false, "batch": null})
    );

    for batch in [closing, exclusion, separation] {
        let undone = fixture.undo(Caller::Owner, batch).await.unwrap();
        assert_eq!(undone.restored, 1, "{batch:?}");
    }
}
