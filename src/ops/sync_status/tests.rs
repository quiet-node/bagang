use super::{BackupState, SyncStatus, SyncStatusRequest, accounts_and_sync_status};
use crate::bank_text::BankText;
use crate::money::Cents;
use crate::ops::{
    Agent, BackupFailure, BackupRequest, Caller, CloseAccountRequest, CreateAccountRequest,
    ExcludeImportRequest, ImportOfxRequest, OpError, PAGE, backup, close_account, create_account,
    exclude_import, import_ofx,
};
use crate::plaid::{Changes, History, PlaidError, Refusal, Refused, Removed, Skipped, Transaction};
use crate::secret::Secret;
use crate::storage::testing::{CONNECTED_AT, add_account, add_connection, connection};
use crate::storage::{
    self, AccountId, ConnectionId, DATABASE_FILE, Database, ImportId, KeyId, KeyKind, NewSignIn,
    Opened, RepairEnd, SignInKind,
};
use std::path::PathBuf;

fn now() -> jiff::Timestamp {
    jiff::Timestamp::from_millisecond(CONNECTED_AT).unwrap()
}

fn later(hours: i64) -> jiff::Timestamp {
    now() + jiff::SignedDuration::from_hours(hours)
}

fn agent(kind: KeyKind) -> Caller {
    Caller::Agent(Agent {
        id: KeyId(1),
        name: "agent".to_owned(),
        kind,
    })
}

struct Setup {
    dir: tempfile::TempDir,
    path: PathBuf,
    database: Database,
}

fn setup() -> Setup {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(DATABASE_FILE);
    let Opened::Ready(database) = storage::open(&path).unwrap() else {
        panic!("a new database is never newer");
    };
    Setup {
        dir,
        path,
        database,
    }
}

impl Setup {
    async fn status(&self, request: SyncStatusRequest) -> SyncStatus {
        accounts_and_sync_status(
            &self.database,
            agent(KeyKind::ReadOnly),
            request,
            true,
            now(),
        )
        .await
        .unwrap()
    }

    /// The status of the account `id`, on the first page.
    async fn account(&self, id: AccountId) -> serde_json::Value {
        let status = self.status(SyncStatusRequest::default()).await;
        let answer = serde_json::to_value(&status).unwrap();
        answer["accounts"]
            .as_array()
            .unwrap()
            .iter()
            .find(|account| account["id"] == id.0)
            .unwrap()
            .clone()
    }

    async fn create(&self, name: &str) -> AccountId {
        let request = CreateAccountRequest {
            name: name.to_owned(),
        };
        create_account(&self.database, Caller::Owner, request, now())
            .await
            .unwrap()
            .id
    }

    /// Imports into `account` an OFX file named `name` with one purchase posted on `posted`.
    async fn import(&self, account: AccountId, name: &str, posted: &str) -> ImportId {
        let file = self.dir.path().join(name);
        let content = format!(
            "OFXHEADER:100\nDATA:OFXSGML\nVERSION:102\n\n<OFX>\n<BANKMSGSRSV1>\n<STMTTRNRS>\n<STMTRS>\n<CURDEF>USD\n<BANKTRANLIST>\n<STMTTRN>\n<TRNTYPE>OTHER\n<DTPOSTED>{posted}\n<TRNAMT>-10.00\n<FITID>{posted}\n<NAME>SENTINEL BANK TEXT\n</STMTTRN>\n</BANKTRANLIST>\n</STMTRS>\n</STMTTRNRS>\n</BANKMSGSRSV1>\n</OFX>\n"
        );
        std::fs::write(&file, content).unwrap();
        let request = ImportOfxRequest { file, account };
        import_ofx(&self.database, Caller::Owner, request, now())
            .await
            .unwrap()
            .import
    }

    /// Applies one provider update to `connection` that adds `added`, and reports `history`.
    async fn sync(
        &self,
        connection_id: ConnectionId,
        added: Vec<Transaction>,
        history: History,
        at: jiff::Timestamp,
    ) {
        let from = connection(&self.path, connection_id).cursor;
        let changes = Changes {
            added,
            modified: Vec::new(),
            removed: Vec::new(),
            skipped: Skipped::default(),
            refused: Vec::new(),
            cursor: format!("{from}+"),
            history,
        };
        self.database
            .apply_changes(connection_id, "item-1".to_owned(), from, changes, at)
            .await
            .unwrap()
            .unwrap();
    }

    async fn fail(&self, connection_id: ConnectionId, reason: String) {
        self.database
            .record_sync_error(connection_id, reason, now())
            .await
            .unwrap()
            .unwrap();
    }

    /// Applies one provider update to `connection` that adds `added`, removes the identifiers `removed`, and refuses `refused`.
    async fn update(
        &self,
        connection_id: ConnectionId,
        added: Vec<Transaction>,
        removed: &[&str],
        refused: Vec<Refusal>,
    ) {
        let from = connection(&self.path, connection_id).cursor;
        let changes = Changes {
            added,
            modified: Vec::new(),
            removed: removed
                .iter()
                .map(|identifier| Removed {
                    transaction_id: (*identifier).to_owned(),
                })
                .collect(),
            skipped: Skipped::default(),
            refused,
            cursor: format!("{from}+"),
            history: History::Complete,
        };
        self.database
            .apply_changes(connection_id, "item-1".to_owned(), from, changes, now())
            .await
            .unwrap()
            .unwrap();
    }

    /// The refused counts sync status serves, as connection, reason, and count.
    async fn refused_counts(&self) -> Vec<(i64, String, i64)> {
        let answer = serde_json::to_value(self.status(SyncStatusRequest::default()).await).unwrap();
        answer["refused"]
            .as_array()
            .unwrap()
            .iter()
            .map(|count| {
                (
                    count["connection"].as_i64().unwrap(),
                    count["reason"].as_str().unwrap().to_owned(),
                    count["count"].as_i64().unwrap(),
                )
            })
            .collect()
    }
}

/// A refusal of the transaction `id` in the account `checking`.
fn refusal(id: &str, reason: Refused) -> Refusal {
    Refusal {
        transaction_id: Some(id.to_owned()),
        account_id: Some("checking".to_owned()),
        amount_text: Some("12.345".to_owned()),
        date: Some(jiff::civil::date(2026, 12, 1)),
        reason,
    }
}

#[tokio::test]
async fn status_pages_50_accounts_with_a_cursor_and_a_total() {
    let s = setup();
    for n in 0..PAGE + 2 {
        s.create(&format!("Account {n}")).await;
    }
    let first = s.status(SyncStatusRequest::default()).await;
    assert_eq!(first.accounts.len(), PAGE);
    assert_eq!(first.total, 52);
    assert_eq!(first.accounts[0].account.id, AccountId(1));
    assert_eq!(first.cursor, Some(AccountId(51)));
    let second = s
        .status(SyncStatusRequest {
            cursor: first.cursor,
        })
        .await;
    let ids: Vec<i64> = second
        .accounts
        .iter()
        .map(|status| status.account.id.0)
        .collect();
    assert_eq!(ids, [51, 52]);
    assert_eq!(second.cursor, None);
    assert_eq!(second.total, 52);
}

#[tokio::test]
async fn an_account_with_no_connection_shows_its_name_whether_it_is_closed_and_no_connection() {
    let s = setup();
    let open = s.create("Credit union checking").await;
    let closed = s.create("Old savings").await;
    close_account(
        &s.database,
        Caller::Owner,
        CloseAccountRequest { id: closed },
        true,
        now(),
    )
    .await
    .unwrap();
    assert_eq!(
        s.account(open).await,
        serde_json::json!({
            "id": open.0,
            "name": "Credit union checking",
            "institution": null,
            "last_four": null,
            "closed": false,
            "not_listed_warning": null,
            "connection": null,
            "latest_posted_date": null,
        })
    );
    assert_eq!(s.account(closed).await["closed"], true);
}

#[tokio::test]
async fn a_connected_account_shows_its_last_update_and_whether_its_initial_import_still_runs() {
    let s = setup();
    let link = add_connection(&s.path, "item-1", "sentinel-access-token");
    let account = add_account(&s.path, link, "checking");
    let before = s.account(account).await;
    assert_eq!(
        before["connection"],
        serde_json::json!({
            "id": link.0,
            "last_ok_at": null,
            "error": null,
            "initial_import_running": true,
            "needs_repair": false,
            "provider_reached_at": null,
            "not_updating_warning": null,
            "consent_expires_at": null,
            "consent_warning": null,
            "removed_at": null,
        })
    );
    s.sync(link, Vec::new(), History::Loading, later(1)).await;
    let loading = s.account(account).await;
    assert_eq!(loading["connection"]["last_ok_at"], later(1).to_string());
    assert_eq!(loading["connection"]["initial_import_running"], true);
    s.sync(link, Vec::new(), History::Complete, later(2)).await;
    let complete = s.account(account).await;
    assert_eq!(complete["connection"]["last_ok_at"], later(2).to_string());
    assert_eq!(complete["connection"]["initial_import_running"], false);
}

#[tokio::test]
async fn a_failed_sync_shows_its_error_until_an_update_succeeds() {
    let s = setup();
    let link = add_connection(&s.path, "item-1", "sentinel-access-token");
    let account = add_account(&s.path, link, "checking");
    s.sync(link, Vec::new(), History::Complete, later(1)).await;
    let unreadable = PlaidError::Unreadable.to_string();
    s.fail(link, unreadable.clone()).await;
    let failed = s.account(account).await;
    assert_eq!(failed["connection"]["error"], unreadable.as_str());
    assert_eq!(failed["connection"]["last_ok_at"], later(1).to_string());
    let login = PlaidError::LoginRequired.to_string();
    s.fail(link, login.clone()).await;
    let repair = s.account(account).await;
    assert_eq!(repair["connection"]["error"], login.as_str());
    s.sync(link, Vec::new(), History::Complete, later(2)).await;
    let repaired = s.account(account).await;
    assert_eq!(repaired["connection"]["error"], serde_json::Value::Null);
}

#[tokio::test]
async fn a_connection_that_needs_repair_says_so_until_an_update_succeeds() {
    let s = setup();
    let link = add_connection(&s.path, "item-1", "sentinel-access-token");
    let account = add_account(&s.path, link, "checking");
    assert_eq!(
        s.account(account).await["connection"]["needs_repair"],
        false
    );
    let login = PlaidError::LoginRequired.to_string();
    s.database
        .record_repair_needed(link, login, later(1))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(s.account(account).await["connection"]["needs_repair"], true);
    s.sync(link, Vec::new(), History::Complete, later(2)).await;
    assert_eq!(
        s.account(account).await["connection"]["needs_repair"],
        false
    );
}

#[tokio::test]
async fn a_finished_repair_clears_the_need_for_repair() {
    let s = setup();
    let link = add_connection(&s.path, "item-1", "sentinel-access-token");
    let account = add_account(&s.path, link, "checking");
    let login = PlaidError::LoginRequired.to_string();
    s.database
        .record_repair_needed(link, login, later(1))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(s.account(account).await["connection"]["needs_repair"], true);
    let repair = NewSignIn {
        kind: SignInKind::Repair(link),
        link_token: Secret::new("sentinel-link-token".to_owned()),
        url: Secret::new("https://example.test/sign-in".to_owned()),
        expires_at: later(3),
        now: later(2),
    };
    let (session, made) = s.database.start_sign_in(repair).await.unwrap().unwrap();
    assert!(made);
    let ended = s
        .database
        .finish_repair(session.id, later(2))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(ended, RepairEnd::Finished);
    assert_eq!(
        s.account(account).await["connection"]["needs_repair"],
        false
    );
}

#[tokio::test]
async fn a_removed_connection_does_not_need_repair() {
    let s = setup();
    let link = add_connection(&s.path, "item-1", "sentinel-access-token");
    let account = add_account(&s.path, link, "checking");
    let login = PlaidError::LoginRequired.to_string();
    s.database
        .record_repair_needed(link, login, later(1))
        .await
        .unwrap()
        .unwrap();
    s.database
        .remove_gone_connection(link, later(2))
        .await
        .unwrap()
        .unwrap();
    let removed = s.account(account).await;
    assert_eq!(removed["connection"]["removed_at"], later(2).to_string());
    assert_eq!(
        removed["connection"]["needs_repair"], false,
        "a removed connection is no longer polled or repaired"
    );
}

/// Sync status lists the refused transactions still open, counted per connection and reason with a plain warning, and serves no identifier, amount, or date of one (ADR-0023 decision 36, ADR-0025 decision 27).
#[tokio::test]
async fn status_counts_the_open_refused_transactions_with_a_warning() {
    let s = setup();
    let link = add_connection(&s.path, "item-1", "sentinel-access-token");
    add_account(&s.path, link, "checking");
    assert!(
        s.status(SyncStatusRequest::default())
            .await
            .refused
            .is_empty()
    );
    let refusal = |id: &str, reason: Refused| Refusal {
        transaction_id: Some(id.to_owned()),
        account_id: Some("checking".to_owned()),
        amount_text: Some("12.345".to_owned()),
        date: Some(jiff::civil::date(2026, 12, 1)),
        reason,
    };
    let from = connection(&s.path, link).cursor;
    let changes = Changes {
        added: Vec::new(),
        modified: Vec::new(),
        removed: Vec::new(),
        skipped: Skipped::default(),
        refused: vec![
            refusal("t-sentinel-1", Refused::MoreThanTwoDecimals),
            refusal("t-sentinel-2", Refused::MoreThanTwoDecimals),
            refusal("t-sentinel-3", Refused::Unreadable),
        ],
        cursor: format!("{from}+"),
        history: History::Complete,
    };
    s.database
        .apply_changes(link, "item-1".to_owned(), from, changes, now())
        .await
        .unwrap()
        .unwrap();
    let answer = serde_json::to_value(s.status(SyncStatusRequest::default()).await).unwrap();
    let refused = answer["refused"].as_array().unwrap();
    let counts: Vec<(i64, &str, i64)> = refused
        .iter()
        .map(|count| {
            (
                count["connection"].as_i64().unwrap(),
                count["reason"].as_str().unwrap(),
                count["count"].as_i64().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        counts,
        [
            (link.0, "more_than_two_decimals", 2),
            (link.0, "unreadable", 1)
        ]
    );
    for count in refused {
        assert_eq!(
            count["warning"],
            "Bagang could not take in a copy of these transactions that the bank sent. Each can be missing from the totals or counted with an earlier amount and date, so totals can be lower or higher than the bank reports. One leaves this list only when the bank later sends a copy that Bagang can take in, or removes the transaction."
        );
    }
    let printed = answer["refused"].to_string();
    for hidden in ["t-sentinel", "12.345", "2026-12-01", "checking"] {
        assert!(!printed.contains(hidden), "{hidden} in {printed}");
    }
}

/// Sync status counts every skipped transaction still open, whatever its date, and says that no total includes it.
#[tokio::test]
async fn sync_status_counts_every_skipped_currency() {
    let s = setup();
    let link = add_connection(&s.path, "item-1", "sentinel-access-token");
    add_account(&s.path, link, "checking");
    let days = [
        Some(jiff::civil::date(2020, 1, 1)),
        Some(jiff::civil::date(2026, 12, 1)),
        None,
    ];
    let refused = (1..)
        .zip(days)
        .map(|(number, date)| Refusal {
            account_id: None,
            amount_text: None,
            date,
            ..refusal(&format!("t-{number}"), Refused::NotUsd)
        })
        .collect();
    s.update(link, Vec::new(), &[], refused).await;
    let answer = serde_json::to_value(s.status(SyncStatusRequest::default()).await).unwrap();
    assert_eq!(
        answer["refused"],
        serde_json::json!([{
            "connection": link.0,
            "reason": "not_usd",
            "count": 3,
            "warning": "These bank transactions are not in US dollars, so Bagang does not take them in and no total includes them. Say so when you give the totals. If one was taken in as US dollars before, that earlier amount is still counted. One leaves this count when the bank removes it or sends it in US dollars. For a removed connection it stays, and a new connection may have sent the same transaction again.",
        }])
    );
}

/// A refusal resolved by a readable copy, a removal, or a second refusal is no longer counted; only the refusals still open are (ADR-0023 decision 36, ADR-0025 decision 27).
#[tokio::test]
async fn a_resolved_refusal_is_no_longer_counted() {
    let s = setup();
    let link = add_connection(&s.path, "item-1", "sentinel-access-token");
    add_account(&s.path, link, "checking");
    let refused = ["t-1", "t-2", "t-3", "t-4"]
        .into_iter()
        .map(|id| refusal(id, Refused::MoreThanTwoDecimals))
        .collect();
    s.update(link, Vec::new(), &[], refused).await;
    let decimals = |count: i64| (link.0, "more_than_two_decimals".to_owned(), count);
    assert_eq!(s.refused_counts().await, [decimals(4)]);
    let readable = Transaction {
        transaction_id: "t-1".to_owned(),
        account_id: "checking".to_owned(),
        amount: Cents::new(1234),
        date: "2026-12-01".parse().unwrap(),
        authorized_date: None,
        description: BankText::new("Coffee".to_owned()),
        pending: false,
        pending_transaction_id: None,
    };
    s.update(link, vec![readable], &[], Vec::new()).await;
    assert_eq!(
        s.refused_counts().await,
        [decimals(3)],
        "resolved as readable"
    );
    s.update(link, Vec::new(), &["t-2"], Vec::new()).await;
    assert_eq!(
        s.refused_counts().await,
        [decimals(2)],
        "resolved as removed"
    );
    s.update(
        link,
        Vec::new(),
        &[],
        vec![refusal("t-3", Refused::Unreadable)],
    )
    .await;
    assert_eq!(
        s.refused_counts().await,
        [decimals(1), (link.0, "unreadable".to_owned(), 1)],
        "resolved as refused again, and its new refusal counted once"
    );
}

/// The open refusals of a removed connection are still counted (ADR-0023 decision 36, ADR-0025 decision 27).
#[tokio::test]
async fn a_removed_connection_still_counts_its_open_refusals() {
    let s = setup();
    let link = add_connection(&s.path, "item-1", "sentinel-access-token");
    let account = add_account(&s.path, link, "checking");
    s.update(
        link,
        Vec::new(),
        &[],
        vec![refusal("t-1", Refused::MoreThanTwoDecimals)],
    )
    .await;
    s.database
        .remove_gone_connection(link, later(1))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        s.account(account).await["connection"]["removed_at"],
        later(1).to_string()
    );
    assert_eq!(
        s.refused_counts().await,
        [(link.0, "more_than_two_decimals".to_owned(), 1)]
    );
}

#[tokio::test]
async fn a_removed_connection_shows_when_it_was_removed_and_its_closed_accounts() {
    let s = setup();
    let link = add_connection(&s.path, "item-1", "sentinel-access-token");
    let account = add_account(&s.path, link, "checking");
    s.database
        .remove_gone_connection(link, later(3))
        .await
        .unwrap()
        .unwrap();
    let removed = s.account(account).await;
    assert_eq!(removed["closed"], true);
    assert_eq!(removed["connection"]["removed_at"], later(3).to_string());
    assert_eq!(
        removed["connection"]["initial_import_running"], false,
        "a removed connection is no longer polled"
    );
}

#[tokio::test]
async fn status_gives_the_last_backup_and_the_last_backup_failure() {
    let s = setup();
    assert_eq!(
        s.status(SyncStatusRequest::default()).await.backups,
        BackupState {
            last_backup_at: None,
            last_failure: None,
        }
    );
    let backups = s.dir.path().join("backups");
    backup(
        &s.database,
        Caller::Owner,
        BackupRequest {},
        &backups,
        now(),
    )
    .await
    .unwrap();
    let unreachable = s.dir.path().join("Volumes/backup-disk/bagang");
    backup(
        &s.database,
        Caller::Owner,
        BackupRequest {},
        &unreachable,
        later(1),
    )
    .await
    .unwrap_err();
    assert_eq!(
        s.status(SyncStatusRequest::default()).await.backups,
        BackupState {
            last_backup_at: Some(now()),
            last_failure: Some(BackupFailure {
                at: later(1),
                reason: format!(
                    "the backups folder {} cannot be reached",
                    unreachable.display()
                ),
            }),
        }
    );
}

#[tokio::test]
async fn status_carries_no_bank_text() {
    let s = setup();
    let link = add_connection(&s.path, "item-1", "sentinel-access-token");
    add_account(&s.path, link, "checking");
    let sentinel = Transaction {
        transaction_id: "t1".to_owned(),
        account_id: "checking".to_owned(),
        amount: Cents::new(1250),
        date: "2026-03-01".parse().unwrap(),
        authorized_date: None,
        description: BankText::new("ZEBRA-MERCHANT-SENTINEL".to_owned()),
        pending: false,
        pending_transaction_id: None,
    };
    s.sync(link, vec![sentinel], History::Complete, later(1))
        .await;
    let answer = serde_json::to_string(&s.status(SyncStatusRequest::default()).await).unwrap();
    assert!(!answer.contains("ZEBRA"), "{answer}");
    assert!(!answer.contains("bank_text"), "{answer}");
    assert!(!answer.contains("sentinel-access-token"), "{answer}");
}

#[tokio::test]
async fn a_sorter_key_is_refused_and_a_read_only_key_a_full_key_and_the_owner_read_the_same_answer()
{
    let s = setup();
    s.create("Credit union checking").await;
    let refused = accounts_and_sync_status(
        &s.database,
        agent(KeyKind::Sorter),
        SyncStatusRequest::default(),
        true,
        now(),
    )
    .await;
    assert!(matches!(refused, Err(OpError::NotAllowed)), "{refused:?}");
    let owner = accounts_and_sync_status(
        &s.database,
        Caller::Owner,
        SyncStatusRequest::default(),
        true,
        now(),
    )
    .await
    .unwrap();
    assert_eq!(owner.total, 1);
    for kind in [KeyKind::ReadOnly, KeyKind::Full] {
        let answer = accounts_and_sync_status(
            &s.database,
            agent(kind),
            SyncStatusRequest::default(),
            true,
            now(),
        )
        .await
        .unwrap();
        assert_eq!(answer, owner);
    }
}

#[test]
fn the_request_takes_only_a_cursor() {
    let request: SyncStatusRequest = serde_json::from_str(r#"{"cursor": 4}"#).unwrap();
    assert_eq!(request.cursor, Some(AccountId(4)));
    assert!(serde_json::from_str::<SyncStatusRequest>("{}").is_ok());
    assert!(serde_json::from_str::<SyncStatusRequest>(r#"{"extra": 1}"#).is_err());
}

#[tokio::test]
async fn a_consent_ending_within_14_days_warns_and_a_later_or_missing_one_does_not() {
    let s = setup();
    let link = add_connection(&s.path, "item-1", "sentinel-access-token");
    let account = add_account(&s.path, link, "checking");
    let unset = s.account(account).await;
    assert_eq!(
        unset["connection"]["consent_expires_at"],
        serde_json::Value::Null
    );
    assert_eq!(
        unset["connection"]["consent_warning"],
        serde_json::Value::Null
    );
    let ended = "the bank's consent has ended: sign in again with the repair command".to_owned();
    let to_end = |ends: jiff::Timestamp| {
        format!("the bank's consent ends {ends}: sign in again with the repair command before then")
    };
    for (hours, warning) in [
        (24 * 15, None),
        (24 * 14, Some(to_end(later(24 * 14)))),
        (1, Some(to_end(later(1)))),
        (0, Some(ended.clone())),
        (-1, Some(ended)),
    ] {
        s.database
            .record_consent_expiry(link, "item-1".to_owned(), Some(later(hours)))
            .await
            .unwrap()
            .unwrap();
        let connection = s.account(account).await["connection"].clone();
        assert!(connection["consent_expires_at"].is_string(), "{hours}");
        assert_eq!(
            connection["consent_warning"],
            serde_json::json!(warning),
            "{hours}"
        );
    }
    s.database
        .record_consent_expiry(link, "item-1".to_owned(), None)
        .await
        .unwrap()
        .unwrap();
    let cleared = s.account(account).await;
    assert_eq!(
        cleared["connection"]["consent_expires_at"],
        serde_json::Value::Null
    );
    assert_eq!(
        cleared["connection"]["consent_warning"],
        serde_json::Value::Null
    );
}

#[tokio::test]
async fn a_removed_connection_gives_no_consent_warning() {
    let s = setup();
    let link = add_connection(&s.path, "item-1", "sentinel-access-token");
    let account = add_account(&s.path, link, "checking");
    s.database
        .record_consent_expiry(link, "item-1".to_owned(), Some(later(1)))
        .await
        .unwrap()
        .unwrap();
    s.database
        .remove_gone_connection(link, later(2))
        .await
        .unwrap()
        .unwrap();
    let removed = s.account(account).await;
    assert_eq!(
        removed["connection"]["consent_warning"],
        serde_json::Value::Null
    );
}

/// A purchase refused because its account is not one of the connection's accounts is counted like any other open refusal (ADR-0023 decision 36, ADR-0025 decision 27). The refusals are written straight into the database, so this does not depend on when a sync refuses for that reason.
#[tokio::test]
async fn an_open_refusal_for_an_unknown_account_is_counted_with_its_reason() {
    let s = setup();
    let link = add_connection(&s.path, "item-1", "sentinel-access-token");
    let conn = rusqlite::Connection::open(&s.path).unwrap();
    conn.execute(
        "INSERT INTO batches (created_at, actor, operation) VALUES (1, 'engine', 'provider_sync')",
        [],
    )
    .unwrap();
    let batch = conn.last_insert_rowid();
    for identifier in ["t-1", "t-2"] {
        conn.execute(
            "INSERT INTO refused_transactions (provider_connection_id, source_identifier, provider_account, amount_text,
                     posted_date, reason, refused_batch_id)
             VALUES (?1, ?2, 'savings', '12.34', '2026-12-01', 'unknown_account', ?3)",
            rusqlite::params![link.0, identifier, batch],
        )
        .unwrap();
    }
    assert_eq!(
        s.refused_counts().await,
        [(link.0, "unknown_account".to_owned(), 2)]
    );
}

/// A posted purchase of the provider account `account` with the posted date `date`.
fn dated(id: &str, account: &str, date: &str) -> Transaction {
    Transaction {
        transaction_id: id.to_owned(),
        account_id: account.to_owned(),
        amount: Cents::new(1_000),
        date: date.parse().unwrap(),
        authorized_date: None,
        description: BankText::new("SENTINEL BANK TEXT".to_owned()),
        pending: false,
        pending_transaction_id: None,
    }
}

#[tokio::test]
async fn each_account_shows_its_newest_counted_posted_date() {
    let s = setup();
    let link = add_connection(&s.path, "item-1", "sentinel-access-token");
    let checking = add_account(&s.path, link, "checking");
    let savings = add_account(&s.path, link, "savings");
    let added = vec![
        dated("tx-1", "checking", "2026-03-09"),
        dated("tx-2", "checking", "2026-02-11"),
        dated("tx-3", "savings", "2026-01-20"),
    ];
    s.update(link, added, &[], Vec::new()).await;

    assert_eq!(
        s.account(checking).await["latest_posted_date"],
        "2026-03-09"
    );
    assert_eq!(s.account(savings).await["latest_posted_date"], "2026-01-20");
}

#[tokio::test]
async fn a_pending_a_withdrawn_and_no_transaction_set_no_latest_date() {
    let s = setup();
    let link = add_connection(&s.path, "item-1", "sentinel-access-token");
    let checking = add_account(&s.path, link, "checking");
    let savings = add_account(&s.path, link, "savings");
    let pending = Transaction {
        pending: true,
        ..dated("tx-pending", "checking", "2026-03-20")
    };
    let added = vec![
        dated("tx-kept", "checking", "2026-03-01"),
        dated("tx-withdrawn", "checking", "2026-03-15"),
        pending,
    ];
    s.update(link, added, &[], Vec::new()).await;
    s.update(link, Vec::new(), &["tx-withdrawn"], Vec::new())
        .await;

    assert_eq!(
        s.account(checking).await["latest_posted_date"],
        "2026-03-01"
    );
    assert_eq!(
        s.account(savings).await["latest_posted_date"],
        serde_json::Value::Null
    );
}

#[tokio::test]
async fn a_duplicate_sets_no_latest_date() {
    let s = setup();
    let link = add_connection(&s.path, "item-1", "sentinel-access-token");
    let checking = add_account(&s.path, link, "checking");
    let added = vec![
        dated("tx-kept", "checking", "2026-03-01"),
        dated("tx-duplicate", "checking", "2026-03-15"),
    ];
    s.update(link, added, &[], Vec::new()).await;
    let marked = rusqlite::Connection::open(&s.path)
        .unwrap()
        .execute(
            "UPDATE transactions SET duplicate_of_id = (SELECT id FROM transactions WHERE posted_date = '2026-03-01')
             WHERE posted_date = '2026-03-15'",
            [],
        )
        .unwrap();
    assert_eq!(marked, 1);

    assert_eq!(
        s.account(checking).await["latest_posted_date"],
        "2026-03-01"
    );
}

#[tokio::test]
async fn an_excluded_file_import_sets_no_latest_date() {
    let s = setup();
    let savings = s.create("Credit union savings").await;
    s.import(savings, "march.ofx", "20260301").await;
    let wrong = s.import(savings, "april.ofx", "20260415").await;
    assert_eq!(s.account(savings).await["latest_posted_date"], "2026-04-15");

    exclude_import(
        &s.database,
        Caller::Owner,
        ExcludeImportRequest { import: wrong },
        now(),
    )
    .await
    .unwrap();

    assert_eq!(s.account(savings).await["latest_posted_date"], "2026-03-01");
}
