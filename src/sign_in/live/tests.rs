//! Offline tests of the live runs' own steps against a stand-in for Plaid: the connections a new owner tries first, the by-hand sign-in and repair through the server's watch, waiting for a sign-in to end, the removal at a run's end, the legs that try again, how the first sync and a pending transaction that posts judge the transactions the engine refuses, and how the sync after a restore judges what is counted. No test here calls the network or reads a real key.

use super::{FIRST_SYNC_TRIES, Live, POST_TRIES, Pace, report};
use crate::key_file::PlaidKeys;
use crate::plaid::Environment;
use crate::plaid::sandbox::{Fail, Leg, OWNER_TRIAL};
use crate::plaid::tests::{
    ACCESS_TOKEN, CLIENT_ID, Fake, Reply, Request, SECRET, fixture, serve, serve_by_path,
};
use crate::secret::Secret;
use crate::storage::testing::{add_account, add_connection, add_transaction, repair_times};
use crate::storage::{HeldConnection, NewSignIn, SignIn, SignInKind};
use jiff::Timestamp;
use std::time::Duration;

/// The pace of these tests: the watch checks often, and no leg waits between its tries.
const FAST: Pace = Pace {
    watch: Duration::from_millis(10),
    first_sync: Duration::ZERO,
    post: Duration::ZERO,
};

/// A time far ahead, when no sign-in of these tests expires.
const LATER: &str = "2099-01-01T00:00:00Z";

fn live(fake: &Fake) -> Live {
    Live::with(fake.client(), FAST, |_| {}).unwrap()
}

fn keys() -> PlaidKeys {
    PlaidKeys {
        environment: Environment::Sandbox,
        client_id: Secret::new(CLIENT_ID.to_owned()),
        secret: Secret::new(SECRET.to_owned()),
    }
}

/// A created session whose address expires at `expiration`.
fn created(expiration: &str) -> Reply {
    Reply::ok(fixture("link_token_create.json").replace("2026-12-08T10:30:00Z", expiration))
}

fn rate_limited() -> Reply {
    Reply::status(429, fixture("error_rate_limit.json"))
}

fn invalid() -> Reply {
    Reply::status(400, r#"{"error_code": "INVALID_FIELD"}"#)
}

/// A transaction of the account `acc-1` in US dollars, as Plaid sends one, with `amount` as its JSON text.
fn transaction(id: &str, amount: &str, pending: bool) -> String {
    format!(
        r#"{{"transaction_id": "{id}", "account_id": "acc-1", "amount": {amount}, "iso_currency_code": "USD", "date": "2026-12-01", "name": "Coffee", "pending": {pending}}}"#
    )
}

/// A `/transactions/sync` page that ends an update with the whole history loaded: it adds `added` and removes the transactions `removed` names.
fn page(added: &[String], removed: &[&str]) -> Reply {
    update(added, removed, "HISTORICAL_UPDATE_COMPLETE")
}

/// A `/transactions/sync` page that ends an update with `status` as its history's status: it adds `added` and removes the transactions `removed` names.
fn update(added: &[String], removed: &[&str], status: &str) -> Reply {
    Reply::ok(page_text(added, removed, status))
}

/// The JSON text of the page `update` answers with.
fn page_text(added: &[String], removed: &[&str], status: &str) -> String {
    let removed: Vec<String> = removed
        .iter()
        .map(|id| format!(r#"{{"transaction_id": "{id}"}}"#))
        .collect();
    format!(
        r#"{{"added": [{}], "modified": [], "removed": [{}], "next_cursor": "cursor-1", "has_more": false, "transactions_update_status": "{status}", "request_id": "request-1"}}"#,
        added.join(", "),
        removed.join(", ")
    )
}

fn refreshed() -> Reply {
    Reply::ok(r#"{"request_id": "request-refresh"}"#)
}

/// A connect sign-in stored as Plaid made it, with no watch.
async fn sign_in(live: &Live, expires_at: &str) -> SignIn {
    let new = NewSignIn {
        kind: SignInKind::Connect,
        link_token: Secret::new("sentinel-link-token".to_owned()),
        url: Secret::new("https://secure.plaid.example/hl/sentinel".to_owned()),
        expires_at: expires_at.parse().unwrap(),
        now: Timestamp::now(),
    };
    live.database.start_sign_in(new).await.unwrap().unwrap().0
}

/// Plaid's answers to a by-hand connect that the owner finishes, then to the repair forced on its connection: the reset, the refused sync, and the connection's state.
fn connected_and_forced() -> Vec<Reply> {
    vec![
        created(LATER),
        Reply::ok(fixture("link_token_get_connected.json")),
        Reply::ok(fixture("item_public_token_exchange.json")),
        Reply::ok(fixture("accounts_get.json")),
        Reply::ok(r#"{"reset_login": true, "request_id": "request-1"}"#),
        Reply::status(400, fixture("error_item_login_required.json")),
        Reply::ok(fixture("item_get_login_required.json")),
    ]
}

#[tokio::test]
async fn a_by_hand_run_finishes_a_connect_and_a_repair_through_the_servers_watch() {
    let mut replies = connected_and_forced();
    replies.extend([
        created(LATER),
        Reply::ok(fixture("link_token_get_repaired.json")),
        Reply::ok(fixture("transactions_sync_empty.json")),
        Reply::ok(fixture("item_get_healthy.json")),
        Reply::ok(fixture("item_remove.json")),
    ]);
    let fake = serve(replies).await;
    let mut live = live(&fake);
    let connection = live.connect_by_hand().await.unwrap();
    live.repair_by_hand(connection).await.unwrap();
    assert!(repair_times(&live.path, connection).1.is_some());
    assert!(live.end(None, &keys()).await);
    let requests = fake.requests();
    let paths: Vec<&str> = requests
        .iter()
        .map(|request| request.path.as_str())
        .collect();
    assert_eq!(
        paths,
        [
            "/link/token/create",
            "/link/token/get",
            "/item/public_token/exchange",
            "/accounts/get",
            "/sandbox/item/reset_login",
            "/transactions/sync",
            "/item/get",
            "/link/token/create",
            "/link/token/get",
            "/transactions/sync",
            "/item/get",
            "/item/remove"
        ]
    );
    // The repair session is made from the token the connect stored, and the end removes that connection.
    assert_eq!(
        requests[7].body["access_token"],
        "access-token-placeholder-1"
    );
    assert_eq!(
        requests[11].body["access_token"],
        "access-token-placeholder-1"
    );
}

#[tokio::test]
async fn a_repair_that_never_finishes_still_ends_with_the_connection_removed() {
    let expired = (Timestamp::now() - jiff::SignedDuration::from_secs(1)).to_string();
    let mut replies = connected_and_forced();
    replies.extend([
        created(&expired),
        Reply::ok(fixture("link_token_get_waiting.json")),
        Reply::ok(fixture("item_remove.json")),
    ]);
    let fake = serve(replies).await;
    let mut live = live(&fake);
    let connection = live.connect_by_hand().await.unwrap();
    let fail = live.repair_by_hand(connection).await.unwrap_err();
    assert_eq!(fail.code(), "SESSION_EXPIRED");
    assert!(live.end(None, &keys()).await);
    let requests = fake.requests();
    // The watch reads Plaid's result once before it ends the expired repair.
    assert_eq!(requests.len(), 10);
    assert_eq!(requests[8].path, "/link/token/get");
    assert_eq!(requests[9].path, "/item/remove");
    assert_eq!(
        requests[9].body["access_token"],
        "access-token-placeholder-1"
    );
}

#[tokio::test]
async fn waiting_on_a_sign_in_whose_address_expired_fails_and_removes_nothing() {
    let expired = (Timestamp::now() - jiff::SignedDuration::from_secs(1)).to_string();
    let fake = serve(vec![
        created(&expired),
        Reply::ok(fixture("link_token_get_waiting.json")),
    ])
    .await;
    let mut live = live(&fake);
    let fail = live.connect_by_hand().await.unwrap_err();
    assert_eq!(fail.code(), "SESSION_EXPIRED");
    assert!(live.end(None, &keys()).await);
    // The session's creation, and the one read of Plaid's result before the watch ends it.
    assert_eq!(fake.requests().len(), 2);
}

#[tokio::test]
async fn a_sign_in_no_watch_ends_fails_a_minute_after_its_address_expired() {
    let fake = serve(Vec::new()).await;
    let live = live(&fake);
    let session = sign_in(&live, "2000-01-01T00:00:00Z").await;
    let fail = live.until_ended(session.id).await.unwrap_err();
    assert_eq!(fail.code(), "SESSION_NOT_ENDED");
}

#[tokio::test]
async fn the_end_removes_the_connection_a_sign_in_holds_while_it_waits_for_answers() {
    let fake = serve(vec![Reply::ok(fixture("item_remove.json"))]).await;
    let mut live = live(&fake);
    let session = sign_in(&live, LATER).await;
    let held = HeldConnection {
        access_token: Secret::new(ACCESS_TOKEN.to_owned()),
        provider_item: "item-held".to_owned(),
    };
    assert!(
        live.database
            .sign_in_answered(session.id, held)
            .await
            .unwrap()
            .unwrap()
    );
    live.connecting = Some(session.id);
    assert!(live.end(None, &keys()).await);
    let requests = fake.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].path, "/item/remove");
    assert_eq!(requests[0].body["access_token"], ACCESS_TOKEN);
}

#[tokio::test]
async fn a_first_sync_lets_a_passing_refusal_use_up_a_try_and_ends_at_a_lasting_one() {
    let fake = serve(vec![rate_limited(), Reply::status(503, "{}"), invalid()]).await;
    let live = live(&fake);
    let connection = add_connection(&live.path, "item-live", ACCESS_TOKEN);
    let fail = live.first_sync(connection).await.unwrap_err();
    assert_eq!(fail.code(), "INVALID_FIELD");
    assert_eq!(fake.requests().len(), 3);
}

#[tokio::test]
async fn a_first_sync_refused_as_passing_on_every_try_prints_that_refusal() {
    let fake = serve((0..FIRST_SYNC_TRIES).map(|_| rate_limited()).collect()).await;
    let live = live(&fake);
    let connection = add_connection(&live.path, "item-live", ACCESS_TOKEN);
    let fail = live.first_sync(connection).await.unwrap_err();
    assert_eq!(fail.code(), "TRANSACTIONS_SYNC_LIMIT");
    assert_eq!(fake.requests().len(), 18);
}

#[tokio::test]
async fn a_first_sync_goes_on_after_a_passing_refusal_and_passes() {
    let readable = r#"{"transaction_id": "tx-1", "account_id": "acc-1", "amount": 12.34, "iso_currency_code": "USD", "date": "2026-12-01", "name": "Coffee", "pending": false}"#;
    let page = format!(
        r#"{{"added": [{readable}], "modified": [], "removed": [], "next_cursor": "cursor-1", "has_more": false, "transactions_update_status": "HISTORICAL_UPDATE_COMPLETE", "request_id": "request-1"}}"#
    );
    let fake = serve(vec![Reply::status(500, "{}"), Reply::ok(page)]).await;
    let live = live(&fake);
    let connection = add_connection(&live.path, "item-live", ACCESS_TOKEN);
    add_account(&live.path, connection, "acc-1");
    live.first_sync(connection).await.unwrap();
    assert_eq!(fake.requests().len(), 2);
}

/// Each connection a new owner tries first, against Plaid's answers to its connect, then `sync` and `removal`: what the leg returns, and the requests it made. The server's watch reads the session once when it starts, at no fixed place among the other requests, so each path has its answer and those reads are left out.
async fn trials(
    sync: impl Fn() -> Reply,
    removal: impl Fn() -> Reply,
) -> Vec<(Result<usize, Fail>, Vec<Request>)> {
    let mut trials = Vec::new();
    for (_, login) in OWNER_TRIAL {
        let fake = serve_by_path(vec![
            ("/link/token/create", created(LATER)),
            (
                "/link/token/get",
                Reply::ok(fixture("link_token_get_waiting.json")),
            ),
            (
                "/sandbox/public_token/create",
                Reply::ok(r#"{"public_token": "public-sandbox-1", "request_id": "request-1"}"#),
            ),
            (
                "/item/public_token/exchange",
                Reply::ok(fixture("item_public_token_exchange.json")),
            ),
            ("/accounts/get", Reply::ok(fixture("accounts_get.json"))),
            ("/transactions/sync", sync()),
            ("/item/remove", removal()),
        ])
        .await;
        // The watch waits longer than the test after its first read, as in the round trip.
        let pace = Pace {
            watch: Duration::from_secs(3600),
            ..FAST
        };
        let mut live = Live::with(fake.client(), pace, |_| {}).unwrap();
        let refused = live.trial(login).await;
        let mut requests = fake.requests();
        requests.retain(|request| request.path != "/link/token/get");
        trials.push((refused, requests));
    }
    trials
}

#[tokio::test]
async fn a_trial_connects_its_bank_counts_the_refused_amounts_and_removes_the_connection() {
    let bought = |id, amount| transaction(id, amount, false).replace("acc-1", "account-checking-1");
    let trials = trials(
        || page(&[bought("tx-1", "12.34"), bought("tx-2", "12.3456")], &[]),
        || Reply::ok(fixture("item_remove.json")),
    )
    .await;
    let mut banks = Vec::new();
    for (refused, requests) in trials {
        assert_eq!(refused.unwrap(), 1);
        let paths: Vec<&str> = requests.iter().map(|r| r.path.as_str()).collect();
        assert_eq!(
            paths,
            [
                "/link/token/create",
                "/sandbox/public_token/create",
                "/item/public_token/exchange",
                "/accounts/get",
                "/transactions/sync",
                "/item/remove"
            ]
        );
        assert_eq!(
            requests[1].body["options"]["override_username"],
            "user_good"
        );
        assert_eq!(
            requests[5].body["access_token"],
            "access-token-placeholder-1"
        );
        banks.push(requests[1].body["institution_id"].clone());
    }
    assert_eq!(banks, ["ins_109508", "ins_127287"]);
}

#[tokio::test]
async fn a_trial_whose_sync_is_refused_names_that_refusal_and_still_removes_the_connection() {
    for (refused, requests) in trials(invalid, || Reply::ok(fixture("item_remove.json"))).await {
        assert_eq!(refused.unwrap_err().code(), "INVALID_FIELD");
        assert_eq!(requests.last().unwrap().path, "/item/remove");
    }
}

#[tokio::test]
async fn a_trial_whose_connection_is_not_removed_fails() {
    let bought = transaction("tx-1", "12.34", false).replace("acc-1", "account-checking-1");
    for (refused, _) in trials(|| page(std::slice::from_ref(&bought), &[]), invalid).await {
        assert_eq!(refused.unwrap_err().code(), "INVALID_FIELD");
    }
}

/// The first sync of `replies`, with the account `acc-1` stored, and how many requests it made.
async fn first_sync(replies: Vec<Reply>) -> (Result<usize, Fail>, usize) {
    let fake = serve(replies).await;
    let live = live(&fake);
    let connection = add_connection(&live.path, "item-live", ACCESS_TOKEN);
    add_account(&live.path, connection, "acc-1");
    let synced = live.first_sync(connection).await;
    (synced, fake.requests().len())
}

#[tokio::test]
async fn a_first_sync_that_refuses_only_sub_cent_amounts_passes_and_counts_them() {
    let euros = transaction("tx-4", "1.5", false).replace("USD", "EUR");
    let (synced, requests) = first_sync(vec![page(
        &[
            transaction("tx-1", "12.34", false),
            transaction("tx-2", "12.3456", false),
            transaction("tx-3", "-0.0001", true),
            euros,
        ],
        &[],
    )])
    .await;
    assert_eq!(synced.unwrap(), 2);
    assert_eq!(requests, 1);
}

#[tokio::test]
async fn a_first_sync_over_several_tries_counts_every_refusal_and_keeps_a_removed_transaction_as_stored()
 {
    let posted = transaction("tx-q", "4.50", false).replace(
        r#""pending": false"#,
        r#""pending": false, "pending_transaction_id": "tx-p""#,
    );
    let (synced, requests) = first_sync(vec![
        update(
            &[
                transaction("tx-p", "4.50", true),
                transaction("tx-1", "7.125", false),
            ],
            &[],
            "INITIAL_UPDATE_COMPLETE",
        ),
        page(&[posted, transaction("tx-2", "-0.333", true)], &["tx-p"]),
    ])
    .await;
    assert_eq!(synced.unwrap(), 2);
    assert_eq!(requests, 2);
}

#[tokio::test]
async fn a_first_sync_that_skips_a_transaction_for_any_cause_but_a_sub_cent_amount_fails_with_that_cause()
 {
    let nameless = transaction("tx-3", "1.00", false).replace(r#""name": "Coffee", "#, "");
    let (synced, requests) = first_sync(vec![page(
        &[
            transaction("tx-1", "12.34", false),
            transaction("tx-2", "12.345", false),
            nameless,
        ],
        &[],
    )])
    .await;
    assert_eq!(synced.unwrap_err().code(), "UNREADABLE_MISSING_NAME");
    assert_eq!(requests, 1);
}

#[tokio::test]
async fn a_first_sync_that_refuses_an_amount_whose_extra_decimals_are_all_zero_fails() {
    let (synced, _) = first_sync(vec![page(
        &[
            transaction("tx-1", "12.34", false),
            transaction("tx-2", "12.340", false),
        ],
        &[],
    )])
    .await;
    assert_eq!(
        synced.unwrap_err().code(),
        "UNREADABLE_AMOUNT_DECIMALS_3_ZERO_TAIL"
    );
}

#[tokio::test]
async fn a_first_sync_that_stores_nothing_fails_even_when_each_refusal_is_sub_cent() {
    let (synced, _) = first_sync(vec![page(&[transaction("tx-1", "12.345", false)], &[])]).await;
    assert_eq!(synced.unwrap_err().code(), "NO_TRANSACTIONS");
}

#[tokio::test]
async fn a_failed_sync_with_no_refusal_is_fetched_again_to_name_its_failure() {
    // A page that cannot be read is no refusal, so the update is fetched once more.
    let fake = serve(vec![
        Reply::ok("{}"),
        Reply::ok("{}"),
        Reply::ok("{}"),
        Reply::ok(fixture("transactions_sync_empty.json")),
    ])
    .await;
    let live = live(&fake);
    let connection = add_connection(&live.path, "item-live", ACCESS_TOKEN);
    assert_eq!(
        live.first_sync(connection).await.unwrap_err().code(),
        "UNREADABLE"
    );
    assert_eq!(
        live.first_sync(connection).await.unwrap_err().code(),
        "SYNC_NOT_SAVED"
    );
    assert_eq!(fake.requests().len(), 4);
}

#[tokio::test]
async fn a_pending_post_lets_a_passing_refusal_use_up_a_try_and_ends_at_a_lasting_one() {
    let fake = serve(vec![
        // A refresh refused as passing.
        rate_limited(),
        Reply::ok(r#"{"request_id": "request-1"}"#),
        // A sync refused as passing.
        Reply::status(500, "{}"),
        Reply::ok(r#"{"request_id": "request-2"}"#),
        invalid(),
    ])
    .await;
    let live = live(&fake);
    let connection = add_connection(&live.path, "item-live", ACCESS_TOKEN);
    let account = add_account(&live.path, connection, "account-live");
    add_transaction(&live.path, account, "2026-12-01", "Coffee", "pending");
    let fail = live.pending_posts(connection).await.unwrap_err();
    assert_eq!(fail.code(), "INVALID_FIELD");
    assert_eq!(fake.requests().len(), 5);
}

#[tokio::test]
async fn a_lasting_refusal_of_a_refresh_ends_the_leg_with_no_wait() {
    let fake = serve(vec![invalid()]).await;
    let slow = Pace {
        post: Duration::from_secs(3600),
        ..FAST
    };
    let live = Live::with(fake.client(), slow, |_| {}).unwrap();
    let connection = add_connection(&live.path, "item-live", ACCESS_TOKEN);
    let account = add_account(&live.path, connection, "account-live");
    add_transaction(&live.path, account, "2026-12-01", "Coffee", "pending");
    let ended = tokio::time::timeout(Duration::from_secs(30), live.pending_posts(connection))
        .await
        .unwrap();
    assert_eq!(ended.unwrap_err().code(), "INVALID_FIELD");
    assert_eq!(fake.requests().len(), 1);
}

/// A pending post of `replies` on a connection with the account `acc-1` and no transaction stored, and how many requests it made.
async fn pending_posts(replies: Vec<Reply>) -> (Result<(), Fail>, usize) {
    let fake = serve(replies).await;
    let live = live(&fake);
    let connection = add_connection(&live.path, "item-live", ACCESS_TOKEN);
    add_account(&live.path, connection, "acc-1");
    let posted = live.pending_posts(connection).await;
    (posted, fake.requests().len())
}

#[tokio::test]
async fn a_pending_post_follows_a_pending_transaction_a_later_sync_stores() {
    let posted = transaction("tx-q", "4.50", false).replace(
        r#""pending": false"#,
        r#""pending": false, "pending_transaction_id": "tx-p""#,
    );
    let (result, requests) = pending_posts(vec![
        refreshed(),
        page(&[transaction("tx-p", "4.50", true)], &[]),
        refreshed(),
        page(&[posted], &["tx-p"]),
    ])
    .await;
    result.unwrap();
    assert_eq!(requests, 4);
}

#[tokio::test]
async fn a_pending_post_with_every_pending_transaction_refused_fails_as_no_readable_pending() {
    let replies = (0..POST_TRIES)
        .flat_map(|n| {
            [
                refreshed(),
                page(&[transaction(&format!("tx-p{n}"), "3.211", true)], &[]),
            ]
        })
        .collect();
    let (result, requests) = pending_posts(replies).await;
    assert_eq!(result.unwrap_err().code(), "NO_READABLE_PENDING");
    assert_eq!(requests, 16);
}

#[tokio::test]
async fn a_pending_post_with_no_pending_transaction_at_all_fails_as_no_pending() {
    let replies = (0..POST_TRIES)
        .flat_map(|_| [refreshed(), page(&[], &[])])
        .collect();
    let (result, requests) = pending_posts(replies).await;
    assert_eq!(result.unwrap_err().code(), "NO_PENDING");
    assert_eq!(requests, 16);
}

#[tokio::test]
async fn a_pending_post_fails_at_a_refusal_for_any_cause_but_a_sub_cent_amount() {
    let nameless = transaction("tx-3", "1.00", false).replace(r#""name": "Coffee", "#, "");
    let (result, requests) = pending_posts(vec![
        refreshed(),
        page(&[transaction("tx-p", "4.50", true), nameless], &[]),
    ])
    .await;
    assert_eq!(result.unwrap_err().code(), "UNREADABLE_MISSING_NAME");
    assert_eq!(requests, 2);
}

/// The `/transactions/sync` page `page` makes of `added` and `removed`, with `cursor` as its new bookmark.
fn page_to(cursor: &str, added: &[String], removed: &[&str]) -> Reply {
    Reply::ok(page_text(added, removed, "HISTORICAL_UPDATE_COMPLETE").replace("cursor-1", cursor))
}

/// What the bank sends after the backup: the transaction pending in the backup posts, one purchase is new, one is sent again under a new identifier, and one is pending.
fn since_the_backup() -> Vec<String> {
    let posted = transaction("tx-q", "4.50", false).replace(
        r#""pending": false"#,
        r#""pending": false, "pending_transaction_id": "tx-p""#,
    );
    vec![
        posted,
        transaction("tx-2", "20.00", false),
        transaction("tx-new", "7.00", false),
        transaction("tx-later", "3.00", true),
    ]
}

/// The leg of a sync after a restore: the round trip's own order makes the backup after a first sync, `pending_posts` stores what `since_the_backup` names, and Plaid answers the syncs after the restore with `again`. Returns the leg's result and the bookmark each sync began from.
async fn after_restore(again: Vec<Reply>) -> (Result<(), Fail>, Vec<String>) {
    let mut replies = vec![
        page(
            &[
                transaction("tx-p", "4.50", true),
                transaction("tx-1", "12.34", false),
                transaction("tx-old", "7.00", false),
            ],
            &[],
        ),
        refreshed(),
        page_to("cursor-2", &since_the_backup(), &["tx-p", "tx-old"]),
    ];
    replies.extend(again);
    let fake = serve(replies).await;
    let live = live(&fake);
    let connection = add_connection(&live.path, "item-live", ACCESS_TOKEN);
    add_account(&live.path, connection, "acc-1");
    live.first_sync(connection).await.unwrap();
    let (posted, result) = live.post_then_restore(connection).await;
    posted.unwrap();
    let bookmarks = fake
        .requests()
        .iter()
        .filter(|request| request.path == "/transactions/sync")
        .map(|request| request.body["cursor"].as_str().unwrap_or("").to_owned())
        .collect();
    (result, bookmarks)
}

#[tokio::test]
async fn a_sync_after_a_restore_that_counts_every_purchase_once_passes_beside_a_new_purchase() {
    let mut added = since_the_backup();
    // Bought after the restore.
    added.push(transaction("tx-3", "7.00", false));
    // Pending before the restore, posted since.
    added[3] = transaction("tx-later", "3.00", false);
    let (result, bookmarks) = after_restore(vec![
        rate_limited(),
        page_to("cursor-3", &added, &["tx-p", "tx-old"]),
        page_to("cursor-3", &[], &[]),
    ])
    .await;
    result.unwrap();
    // The syncs after the restore go on from the backup's bookmark, not from the last one.
    assert_eq!(
        bookmarks,
        ["", "cursor-1", "cursor-1", "cursor-1", "cursor-3"]
    );
}

#[tokio::test]
async fn a_purchase_not_sent_again_after_a_restore_fails_as_lost() {
    let mut added = since_the_backup();
    added.remove(1);
    let (result, _) = after_restore(vec![
        page_to("cursor-3", &added, &["tx-p", "tx-old"]),
        page_to("cursor-3", &[], &[]),
    ])
    .await;
    assert_eq!(result.unwrap_err().code(), "PURCHASE_LOST");
}

#[tokio::test]
async fn a_purchase_counted_under_its_old_and_its_new_identifier_after_a_restore_fails_as_counted_twice()
 {
    // The removal of the old identifier, which the backup counts, is not sent again.
    let (result, _) = after_restore(vec![
        page_to("cursor-3", &since_the_backup(), &["tx-p"]),
        page_to("cursor-3", &[], &[]),
    ])
    .await;
    assert_eq!(result.unwrap_err().code(), "COUNTED_TWICE");
}

#[tokio::test]
async fn a_purchase_sent_again_with_another_amount_after_a_restore_fails_as_changed() {
    let mut added = since_the_backup();
    added[1] = transaction("tx-2", "21.00", false);
    let (result, _) = after_restore(vec![
        page_to("cursor-3", &added, &["tx-p", "tx-old"]),
        page_to("cursor-3", &[], &[]),
    ])
    .await;
    assert_eq!(result.unwrap_err().code(), "AMOUNT_CHANGED");
}

#[tokio::test]
async fn a_sync_after_a_restore_ends_at_a_lasting_refusal() {
    let (result, bookmarks) = after_restore(vec![invalid()]).await;
    assert_eq!(result.unwrap_err().code(), "INVALID_FIELD");
    assert_eq!(bookmarks.len(), 3);
}

#[tokio::test]
async fn a_sync_after_a_restore_that_changes_something_on_every_try_fails_as_changes_left() {
    let again = (0..FIRST_SYNC_TRIES)
        .map(|n| page(&[transaction(&format!("tx-n{n}"), "1.00", false)], &[]))
        .collect();
    let (result, bookmarks) = after_restore(again).await;
    assert_eq!(result.unwrap_err().code(), "CHANGES_LEFT");
    assert_eq!(bookmarks.len(), 20);
}

#[tokio::test]
async fn a_sync_after_a_restore_fails_at_a_refusal_for_any_cause_but_a_sub_cent_amount() {
    let mut added = since_the_backup();
    added.push(transaction("tx-3", "1.00", false).replace(r#""name": "Coffee", "#, ""));
    let (result, _) = after_restore(vec![page_to("cursor-3", &added, &["tx-p", "tx-old"])]).await;
    assert_eq!(result.unwrap_err().code(), "UNREADABLE_MISSING_NAME");
}

#[tokio::test]
async fn a_sync_after_a_restore_that_never_ends_fails_as_its_last_try_did() {
    let mut again: Vec<Reply> = (0..FIRST_SYNC_TRIES)
        .map(|n| page(&[transaction(&format!("tx-n{n}"), "1.00", false)], &[]))
        .collect();
    again[0] = rate_limited();
    let (result, _) = after_restore(again).await;
    assert_eq!(result.unwrap_err().code(), "CHANGES_LEFT");

    let mut again: Vec<Reply> = (1..FIRST_SYNC_TRIES)
        .map(|n| page(&[transaction(&format!("tx-n{n}"), "1.00", false)], &[]))
        .collect();
    again.push(rate_limited());
    let (result, _) = after_restore(again).await;
    assert_eq!(result.unwrap_err().code(), "TRANSACTIONS_SYNC_LIMIT");
}

#[tokio::test]
async fn a_restore_is_skipped_and_fails_the_run_when_nothing_posted() {
    let fake = serve(vec![invalid()]).await;
    let live = live(&fake);
    let connection = add_connection(&live.path, "item-live", ACCESS_TOKEN);
    let (posted, restored) = live.post_then_restore(connection).await;
    assert_eq!(posted.unwrap_err().code(), "INVALID_FIELD");
    assert_eq!(restored.as_ref().unwrap_err().code(), "SKIPPED");
    assert!(!report(Leg::Restore, &restored));
    assert_eq!(fake.requests().len(), 1);
}

#[tokio::test]
async fn a_backup_that_cannot_be_made_fails_the_restore_after_the_pending_transaction_posted() {
    let fake = serve(vec![
        page(&[transaction("tx-p", "4.50", true)], &[]),
        refreshed(),
        page_to("cursor-2", &since_the_backup(), &["tx-p"]),
    ])
    .await;
    let live = live(&fake);
    let connection = add_connection(&live.path, "item-live", ACCESS_TOKEN);
    add_account(&live.path, connection, "acc-1");
    live.first_sync(connection).await.unwrap();
    // A file where the backups folder belongs, so no backup can be made.
    std::fs::write(live.backups(), "").unwrap();
    let (posted, restored) = live.post_then_restore(connection).await;
    posted.unwrap();
    assert_eq!(restored.unwrap_err().code(), "BACKUPS_UNREACHABLE");
    assert_eq!(fake.requests().len(), 3);
}
