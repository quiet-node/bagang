use super::{OverviewRequest, overview};
use crate::bank_text::BankText;
use crate::money::Cents;
use crate::ops::{Agent, Caller, OpError, PAGE, SyncStatusRequest, accounts_and_sync_status};
use crate::plaid::{Changes, History, PlaidError, Refusal, Refused, Removed, Skipped, Transaction};
use crate::secret::Secret;
use crate::storage::testing::{
    CONNECTED_AT, add_account, add_connection, add_spending_category, add_transaction, classify,
    connection,
};
use crate::storage::{
    self, AccountId, CategoryId, CategorySpending, ConnectionId, DATABASE_FILE, Database, KeyId,
    KeyKind, Line, NewSignIn, Opened, RepairEnd, SignInKind,
};
use std::path::PathBuf;

fn agent(kind: KeyKind) -> Caller {
    Caller::Agent(Agent {
        id: KeyId(1),
        name: "agent".to_owned(),
        kind,
    })
}

struct Setup {
    _dir: tempfile::TempDir,
    path: PathBuf,
    database: Database,
    /// The connection of the item `item-1`, whose history is not complete.
    bank: ConnectionId,
    account: AccountId,
}

fn setup() -> Setup {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(DATABASE_FILE);
    let Opened::Ready(database) = storage::open(&path).unwrap() else {
        panic!("a new database is never newer");
    };
    let bank = add_connection(&path, "item-1", "sentinel-access-token");
    let account = add_account(&path, bank, "checking");
    Setup {
        _dir: dir,
        path,
        database,
        bank,
        account,
    }
}

fn at(hours: i64) -> jiff::Timestamp {
    jiff::Timestamp::from_millisecond(CONNECTED_AT).unwrap()
        + jiff::SignedDuration::from_hours(hours)
}

/// A posted purchase of `cents` on 2026-03-02 in the account `checking`.
fn purchase(id: &str, cents: i64) -> Transaction {
    Transaction {
        transaction_id: id.to_owned(),
        account_id: "checking".to_owned(),
        amount: Cents::new(cents),
        date: "2026-03-02".parse().unwrap(),
        authorized_date: None,
        description: BankText::new("SENTINEL BANK TEXT".to_owned()),
        pending: false,
        pending_transaction_id: None,
    }
}

/// The notice for a load that still runs.
fn running(bank: ConnectionId) -> serde_json::Value {
    serde_json::json!({
        "connection": bank.0,
        "last_sync_failed": false,
        "warning": "This bank is still sending its history, so the totals can still be too low or too high. Say so when you give them.",
    })
}

/// The notice for a load whose last sync failed.
fn failed(bank: ConnectionId) -> serde_json::Value {
    serde_json::json!({
        "connection": bank.0,
        "last_sync_failed": true,
        "warning": "This bank has not sent its whole history and its last sync failed, so the totals can be too low or too high until a sync succeeds and the history is complete. Say so when you give them. Accounts and sync status shows the error.",
    })
}

const NO_KEYS: &str = "No Plaid keys are stored, so this bank is not read and the totals can be too low. Say so when you give them. The owner stores the keys with bagang bank keys.";
const SIGN_IN: &str = "This bank needs the owner to sign in again, so it is tried only every 4 hours and the totals can be too low. Say so when you give them. The owner signs in again with bagang bank repair and the number of the connection.";
const OLD: &str = "This bank has had no successful sync in the last 24 hours, so the totals can be too low. Say so when you give them. Accounts and sync status shows any error.";
const NOT_REACHED: &str = "Plaid has reported no successful update from this bank in the last 48 hours, so the totals can be too low even when the syncs with Plaid succeed. Say so when you give them.";
const LOADING_NO_KEYS: &str = "No Plaid keys are stored, so this bank is not read and the totals can be too low or too high. Say so when you give them. The owner stores the keys with bagang bank keys.";
const LOADING_SIGN_IN: &str = "This bank needs the owner to sign in again, so it is tried only every 4 hours and the totals can be too low or too high. Say so when you give them. The owner signs in again with bagang bank repair and the number of the connection.";
const LOADING_OLD: &str = "This bank has had no successful sync in the last 24 hours, so the totals can be too low or too high. Say so when you give them. Accounts and sync status shows any error.";
const STOPPED: [&str; 7] = [
    NO_KEYS,
    SIGN_IN,
    OLD,
    NOT_REACHED,
    LOADING_NO_KEYS,
    LOADING_SIGN_IN,
    LOADING_OLD,
];

/// The notice for a bank that has its whole history, last synced at `last_ok_at`, and is not read as planned.
fn stopped(bank: ConnectionId, last_ok_at: jiff::Timestamp, warning: &str) -> serde_json::Value {
    serde_json::json!({
        "connection": bank.0,
        "last_ok_at": last_ok_at.to_string(),
        "warning": warning,
    })
}

/// The notice for a bank that is still loading and is not read.
fn stuck(bank: ConnectionId, last_sync_failed: bool, warning: &str) -> serde_json::Value {
    serde_json::json!({
        "connection": bank.0,
        "last_sync_failed": last_sync_failed,
        "warning": warning,
    })
}

/// The entry for `count` open refusals of `bank` for `reason`.
fn refused_entry(bank: ConnectionId, reason: &str, count: u64) -> serde_json::Value {
    serde_json::json!({
        "connection": bank.0,
        "reason": reason,
        "count": count,
        "warning": "Bagang could not take in a copy of these transactions that the bank sent. Each can be missing from the totals or counted with an earlier amount and date, so totals can be lower or higher than the bank reports. One leaves this list only when the bank later sends a copy that Bagang can take in, or removes the transaction.",
    })
}

/// A refusal of the transaction `id` in the account `checking`.
fn refusal(id: &str, reason: Refused) -> Refusal {
    Refusal {
        transaction_id: Some(id.to_owned()),
        account_id: Some("checking".to_owned()),
        amount_text: Some("12.345".to_owned()),
        date: Some("2026-03-02".parse().unwrap()),
        reason,
    }
}

fn march(cursor: Option<CategoryId>) -> OverviewRequest {
    OverviewRequest {
        from: "2026-03-01".parse().unwrap(),
        to: "2026-03-31".parse().unwrap(),
        cursor,
    }
}

fn line(total: i64, count: u64) -> Line {
    Line {
        total: Cents::new(total),
        count,
    }
}

impl Setup {
    /// Stores a counted transaction of 12.34 in `category`, or with none, posted on `date`.
    fn spend(&self, date: &str, category: Option<i64>) {
        let id = add_transaction(
            &self.path,
            self.account,
            date,
            "SENTINEL BANK TEXT",
            "posted",
        );
        if let Some(category) = category {
            classify(&self.path, id, category);
        }
    }

    /// Applies one successful sync of `bank`, stored for the item `item`, that adds `added` and reports `history`.
    async fn sync(
        &self,
        bank: ConnectionId,
        item: &str,
        added: Vec<Transaction>,
        history: History,
    ) {
        self.sync_at(bank, item, added, history, at(1)).await;
    }

    /// [`Self::sync`] at the time `now`.
    async fn sync_at(
        &self,
        bank: ConnectionId,
        item: &str,
        added: Vec<Transaction>,
        history: History,
        now: jiff::Timestamp,
    ) {
        let changes = Changes {
            added,
            modified: Vec::new(),
            removed: Vec::new(),
            skipped: Skipped::default(),
            refused: Vec::new(),
            cursor: String::new(),
            history,
        };
        self.apply(bank, item, changes, now).await;
    }

    /// Applies one successful sync of `bank`, stored for the item `item`, that completes its history, adds `added`, removes the identifiers `removed`, and refuses `refused`.
    async fn sync_refusing(
        &self,
        bank: ConnectionId,
        item: &str,
        added: Vec<Transaction>,
        removed: &[&str],
        refused: Vec<Refusal>,
    ) {
        let changes = Changes {
            added,
            modified: Vec::new(),
            removed: removed
                .iter()
                .map(|id| Removed {
                    transaction_id: (*id).to_owned(),
                })
                .collect(),
            skipped: Skipped::default(),
            refused,
            cursor: String::new(),
            history: History::Complete,
        };
        self.apply(bank, item, changes, at(1)).await;
    }

    /// Applies `changes` to `bank`, stored for the item `item`, at the time `now`, with a cursor that moves on from the stored one.
    async fn apply(
        &self,
        bank: ConnectionId,
        item: &str,
        mut changes: Changes,
        now: jiff::Timestamp,
    ) {
        let from = connection(&self.path, bank).cursor;
        changes.cursor = format!("{from}+");
        self.database
            .apply_changes(bank, item.to_owned(), from, changes, now)
            .await
            .unwrap()
            .unwrap();
    }

    /// Records a failed sync of `bank`.
    async fn fail(&self, bank: ConnectionId) {
        self.database
            .record_sync_error(bank, "SENTINEL SYNC ERROR".to_owned(), at(2))
            .await
            .unwrap()
            .unwrap();
    }

    /// Records that Plaid last reached `bank`, stored for the item `item`, at `time`.
    async fn reached(&self, bank: ConnectionId, item: &str, time: jiff::Timestamp) {
        self.database
            .record_provider_reached(bank, item.to_owned(), time)
            .await
            .unwrap()
            .unwrap();
    }

    /// Records that `bank` needs a new sign-in.
    async fn need_sign_in(&self, bank: ConnectionId) {
        self.database
            .record_repair_needed(bank, PlaidError::LoginRequired.to_string(), at(2))
            .await
            .unwrap()
            .unwrap();
    }

    /// Repairs `bank` with a finished sign-in.
    async fn sign_in_again(&self, bank: ConnectionId) {
        let repair = NewSignIn {
            kind: SignInKind::Repair(bank),
            link_token: Secret::new("sentinel-link-token".to_owned()),
            url: Secret::new("https://example.test/sign-in".to_owned()),
            expires_at: at(3),
            now: at(2),
        };
        let (session, _) = self.database.start_sign_in(repair).await.unwrap().unwrap();
        let ended = self
            .database
            .finish_repair(session.id, at(2))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(ended, RepairEnd::Finished);
    }

    /// The overview's two notices at the time `now`, `still_loading` first, after a check that sync status gives each connection of an account the same reason.
    async fn notices(&self, keys_stored: bool, now: jiff::Timestamp) -> [serde_json::Value; 2] {
        let read = overview(
            &self.database,
            agent(KeyKind::ReadOnly),
            march(None),
            keys_stored,
            now,
        )
        .await
        .unwrap();
        let read = serde_json::to_value(&read).unwrap();
        assert!(!read.to_string().contains("SENTINEL"), "{read}");
        let status = accounts_and_sync_status(
            &self.database,
            agent(KeyKind::ReadOnly),
            SyncStatusRequest::default(),
            keys_stored,
            now,
        )
        .await
        .unwrap();
        let status = serde_json::to_value(&status).unwrap();
        let notices = [read["still_loading"].clone(), read["not_updating"].clone()];
        for account in status["accounts"].as_array().unwrap() {
            let connection = &account["connection"];
            let named = notices
                .iter()
                .flat_map(|notice| notice.as_array().unwrap())
                .filter(|named| named["connection"] == connection["id"])
                .map(|named| &named["warning"])
                .find(|warning| STOPPED.iter().any(|stopped| **warning == **stopped));
            assert_eq!(
                named.unwrap_or(&serde_json::Value::Null),
                &connection["not_updating_warning"],
                "{status}"
            );
        }
        notices
    }

    /// The page of the overview of March 2026 that starts at `cursor`, read at `now`.
    async fn page_at(&self, cursor: Option<CategoryId>, now: jiff::Timestamp) -> serde_json::Value {
        let page = overview(
            &self.database,
            agent(KeyKind::ReadOnly),
            march(cursor),
            true,
            now,
        )
        .await
        .unwrap();
        serde_json::to_value(&page).unwrap()
    }

    async fn remove(&self, bank: ConnectionId) {
        self.database
            .remove_gone_connection(bank, at(3))
            .await
            .unwrap()
            .unwrap();
    }

    /// The overview of March 2026 as an agent receives it.
    async fn march(&self) -> serde_json::Value {
        self.read(march(None)).await
    }

    /// The answer to `request` as an agent receives it, after a check that sync status lists the same refused transactions, but for those not in US dollars: of these the overview counts by date, and never more than sync status does.
    async fn read(&self, request: OverviewRequest) -> serde_json::Value {
        let read = overview(
            &self.database,
            agent(KeyKind::ReadOnly),
            request,
            true,
            at(4),
        )
        .await
        .unwrap();
        let read = serde_json::to_value(&read).unwrap();
        let status = accounts_and_sync_status(
            &self.database,
            agent(KeyKind::ReadOnly),
            SyncStatusRequest::default(),
            true,
            at(4),
        )
        .await
        .unwrap();
        let status = serde_json::to_value(&status).unwrap();
        let split = |answer: &serde_json::Value| -> (Vec<_>, Vec<_>) {
            let refused = answer["refused"].as_array().unwrap().iter().cloned();
            refused.partition(|count| count["reason"] == "not_usd")
        };
        let (foreign, others) = split(&read);
        let (all_foreign, all_others) = split(&status);
        assert_eq!(others, all_others);
        for mut listed in foreign {
            let all = all_foreign
                .iter()
                .find(|all| all["connection"] == listed["connection"])
                .unwrap();
            assert!(listed["count"].as_u64() <= all["count"].as_u64());
            listed["count"] = all["count"].clone();
            assert_eq!(&listed, all);
        }
        read
    }

    /// The overview's notice, after a check that sync status names the same connections as still importing, and as failed those that show an error.
    async fn still_loading(&self) -> serde_json::Value {
        let notice = self.march().await["still_loading"].clone();
        let status = accounts_and_sync_status(
            &self.database,
            agent(KeyKind::ReadOnly),
            SyncStatusRequest::default(),
            true,
            at(4),
        )
        .await
        .unwrap();
        let status = serde_json::to_value(&status).unwrap();
        let importing: Vec<serde_json::Value> = status["accounts"]
            .as_array()
            .unwrap()
            .iter()
            .map(|account| &account["connection"])
            .filter(|connection| connection["initial_import_running"] == true)
            .map(|connection| serde_json::json!([connection["id"], !connection["error"].is_null()]))
            .collect();
        let noticed: Vec<serde_json::Value> = notice
            .as_array()
            .unwrap_or_else(|| panic!("no notice field: {notice}"))
            .iter()
            .map(|bank| serde_json::json!([bank["connection"], bank["last_sync_failed"]]))
            .collect();
        assert_eq!(noticed, importing);
        notice
    }
}

#[tokio::test]
async fn a_read_only_or_full_key_reads_the_overview_and_a_sorter_key_or_the_owner_is_refused() {
    let setup = setup();
    setup.spend("2026-03-02", Some(1));
    setup
        .sync_refusing(
            setup.bank,
            "item-1",
            Vec::new(),
            &[],
            vec![refusal("r-1", Refused::Unreadable)],
        )
        .await;
    for kind in [KeyKind::ReadOnly, KeyKind::Full] {
        let read = overview(&setup.database, agent(kind), march(None), true, at(4))
            .await
            .unwrap();
        assert_eq!(read.spending.len(), 1, "{kind:?}");
        let json = serde_json::to_value(&read).unwrap();
        assert_eq!(json["refused"][0]["count"], 1, "{kind:?}");
    }
    for caller in [agent(KeyKind::Sorter), Caller::Owner] {
        assert!(matches!(
            overview(&setup.database, caller, march(None), true, at(4)).await,
            Err(OpError::NotAllowed)
        ));
    }
}

#[tokio::test]
async fn the_answer_holds_every_line_and_no_bank_text() {
    let setup = setup();
    setup.spend("2026-03-02", Some(1));
    setup.spend("2026-03-03", Some(17));
    setup.spend("2026-03-04", Some(20));
    setup.spend("2026-03-05", None);
    add_transaction(
        &setup.path,
        setup.account,
        "2026-03-06",
        "SENTINEL BANK TEXT",
        "pending",
    );
    let read = overview(
        &setup.database,
        agent(KeyKind::ReadOnly),
        march(None),
        true,
        at(4),
    )
    .await
    .unwrap();
    let json = serde_json::to_value(&read).unwrap();
    assert_eq!(
        json,
        serde_json::json!({
            "spending": [{"category": 1, "name": "Groceries", "total": 1234}],
            "cursor": null,
            "total": 1,
            "income": 1234,
            "transfers": {"total": 1234, "count": 1},
            "pending": {"total": 1234, "count": 1},
            "uncategorized": {"total": 1234, "count": 1},
            "still_loading": [running(setup.bank)],
            "not_updating": [],
            "refused": [],
        })
    );
    assert!(!json.to_string().contains("SENTINEL"));
}

#[tokio::test]
async fn spending_is_listed_50_categories_a_page_with_a_cursor_and_the_same_lines_on_each_page() {
    let setup = setup();
    let mut made = Vec::new();
    for at in 0..PAGE + 10 {
        let category = add_spending_category(&setup.path, &format!("Category {at}"));
        setup.spend("2026-03-10", Some(category));
        made.push(category);
    }
    setup.spend("2026-03-11", None);
    let first = overview(
        &setup.database,
        agent(KeyKind::Full),
        march(None),
        true,
        at(4),
    )
    .await
    .unwrap();
    assert_eq!(first.spending.len(), PAGE);
    assert_eq!(first.total, (PAGE + 10) as u64);
    assert_eq!(first.cursor, Some(CategoryId(made[PAGE])));
    let second = overview(
        &setup.database,
        agent(KeyKind::Full),
        march(first.cursor),
        true,
        at(4),
    )
    .await
    .unwrap();
    let ids: Vec<i64> = first
        .spending
        .iter()
        .chain(&second.spending)
        .map(|line| line.category.0)
        .collect();
    assert_eq!(ids, made);
    assert_eq!(
        serde_json::to_value(&second).unwrap(),
        serde_json::json!({
            "spending": second.spending,
            "cursor": null,
            "total": PAGE + 10,
            "income": 0,
            "transfers": line(0, 0),
            "pending": line(0, 0),
            "uncategorized": line(1234, 1),
            "still_loading": first.still_loading,
            "not_updating": [],
            "refused": [],
        })
    );
    assert_eq!(
        second.spending[0],
        CategorySpending {
            category: CategoryId(made[PAGE]),
            name: format!("Category {PAGE}"),
            total: Cents::new(1234),
        }
    );
}

#[tokio::test]
async fn the_notice_stands_from_the_connect_until_the_sync_that_completes_the_history() {
    let setup = setup();
    assert_eq!(
        setup.still_loading().await,
        serde_json::json!([running(setup.bank)]),
        "before the first sync"
    );
    setup
        .sync(
            setup.bank,
            "item-1",
            vec![purchase("t-1", 1100)],
            History::Loading,
        )
        .await;
    let partial = setup.march().await;
    assert_eq!(
        partial["uncategorized"],
        serde_json::json!({"total": 1100, "count": 1})
    );
    assert_eq!(
        setup.still_loading().await,
        serde_json::json!([running(setup.bank)]),
        "after a sync that leaves the history incomplete"
    );
    setup
        .sync(
            setup.bank,
            "item-1",
            vec![purchase("t-2", 600)],
            History::Complete,
        )
        .await;
    let complete = setup.march().await;
    assert_eq!(
        complete["uncategorized"],
        serde_json::json!({"total": 1700, "count": 2})
    );
    assert_eq!(setup.still_loading().await, serde_json::json!([]));
}

#[tokio::test]
async fn a_connection_that_has_no_account_yet_is_in_the_notice() {
    let setup = setup();
    let new = add_connection(&setup.path, "item-2", "sentinel-access-token-2");
    assert_eq!(
        setup.march().await["still_loading"],
        serde_json::json!([running(setup.bank), running(new)])
    );
}

#[tokio::test]
async fn a_load_whose_last_sync_failed_is_told_apart_until_a_sync_succeeds() {
    let setup = setup();
    setup.fail(setup.bank).await;
    assert_eq!(
        setup.still_loading().await,
        serde_json::json!([failed(setup.bank)]),
        "the first sync failed"
    );
    assert!(!setup.march().await.to_string().contains("SENTINEL"));
    setup
        .sync(setup.bank, "item-1", Vec::new(), History::Loading)
        .await;
    assert_eq!(
        setup.still_loading().await,
        serde_json::json!([running(setup.bank)])
    );
    setup.fail(setup.bank).await;
    assert_eq!(
        setup.still_loading().await,
        serde_json::json!([failed(setup.bank)]),
        "a later sync failed"
    );
    setup
        .sync(setup.bank, "item-1", Vec::new(), History::Complete)
        .await;
    assert_eq!(setup.still_loading().await, serde_json::json!([]));
}

#[tokio::test]
async fn both_notices_of_an_incomplete_history_say_the_totals_can_be_too_low_or_too_high() {
    let setup = setup();
    let running = setup.still_loading().await;
    setup.fail(setup.bank).await;
    let failed = setup.still_loading().await;

    for notice in [running, failed] {
        let warning = notice[0]["warning"].as_str().unwrap();
        assert!(warning.contains("too low or too high"), "{warning}");
    }
}

#[tokio::test]
async fn a_stopped_load_says_the_totals_can_be_too_low_or_too_high() {
    let setup = setup();
    let [old, _] = setup.notices(true, at(25)).await;
    setup.need_sign_in(setup.bank).await;
    let [sign_in, _] = setup.notices(true, at(26)).await;
    let [no_keys, _] = setup.notices(false, at(26)).await;

    for notice in [old, sign_in, no_keys] {
        let warning = notice[0]["warning"].as_str().unwrap();
        assert!(warning.contains("too low or too high"), "{warning}");
    }
}

#[tokio::test]
async fn a_load_stopped_by_an_expired_sign_in_runs_again_after_the_repair() {
    let setup = setup();
    setup.need_sign_in(setup.bank).await;
    assert_eq!(
        setup.still_loading().await,
        serde_json::json!([stuck(setup.bank, true, LOADING_SIGN_IN)])
    );
    setup.sign_in_again(setup.bank).await;
    assert_eq!(
        setup.still_loading().await,
        serde_json::json!([running(setup.bank)])
    );
}

#[tokio::test]
async fn a_failed_sync_after_the_history_is_complete_gives_no_notice() {
    let setup = setup();
    setup
        .sync(setup.bank, "item-1", Vec::new(), History::Complete)
        .await;
    setup.fail(setup.bank).await;
    assert_eq!(setup.still_loading().await, serde_json::json!([]));
}

#[tokio::test]
async fn a_removed_connection_gives_no_notice_whether_its_load_ran_or_failed() {
    let setup = setup();
    let second = add_connection(&setup.path, "item-2", "sentinel-access-token-2");
    add_account(&setup.path, second, "savings");
    setup.fail(second).await;
    assert_eq!(
        setup.still_loading().await,
        serde_json::json!([running(setup.bank), failed(second)])
    );
    setup.remove(setup.bank).await;
    assert_eq!(
        setup.still_loading().await,
        serde_json::json!([failed(second)])
    );
    setup.remove(second).await;
    assert_eq!(setup.still_loading().await, serde_json::json!([]));
}

#[tokio::test]
async fn of_two_banks_only_the_one_still_loading_is_named() {
    let setup = setup();
    let second = add_connection(&setup.path, "item-2", "sentinel-access-token-2");
    add_account(&setup.path, second, "savings");
    setup
        .sync(setup.bank, "item-1", Vec::new(), History::Complete)
        .await;
    assert_eq!(
        setup.still_loading().await,
        serde_json::json!([running(second)])
    );
}

#[tokio::test]
async fn every_page_of_a_long_overview_carries_the_notice() {
    let setup = setup();
    for number in 0..=PAGE {
        let category = add_spending_category(&setup.path, &format!("Category {number}"));
        setup.spend("2026-03-10", Some(category));
    }
    let first = setup.march().await;
    let cursor = first["cursor"].as_i64().map(CategoryId);
    assert!(cursor.is_some(), "{first}");
    let second = overview(
        &setup.database,
        agent(KeyKind::ReadOnly),
        march(cursor),
        true,
        at(4),
    )
    .await
    .unwrap();
    let second = serde_json::to_value(&second).unwrap();
    assert_eq!(second["spending"].as_array().unwrap().len(), 1);
    for page in [first, second] {
        assert_eq!(
            page["still_loading"],
            serde_json::json!([running(setup.bank)])
        );
    }
}

#[test]
fn a_request_names_both_days_of_the_period_as_yyyy_mm_dd() {
    let read = |value: serde_json::Value| serde_json::from_value::<OverviewRequest>(value);
    let request = read(serde_json::json!({"from": "2026-03-01", "to": "2026-03-31"})).unwrap();
    assert_eq!(
        (request.from, request.to, request.cursor),
        (
            "2026-03-01".parse().unwrap(),
            "2026-03-31".parse().unwrap(),
            None
        )
    );
    for refused in [
        serde_json::json!({"from": "2026-03-01"}),
        serde_json::json!({"to": "2026-03-31"}),
        serde_json::json!({"from": "20260301", "to": "2026-03-31"}),
        serde_json::json!({"from": "2026-03-01", "to": "2026-03-31T00:00:00"}),
        serde_json::json!({"from": "2026-03-01", "to": "2026-03-31", "account": 1}),
    ] {
        assert!(read(refused.clone()).is_err(), "{refused}");
    }
}

#[tokio::test]
async fn a_bank_is_named_once_its_last_successful_sync_is_more_than_24_hours_old() {
    let setup = setup();
    setup
        .sync(setup.bank, "item-1", Vec::new(), History::Complete)
        .await;
    let none = serde_json::json!([]);
    for hours in [23, 24] {
        assert_eq!(
            setup.notices(true, at(1 + hours)).await,
            [none.clone(), none.clone()],
            "{hours} hours after the sync"
        );
    }
    // No error is stored, as when the failure itself could not be stored.
    let old = serde_json::json!([stopped(setup.bank, at(1), OLD)]);
    assert_eq!(
        setup.notices(true, at(1 + 25)).await,
        [none.clone(), old.clone()]
    );
    setup.fail(setup.bank).await;
    assert_eq!(
        setup.notices(true, at(1 + 23)).await,
        [none.clone(), none.clone()],
        "a failure within 24 hours of a successful sync"
    );
    assert_eq!(setup.notices(true, at(1 + 25)).await, [none.clone(), old]);
    setup
        .sync_at(setup.bank, "item-1", Vec::new(), History::Complete, at(26))
        .await;
    assert_eq!(setup.notices(true, at(27)).await, [none.clone(), none]);
}

#[tokio::test]
async fn a_bank_last_synced_more_than_24_hours_ahead_of_the_clock_is_named() {
    let setup = setup();
    setup
        .sync(setup.bank, "item-1", Vec::new(), History::Complete)
        .await;
    let none = serde_json::json!([]);
    assert_eq!(
        setup.notices(true, at(1 - 23)).await,
        [none.clone(), none.clone()]
    );
    assert_eq!(
        setup.notices(true, at(1 - 25)).await,
        [none, serde_json::json!([stopped(setup.bank, at(1), OLD)])]
    );
}

#[tokio::test]
async fn a_bank_that_needs_a_new_sign_in_is_named_at_once_until_the_repair() {
    let setup = setup();
    setup
        .sync(setup.bank, "item-1", Vec::new(), History::Complete)
        .await;
    setup.need_sign_in(setup.bank).await;
    let none = serde_json::json!([]);
    let sign_in = serde_json::json!([stopped(setup.bank, at(1), SIGN_IN)]);
    for hours in [2, 50] {
        assert_eq!(
            setup.notices(true, at(hours)).await,
            [none.clone(), sign_in.clone()],
            "at hour {hours}"
        );
    }
    setup.sign_in_again(setup.bank).await;
    assert_eq!(setup.notices(true, at(4)).await, [none.clone(), none]);
}

#[tokio::test]
async fn while_no_keys_are_stored_every_live_bank_is_named_at_once() {
    let setup = setup();
    let second = add_connection(&setup.path, "item-2", "sentinel-access-token-2");
    add_account(&setup.path, second, "savings");
    let loading = add_connection(&setup.path, "item-3", "sentinel-access-token-3");
    add_account(&setup.path, loading, "card");
    for (bank, item) in [(setup.bank, "item-1"), (second, "item-2")] {
        setup.sync(bank, item, Vec::new(), History::Complete).await;
    }
    setup.need_sign_in(second).await;
    assert_eq!(
        setup.notices(false, at(1)).await,
        [
            serde_json::json!([stuck(loading, false, LOADING_NO_KEYS)]),
            serde_json::json!([
                stopped(setup.bank, at(1), NO_KEYS),
                stopped(second, at(1), NO_KEYS)
            ]),
        ]
    );
    assert_eq!(
        setup.notices(true, at(1)).await,
        [
            serde_json::json!([running(loading)]),
            serde_json::json!([stopped(second, at(1), SIGN_IN)]),
        ]
    );
}

#[tokio::test]
async fn a_removed_bank_is_never_named_as_not_updating() {
    let setup = setup();
    setup
        .sync(setup.bank, "item-1", Vec::new(), History::Complete)
        .await;
    setup.need_sign_in(setup.bank).await;
    setup.remove(setup.bank).await;
    let none = serde_json::json!([]);
    for keys_stored in [true, false] {
        assert_eq!(
            setup.notices(keys_stored, at(100)).await,
            [none.clone(), none.clone()],
            "keys stored: {keys_stored}"
        );
    }
}

#[tokio::test]
async fn of_two_banks_only_the_one_no_longer_read_is_named() {
    let setup = setup();
    let current = add_connection(&setup.path, "item-2", "sentinel-access-token-2");
    add_account(&setup.path, current, "savings");
    setup
        .sync(setup.bank, "item-1", Vec::new(), History::Complete)
        .await;
    setup
        .sync_at(current, "item-2", Vec::new(), History::Complete, at(25))
        .await;
    assert_eq!(
        setup.notices(true, at(26)).await,
        [
            serde_json::json!([]),
            serde_json::json!([stopped(setup.bank, at(1), OLD)])
        ]
    );
}

#[tokio::test]
async fn a_load_that_is_stuck_says_why_in_the_one_notice_it_has() {
    let setup = setup();
    let none = serde_json::json!([]);
    assert_eq!(
        setup.notices(true, at(24)).await,
        [serde_json::json!([running(setup.bank)]), none.clone()],
        "24 hours after the connect, before the first sync"
    );
    assert_eq!(
        setup.notices(true, at(25)).await,
        [
            serde_json::json!([stuck(setup.bank, false, LOADING_OLD)]),
            none.clone()
        ],
        "25 hours after the connect, before the first sync"
    );
    setup
        .sync(setup.bank, "item-1", Vec::new(), History::Loading)
        .await;
    assert_eq!(
        setup.notices(true, at(25)).await,
        [serde_json::json!([running(setup.bank)]), none.clone()],
        "24 hours after a sync"
    );
    setup.fail(setup.bank).await;
    assert_eq!(
        setup.notices(true, at(25)).await,
        [serde_json::json!([failed(setup.bank)]), none.clone()],
        "24 hours after a sync, and a failure since"
    );
    assert_eq!(
        setup.notices(true, at(26)).await,
        [
            serde_json::json!([stuck(setup.bank, true, LOADING_OLD)]),
            none.clone()
        ],
        "25 hours after a sync, and a failure since"
    );
    setup.need_sign_in(setup.bank).await;
    assert_eq!(
        setup.notices(true, at(26)).await,
        [
            serde_json::json!([stuck(setup.bank, true, LOADING_SIGN_IN)]),
            none.clone()
        ]
    );
    assert_eq!(
        setup.notices(false, at(26)).await,
        [
            serde_json::json!([stuck(setup.bank, true, LOADING_NO_KEYS)]),
            none
        ]
    );
}

#[tokio::test]
async fn every_page_names_the_bank_no_longer_read_and_the_totals_are_as_without_the_notice() {
    let setup = setup();
    for number in 0..=PAGE {
        let category = add_spending_category(&setup.path, &format!("Category {number}"));
        setup.spend("2026-03-10", Some(category));
    }
    setup
        .sync(
            setup.bank,
            "item-1",
            vec![purchase("t-1", 1100)],
            History::Complete,
        )
        .await;
    let mut cursor = None;
    for lines in [PAGE, 1] {
        let mut pages = Vec::new();
        for now in [at(4), at(30)] {
            let page = overview(
                &setup.database,
                agent(KeyKind::ReadOnly),
                march(cursor),
                true,
                now,
            )
            .await
            .unwrap();
            assert_eq!(page.spending.len(), lines);
            pages.push(page);
        }
        let mut current = serde_json::to_value(&pages[0]).unwrap();
        let old = serde_json::to_value(&pages[1]).unwrap();
        assert_eq!(current["not_updating"], serde_json::json!([]));
        assert_eq!(
            old["not_updating"],
            serde_json::json!([stopped(setup.bank, at(1), OLD)])
        );
        current["not_updating"] = old["not_updating"].clone();
        assert_eq!(current, old);
        cursor = pages[1].cursor;
    }
    assert_eq!(cursor, None);
}

/// A bank reports purchases of 20.00 and 12.345: the second is refused, and the overview says so beside the 20.00.
#[tokio::test]
async fn a_refused_transaction_is_listed_beside_totals_that_do_not_change() {
    let setup = setup();
    setup
        .sync(
            setup.bank,
            "item-1",
            vec![purchase("t-1", 2000)],
            History::Complete,
        )
        .await;
    let mut before = setup.march().await;
    assert_eq!(
        before["uncategorized"],
        serde_json::json!({"total": 2000, "count": 1})
    );
    assert_eq!(before["refused"], serde_json::json!([]));
    setup
        .sync_refusing(
            setup.bank,
            "item-1",
            Vec::new(),
            &[],
            vec![refusal("SENTINEL-ID", Refused::MoreThanTwoDecimals)],
        )
        .await;
    let after = setup.march().await;
    assert_eq!(
        after["refused"],
        serde_json::json!([refused_entry(setup.bank, "more_than_two_decimals", 1)])
    );
    for held in ["SENTINEL", "12.345", "2026-03-02", "checking"] {
        assert!(!after.to_string().contains(held), "{held}: {after}");
    }
    before["refused"] = after["refused"].clone();
    assert_eq!(before, after);
}

/// A bank changes a counted purchase of 20.00 to 12.345: the change is refused, so the purchase stays counted with 20.00, which is more than the bank reports.
#[tokio::test]
async fn a_refused_newer_copy_is_listed_beside_its_purchase_that_stays_counted_as_it_was() {
    let setup = setup();
    setup
        .sync(
            setup.bank,
            "item-1",
            vec![purchase("t-1", 2000)],
            History::Complete,
        )
        .await;
    let newer = refusal("t-1", Refused::MoreThanTwoDecimals);
    setup
        .sync_refusing(setup.bank, "item-1", Vec::new(), &[], vec![newer])
        .await;
    let read = setup.march().await;
    assert_eq!(
        read["uncategorized"],
        serde_json::json!({"total": 2000, "count": 1})
    );
    assert_eq!(
        read["refused"],
        serde_json::json!([refused_entry(setup.bank, "more_than_two_decimals", 1)])
    );
}

#[tokio::test]
async fn refused_transactions_are_counted_per_bank_and_reason_and_a_bank_with_none_is_not_listed() {
    let setup = setup();
    let second = add_connection(&setup.path, "item-2", "sentinel-access-token-2");
    add_account(&setup.path, second, "savings");
    let clean = add_connection(&setup.path, "item-3", "sentinel-access-token-3");
    add_account(&setup.path, clean, "card");
    setup
        .sync(clean, "item-3", Vec::new(), History::Complete)
        .await;
    let decimals = Refused::MoreThanTwoDecimals;
    setup
        .sync_refusing(
            setup.bank,
            "item-1",
            Vec::new(),
            &[],
            vec![
                refusal("r-1", decimals),
                refusal("r-2", decimals),
                refusal("r-3", Refused::Unreadable),
            ],
        )
        .await;
    // `checking` is not an account of the second bank, as when a bank gives an account a new identifier.
    setup
        .sync_refusing(
            second,
            "item-2",
            vec![purchase("r-1", 1234)],
            &[],
            Vec::new(),
        )
        .await;
    let read = setup.march().await;
    assert_eq!(
        read["refused"],
        serde_json::json!([
            refused_entry(setup.bank, "more_than_two_decimals", 2),
            refused_entry(setup.bank, "unreadable", 1),
            refused_entry(second, "unknown_account", 1),
        ])
    );
    assert_eq!(
        read["uncategorized"],
        serde_json::json!({"total": 0, "count": 0})
    );
}

/// The purchases of a removed bank stay counted, so its refused ones still leave the total wrong.
#[tokio::test]
async fn a_removed_bank_with_an_open_refusal_is_listed_beside_its_counted_purchases() {
    let setup = setup();
    setup
        .sync_refusing(
            setup.bank,
            "item-1",
            vec![purchase("t-1", 2000)],
            &[],
            vec![refusal("r-1", Refused::Unreadable)],
        )
        .await;
    setup.remove(setup.bank).await;
    let read = setup.march().await;
    assert_eq!(read["still_loading"], serde_json::json!([]));
    assert_eq!(read["not_updating"], serde_json::json!([]));
    assert_eq!(
        read["uncategorized"],
        serde_json::json!({"total": 2000, "count": 1})
    );
    assert_eq!(
        read["refused"],
        serde_json::json!([refused_entry(setup.bank, "unreadable", 1)])
    );
}

#[tokio::test]
async fn the_list_of_refused_transactions_is_empty_once_the_last_open_one_is_resolved() {
    let setup = setup();
    let decimals = Refused::MoreThanTwoDecimals;
    setup
        .sync_refusing(
            setup.bank,
            "item-1",
            Vec::new(),
            &[],
            vec![refusal("r-1", decimals), refusal("r-2", decimals)],
        )
        .await;
    let listed =
        |count| serde_json::json!([refused_entry(setup.bank, "more_than_two_decimals", count)]);
    assert_eq!(setup.march().await["refused"], listed(2));
    // The bank sends a readable copy of the first.
    setup
        .sync_refusing(
            setup.bank,
            "item-1",
            vec![purchase("r-1", 1234)],
            &[],
            Vec::new(),
        )
        .await;
    assert_eq!(setup.march().await["refused"], listed(1));
    // The bank removes the second.
    setup
        .sync_refusing(setup.bank, "item-1", Vec::new(), &["r-2"], Vec::new())
        .await;
    assert_eq!(setup.march().await["refused"], serde_json::json!([]));
}

#[tokio::test]
async fn every_page_and_every_period_lists_the_refused_transactions() {
    let setup = setup();
    for number in 0..=PAGE {
        let category = add_spending_category(&setup.path, &format!("Category {number}"));
        setup.spend("2026-03-10", Some(category));
    }
    let mut undated = refusal("r-1", Refused::Unreadable);
    undated.date = None;
    setup
        .sync_refusing(setup.bank, "item-1", Vec::new(), &[], vec![undated])
        .await;
    let first = setup.march().await;
    let cursor = first["cursor"].as_i64().map(CategoryId);
    assert!(cursor.is_some(), "{first}");
    let second = setup.read(march(cursor)).await;
    assert_eq!(second["spending"].as_array().unwrap().len(), 1);
    let other_year = setup
        .read(OverviewRequest {
            from: "2020-01-01".parse().unwrap(),
            to: "2020-12-31".parse().unwrap(),
            cursor: None,
        })
        .await;
    assert_eq!(other_year["total"], 0);
    for answer in [first, second, other_year] {
        assert_eq!(
            answer["refused"],
            serde_json::json!([refused_entry(setup.bank, "unreadable", 1)])
        );
    }
}

/// A hotel bill in euros is in no total of any period. The overview counts it only where its posted date is in the period or not known, while a refusal for another reason is counted in every period (ADR-0025 decision 27).
#[tokio::test]
async fn the_overview_counts_a_skipped_currency_only_in_its_period_or_without_a_date() {
    let setup = setup();
    setup
        .sync(
            setup.bank,
            "item-1",
            vec![purchase("t-1", 2000)],
            History::Complete,
        )
        .await;
    let before = setup.march().await;
    let foreign = |id: &str, day: Option<&str>| Refusal {
        account_id: None,
        amount_text: None,
        date: day.map(|day| day.parse().unwrap()),
        ..refusal(id, Refused::NotUsd)
    };
    let refused = vec![
        foreign("f-1", Some("2026-02-28")),
        foreign("f-2", Some("2026-03-01")),
        foreign("f-3", Some("2026-03-31")),
        foreign("f-4", Some("2026-04-01")),
        foreign("f-5", Some("2026-04-02")),
        foreign("f-6", None),
        refusal("r-1", Refused::Unreadable),
    ];
    setup
        .sync_refusing(setup.bank, "item-1", Vec::new(), &[], refused)
        .await;
    let listed = |count: u64| {
        serde_json::json!([
            {
                "connection": setup.bank.0,
                "reason": "not_usd",
                "count": count,
                "warning": "These bank transactions are not in US dollars, so Bagang does not take them in and no total includes them. Say so when you give the totals. If one was taken in as US dollars before, that earlier amount is still counted. One leaves this count when the bank removes it or sends it in US dollars. For a removed connection it stays, and a new connection may have sent the same transaction again.",
            },
            refused_entry(setup.bank, "unreadable", 1),
        ])
    };
    let mut march = setup.march().await;
    assert_eq!(march["refused"], listed(3));
    march["refused"] = before["refused"].clone();
    assert_eq!(march, before, "no total changes");
    for (from, to, count) in [
        ("2026-04-01", "2026-04-01", 2),
        ("2020-01-01", "2020-12-31", 1),
        ("2026-01-01", "2026-12-31", 6),
    ] {
        let read = setup
            .read(OverviewRequest {
                from: from.parse().unwrap(),
                to: to.parse().unwrap(),
                cursor: None,
            })
            .await;
        assert_eq!(read["refused"], listed(count), "{from} to {to}");
    }
}

/// A purchase that the bank changes to another currency keeps its earlier amount in the totals. The overview then counts it in the period of the stored purchase as well as in the period of the bank's new date, and in no other one (ADR-0025 decision 27).
#[tokio::test]
async fn a_counted_purchase_changed_to_another_currency_is_listed_where_its_amount_is_counted() {
    let setup = setup();
    let other = add_connection(&setup.path, "item-2", "sentinel-access-token-2");
    let stored = vec![purchase("t-1", 2000), purchase("t-2", 500)];
    setup
        .sync(setup.bank, "item-1", stored, History::Complete)
        .await;
    let foreign = |id: &str| Refusal {
        account_id: None,
        amount_text: None,
        date: Some("2026-04-02".parse().unwrap()),
        ..refusal(id, Refused::NotUsd)
    };
    let unreadable_amount = refusal("t-2", Refused::MoreThanTwoDecimals);
    setup
        .sync_refusing(
            setup.bank,
            "item-1",
            Vec::new(),
            &[],
            vec![unreadable_amount],
        )
        .await;
    let refused = vec![foreign("t-1"), foreign("t-2"), foreign("f-1")];
    setup
        .sync_refusing(setup.bank, "item-1", Vec::new(), &[], refused)
        .await;
    setup
        .sync_refusing(other, "item-2", Vec::new(), &[], vec![foreign("t-1")])
        .await;
    let march = setup.march().await;
    assert_eq!(march["uncategorized"]["total"], 2500);
    let counts = |read: &serde_json::Value| -> Vec<_> {
        let refused = read["refused"].as_array().unwrap().iter();
        refused
            .map(|entry| {
                assert_eq!(entry["reason"], "not_usd");
                (entry["connection"].clone(), entry["count"].clone())
            })
            .collect()
    };
    let bank =
        |bank: ConnectionId, count: u64| (serde_json::json!(bank.0), serde_json::json!(count));
    assert_eq!(counts(&march), [bank(setup.bank, 2)]);
    for (from, to, listed) in [
        (
            "2026-04-01",
            "2026-04-30",
            vec![bank(setup.bank, 3), bank(other, 1)],
        ),
        ("2026-05-01", "2026-05-31", vec![]),
    ] {
        let read = setup
            .read(OverviewRequest {
                from: from.parse().unwrap(),
                to: to.parse().unwrap(),
                cursor: None,
            })
            .await;
        assert_eq!(counts(&read), listed, "{from} to {to}");
    }
}

/// Removing a bank ends the link of its pending purchase, so no total holds the earlier amount any more, and the period of that amount no longer lists the copy in another currency.
#[tokio::test]
async fn a_changed_currency_is_not_listed_where_its_earlier_amount_is_no_longer_counted() {
    let setup = setup();
    let pending = Transaction {
        pending: true,
        ..purchase("t-1", 2000)
    };
    setup
        .sync(setup.bank, "item-1", vec![pending], History::Complete)
        .await;
    let foreign = Refusal {
        account_id: None,
        amount_text: None,
        date: Some("2026-04-02".parse().unwrap()),
        ..refusal("t-1", Refused::NotUsd)
    };
    setup
        .sync_refusing(setup.bank, "item-1", Vec::new(), &[], vec![foreign])
        .await;
    let march = setup.march().await;
    assert_eq!(march["pending"]["total"], 2000);
    assert_eq!(march["refused"][0]["count"], 1);
    setup.remove(setup.bank).await;
    let march = setup.march().await;
    assert_eq!(march["pending"]["total"], 0);
    assert_eq!(march["refused"], serde_json::json!([]));
    let april = setup
        .read(OverviewRequest {
            from: "2026-04-01".parse().unwrap(),
            to: "2026-04-30".parse().unwrap(),
            cursor: None,
        })
        .await;
    assert_eq!(april["refused"][0]["count"], 1);
}

/// The purchases of a removed bank stay counted, so its transactions in another currency stay listed. The bank connected again sends them once more, and nothing proves that they are the same ones, so each connection lists its own: one warning too many, never one too few (ADR-0023 decision 25).
#[tokio::test]
async fn a_skipped_currency_of_a_removed_bank_stays_listed_beside_the_one_sent_after_a_reconnect() {
    let setup = setup();
    let foreign = |id: &str| Refusal {
        account_id: None,
        amount_text: None,
        ..refusal(id, Refused::NotUsd)
    };
    setup
        .sync_refusing(
            setup.bank,
            "item-1",
            Vec::new(),
            &[],
            vec![foreign("old-1")],
        )
        .await;
    setup.remove(setup.bank).await;
    let again = add_connection(&setup.path, "item-2", "sentinel-access-token-2");
    setup
        .sync_refusing(again, "item-2", Vec::new(), &[], vec![foreign("new-1")])
        .await;
    let march = setup.march().await;
    let listed: Vec<_> = march["refused"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| (&entry["connection"], &entry["reason"], &entry["count"]))
        .collect();
    let (old, new) = (serde_json::json!(setup.bank.0), serde_json::json!(again.0));
    let (reason, one) = (serde_json::json!("not_usd"), serde_json::json!(1));
    assert_eq!(listed, [(&old, &reason, &one), (&new, &reason, &one)]);
}

#[tokio::test]
async fn a_bank_plaid_has_not_reached_for_more_than_48_hours_is_named_until_plaid_reaches_it() {
    let setup = setup();
    let none = serde_json::json!([]);
    setup.reached(setup.bank, "item-1", at(0)).await;
    // The syncs with Plaid succeed all the time and bring nothing new.
    for (hours, named) in [
        (47, none.clone()),
        (48, none.clone()),
        (
            49,
            serde_json::json!([stopped(setup.bank, at(49), NOT_REACHED)]),
        ),
    ] {
        setup
            .sync_at(
                setup.bank,
                "item-1",
                Vec::new(),
                History::Complete,
                at(hours),
            )
            .await;
        assert_eq!(
            setup.notices(true, at(hours)).await,
            [none.clone(), named],
            "{hours} hours after Plaid reached the bank"
        );
    }
    setup.reached(setup.bank, "item-1", at(49)).await;
    assert_eq!(
        setup.notices(true, at(50)).await,
        [none.clone(), none],
        "Plaid reached the bank again, and it has no new purchase"
    );
}

#[tokio::test]
async fn a_bank_with_no_known_time_of_plaid_reaching_it_is_not_named() {
    let setup = setup();
    setup
        .sync_at(setup.bank, "item-1", Vec::new(), History::Complete, at(100))
        .await;
    let none = serde_json::json!([]);
    assert_eq!(setup.notices(true, at(101)).await, [none.clone(), none]);
}

#[tokio::test]
async fn a_bank_plaid_reached_more_than_48_hours_ahead_of_the_clock_is_named() {
    let setup = setup();
    setup
        .sync_at(setup.bank, "item-1", Vec::new(), History::Complete, at(10))
        .await;
    setup.reached(setup.bank, "item-1", at(60)).await;
    let none = serde_json::json!([]);
    assert_eq!(
        setup.notices(true, at(12)).await,
        [none.clone(), none.clone()]
    );
    assert_eq!(
        setup.notices(true, at(11)).await,
        [
            none,
            serde_json::json!([stopped(setup.bank, at(10), NOT_REACHED)])
        ]
    );
}

#[tokio::test]
async fn every_other_reason_comes_before_plaid_not_reaching_the_bank() {
    let setup = setup();
    setup.reached(setup.bank, "item-1", at(0)).await;
    setup
        .sync_at(setup.bank, "item-1", Vec::new(), History::Complete, at(60))
        .await;
    let named = |warning| {
        [
            serde_json::json!([]),
            serde_json::json!([stopped(setup.bank, at(60), warning)]),
        ]
    };
    assert_eq!(setup.notices(true, at(61)).await, named(NOT_REACHED));
    assert_eq!(setup.notices(true, at(85)).await, named(OLD));
    setup.need_sign_in(setup.bank).await;
    assert_eq!(setup.notices(true, at(61)).await, named(SIGN_IN));
    assert_eq!(setup.notices(false, at(61)).await, named(NO_KEYS));
}

#[tokio::test]
async fn a_loading_bank_keeps_its_one_notice_and_a_removed_one_has_none_when_plaid_does_not_reach_it()
 {
    let setup = setup();
    let none = serde_json::json!([]);
    setup.reached(setup.bank, "item-1", at(0)).await;
    setup
        .sync_at(setup.bank, "item-1", Vec::new(), History::Loading, at(60))
        .await;
    assert_eq!(
        setup.notices(true, at(61)).await,
        [serde_json::json!([running(setup.bank)]), none.clone()]
    );
    setup
        .sync_at(setup.bank, "item-1", Vec::new(), History::Complete, at(61))
        .await;
    assert_eq!(
        setup.notices(true, at(62)).await,
        [
            none.clone(),
            serde_json::json!([stopped(setup.bank, at(61), NOT_REACHED)])
        ]
    );
    setup.remove(setup.bank).await;
    assert_eq!(setup.notices(true, at(62)).await, [none.clone(), none]);
}

#[tokio::test]
async fn of_two_banks_only_the_one_plaid_does_not_reach_is_named() {
    let setup = setup();
    let current = add_connection(&setup.path, "item-2", "sentinel-access-token-2");
    add_account(&setup.path, current, "savings");
    for (bank, item, reached) in [(setup.bank, "item-1", at(0)), (current, "item-2", at(47))] {
        setup
            .sync_at(bank, item, Vec::new(), History::Complete, at(49))
            .await;
        setup.reached(bank, item, reached).await;
    }
    assert_eq!(
        setup.notices(true, at(49)).await,
        [
            serde_json::json!([]),
            serde_json::json!([stopped(setup.bank, at(49), NOT_REACHED)])
        ]
    );
}

#[tokio::test]
async fn every_page_names_the_bank_plaid_does_not_reach_and_no_total_changes() {
    let setup = setup();
    for number in 0..=PAGE {
        let category = add_spending_category(&setup.path, &format!("Category {number}"));
        setup.spend("2026-03-10", Some(category));
    }
    setup
        .sync_at(
            setup.bank,
            "item-1",
            vec![purchase("t-1", 1100)],
            History::Complete,
            at(49),
        )
        .await;
    let pages = async || {
        let first = setup.page_at(None, at(49)).await;
        let cursor = first["cursor"].as_i64().map(CategoryId);
        assert!(cursor.is_some(), "{first}");
        [first, setup.page_at(cursor, at(49)).await]
    };
    let before = pages().await;
    setup.reached(setup.bank, "item-1", at(0)).await;
    for (mut before, after) in before.into_iter().zip(pages().await) {
        assert_eq!(before["not_updating"], serde_json::json!([]));
        assert_eq!(
            after["not_updating"],
            serde_json::json!([stopped(setup.bank, at(49), NOT_REACHED)])
        );
        before["not_updating"] = after["not_updating"].clone();
        assert_eq!(before, after);
    }
}
