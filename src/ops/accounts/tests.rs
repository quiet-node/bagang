use super::{
    AccountList, CloseAccountRequest, ClosedAccount, CreateAccountRequest, ListAccountsRequest,
    close_account, create_account, list_accounts,
};
use crate::ops::{Agent, Caller, CreateKeyRequest, HistoryRequest, OpError, create_key, history};
use crate::storage::testing::{StoredBatch, add_account, add_connection, batches};
use crate::storage::{
    self, Account, AccountId, BatchId, DATABASE_FILE, Database, KeyKind, Opened, Record,
};
use serde_json::json;
use std::path::PathBuf;
use tempfile::TempDir;

struct Fixture {
    database: Database,
    path: PathBuf,
    _dir: TempDir,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(DATABASE_FILE);
    let Opened::Ready(database) = storage::open(&path).unwrap() else {
        panic!("a new database is never newer");
    };
    Fixture {
        database,
        path,
        _dir: dir,
    }
}

fn now() -> jiff::Timestamp {
    jiff::Timestamp::from_millisecond(1_765_000_000_000).unwrap()
}

async fn create(fixture: &Fixture, name: &str) -> Result<Account, OpError> {
    let request = CreateAccountRequest {
        name: name.to_owned(),
    };
    create_account(&fixture.database, Caller::Owner, request, now()).await
}

async fn close(fixture: &Fixture, id: AccountId) -> Result<ClosedAccount, OpError> {
    close_account(
        &fixture.database,
        Caller::Owner,
        CloseAccountRequest { id },
        true,
        now(),
    )
    .await
}

async fn list(fixture: &Fixture, cursor: Option<AccountId>) -> AccountList {
    list_accounts(
        &fixture.database,
        Caller::Owner,
        ListAccountsRequest { cursor },
    )
    .await
    .unwrap()
}

fn owner_batch(operation: &str) -> StoredBatch {
    StoredBatch {
        actor: "owner".to_owned(),
        operation: operation.to_owned(),
    }
}

#[tokio::test]
async fn the_owner_creates_an_account_with_no_provider_in_one_owner_batch() {
    let fixture = fixture();
    let account = create(&fixture, "  Credit union checking  ").await.unwrap();
    assert_eq!(
        account,
        Account {
            id: AccountId(1),
            name: "Credit union checking".to_owned(),
            institution: None,
            last_four: None,
            closed: false,
        }
    );
    assert_eq!(batches(&fixture.path), [owner_batch("create_account")]);
    assert_eq!(list(&fixture, None).await.accounts, [account]);
}

#[tokio::test]
async fn an_account_name_is_cleaned_like_a_category_name_and_is_1_to_40_characters() {
    let fixture = fixture();
    let longest = "é".repeat(40);
    assert_eq!(create(&fixture, &longest).await.unwrap().name, longest);
    for (given, kept) in [
        ("\u{2708}\u{FE0F} Travel", "\u{2708} Travel"),
        ("Checking\u{2028}\u{200B}", "Checking"),
        ("\u{202E}Card\n", "Card"),
    ] {
        assert_eq!(
            create(&fixture, given).await.unwrap().name,
            kept,
            "{given:?}"
        );
    }
    for bad in [
        String::new(),
        "   ".to_owned(),
        "a".repeat(41),
        "\u{200B}\u{7}".to_owned(),
    ] {
        assert!(
            matches!(
                create(&fixture, &bad).await,
                Err(OpError::AccountNameInvalid)
            ),
            "{bad:?}"
        );
    }
    assert_eq!(batches(&fixture.path).len(), 4);
}

#[tokio::test]
async fn creating_the_same_name_twice_makes_two_accounts() {
    let fixture = fixture();
    let first = create(&fixture, "Checking").await.unwrap();
    let second = create(&fixture, "Checking").await.unwrap();
    assert_ne!(first.id, second.id);
    assert_eq!(list(&fixture, None).await.total, 2);
}

#[tokio::test]
async fn closing_an_account_keeps_it_listed_as_closed_in_one_owner_batch() {
    let fixture = fixture();
    let account = create(&fixture, "Savings").await.unwrap();
    assert_eq!(
        close(&fixture, account.id).await.unwrap(),
        ClosedAccount {
            closed: true,
            batch: Some(BatchId(2))
        }
    );
    assert_eq!(
        batches(&fixture.path),
        [owner_batch("create_account"), owner_batch("close_account")]
    );
    let listed = list(&fixture, None).await;
    assert_eq!(listed.total, 1);
    assert!(listed.accounts[0].closed);
}

#[tokio::test]
async fn closing_a_closed_account_again_changes_nothing() {
    let fixture = fixture();
    let account = create(&fixture, "Savings").await.unwrap();
    close(&fixture, account.id).await.unwrap();
    assert_eq!(
        close(&fixture, account.id).await.unwrap(),
        ClosedAccount {
            closed: false,
            batch: None
        }
    );
    assert_eq!(batches(&fixture.path).len(), 2);
}

#[tokio::test]
async fn closing_an_unknown_account_is_refused() {
    let fixture = fixture();
    assert!(matches!(
        close(&fixture, AccountId(9)).await,
        Err(OpError::AccountNotFound)
    ));
    assert!(batches(&fixture.path).is_empty());
}

#[tokio::test]
async fn an_account_of_a_bank_connection_that_exists_is_not_closed() {
    let fixture = fixture();
    let connection = add_connection(&fixture.path, "item-1", "sentinel-access-token");
    let account = add_account(&fixture.path, connection, "account-checking-1");
    assert!(matches!(
        close(&fixture, account).await,
        Err(OpError::AccountConnected)
    ));
    assert!(
        batches(&fixture.path)
            .iter()
            .all(|batch| batch.operation != "close_account")
    );
    assert!(!list(&fixture, None).await.accounts[0].closed);
}

#[tokio::test]
async fn accounts_list_50_at_a_time_with_a_cursor_and_a_total() {
    let fixture = fixture();
    for n in 1..=51 {
        create(&fixture, &format!("Account {n}")).await.unwrap();
    }
    let first = list(&fixture, None).await;
    assert_eq!(first.accounts.len(), 50);
    assert_eq!(first.accounts[0].id, AccountId(1));
    assert_eq!(first.cursor, Some(AccountId(51)));
    assert_eq!(first.total, 51);
    let second = list(&fixture, first.cursor).await;
    assert_eq!(second.accounts.len(), 1);
    assert_eq!(second.accounts[0].name, "Account 51");
    assert_eq!(second.cursor, None);
    assert_eq!(second.total, 51);
}

#[tokio::test]
async fn history_shows_creating_and_closing_an_account() {
    let fixture = fixture();
    let reader = CreateKeyRequest {
        name: "reader".to_owned(),
        kind: KeyKind::ReadOnly,
    };
    let key = create_key(&fixture.database, Caller::Owner, reader, now())
        .await
        .unwrap();
    let account = create(&fixture, "Savings").await.unwrap();
    close(&fixture, account.id).await.unwrap();
    let agent = Caller::Agent(Agent {
        id: key.id,
        name: key.name,
        kind: KeyKind::ReadOnly,
    });
    let shown = history(&fixture.database, agent, HistoryRequest::default())
        .await
        .unwrap();
    assert_eq!(shown.total, 3);
    let closed = &shown.entries[0];
    assert_eq!(closed.record, Some(Record::Account(account.id)));
    assert_eq!(closed.operation, "close_account");
    assert_eq!(
        (closed.old.clone(), closed.new.clone()),
        (Some(json!(false)), Some(json!(true)))
    );
    let created = &shown.entries[1];
    assert_eq!(created.record, Some(Record::Account(account.id)));
    assert_eq!(created.operation, "create_account");
    assert_eq!(created.new.as_ref().unwrap()["name"], json!("Savings"));
}

#[test]
fn account_requests_refuse_an_unknown_field() {
    assert!(serde_json::from_str::<ListAccountsRequest>("{}").is_ok());
    assert!(serde_json::from_str::<ListAccountsRequest>(r#"{"cursor": 2}"#).is_ok());
    assert!(serde_json::from_str::<ListAccountsRequest>(r#"{"closed": true}"#).is_err());
    assert!(serde_json::from_str::<CreateAccountRequest>(r#"{"name": "Card"}"#).is_ok());
    assert!(
        serde_json::from_str::<CreateAccountRequest>(r#"{"name": "Card", "institution": "x"}"#)
            .is_err()
    );
    assert!(serde_json::from_str::<CloseAccountRequest>(r#"{"id": 1}"#).is_ok());
    assert!(serde_json::from_str::<CloseAccountRequest>("{}").is_err());
}
