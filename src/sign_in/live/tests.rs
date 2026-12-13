//! Offline tests of the live runs' own steps against a stand-in for Plaid: the by-hand sign-in and repair through the server's watch, waiting for a sign-in to end, the removal at a run's end, and the legs that try again. No test here calls the network or reads a real key.

use super::{FIRST_SYNC_TRIES, Live, Pace};
use crate::key_file::PlaidKeys;
use crate::plaid::Environment;
use crate::plaid::tests::{ACCESS_TOKEN, CLIENT_ID, Fake, Reply, SECRET, fixture, serve};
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
    replies.extend([created(&expired), Reply::ok(fixture("item_remove.json"))]);
    let fake = serve(replies).await;
    let mut live = live(&fake);
    let connection = live.connect_by_hand().await.unwrap();
    let fail = live.repair_by_hand(connection).await.unwrap_err();
    assert_eq!(fail.code(), "SESSION_EXPIRED");
    assert!(live.end(None, &keys()).await);
    let requests = fake.requests();
    assert_eq!(requests.len(), 9);
    assert_eq!(requests[8].path, "/item/remove");
    assert_eq!(
        requests[8].body["access_token"],
        "access-token-placeholder-1"
    );
}

#[tokio::test]
async fn waiting_on_a_sign_in_whose_address_expired_fails_and_removes_nothing() {
    let expired = (Timestamp::now() - jiff::SignedDuration::from_secs(1)).to_string();
    let fake = serve(vec![created(&expired)]).await;
    let mut live = live(&fake);
    let fail = live.connect_by_hand().await.unwrap_err();
    assert_eq!(fail.code(), "SESSION_EXPIRED");
    assert!(live.end(None, &keys()).await);
    assert_eq!(fake.requests().len(), 1);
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

#[tokio::test]
async fn a_first_sync_that_skips_an_unreadable_transaction_fails_with_its_cause() {
    let unreadable = r#"{"transaction_id": "tx-1", "account_id": "acc-1", "amount": 12.345, "iso_currency_code": "USD", "date": "2026-12-01", "name": "Coffee", "pending": false}"#;
    let page = format!(
        r#"{{"added": [{unreadable}], "modified": [], "removed": [], "next_cursor": "cursor-1", "has_more": false, "transactions_update_status": "HISTORICAL_UPDATE_COMPLETE", "request_id": "request-1"}}"#
    );
    let fake = serve(vec![Reply::ok(page)]).await;
    let live = live(&fake);
    let connection = add_connection(&live.path, "item-live", ACCESS_TOKEN);
    let fail = live.first_sync(connection).await.unwrap_err();
    assert_eq!(fail.code(), "UNREADABLE_AMOUNT_DECIMALS_3_NONZERO_TAIL");
    assert_eq!(fake.requests().len(), 1);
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
