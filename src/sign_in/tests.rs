use super::SignIns;
use crate::captured_log::capture;
use crate::ops::{
    Caller, ConnectBankRequest, OpError, RemoveConnectionRequest, RepairConnectionRequest,
    RestoreRequest, SignInRequest, connect_bank, remove_connection, repair_connection, restore,
    sign_in,
};
use crate::plaid::tests::{
    Fake, Reply, finished_session, fixture, serve, serve_by_path, successes_without_a_token,
};
use crate::plaid::{Bank, Environment};
use crate::secret::Secret;
use crate::storage::testing::{
    StoredBatch, account_rows, add_closed_account, add_connection, batches, connection, entries,
    fail_sign_in_answers, repair_times, sign_ins, stop_failing_sign_in_answers, stored_token,
};
use crate::storage::{
    self, ConnectionId, DATABASE_FILE, Database, NewSignIn, Opened, SignIn, SignInKind,
};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

/// A link token of the Sandbox, as its prefix says.
const LINK_TOKEN: &str = "link-sandbox-sentinel";
const PUBLIC_TOKEN: &str = "sentinel-public-token";
const ACCESS_TOKEN: &str = "sentinel-access-token";

/// How often the tasks of these tests ask the stand-in.
const EVERY: Duration = Duration::from_millis(10);

/// A time far ahead, when no sign-in of these tests expires.
const LATER: &str = "2099-01-01T00:00:00Z";

/// A time already past, when the address of a sign-in of these tests has expired.
const EXPIRED: &str = "2020-01-01T00:00:00Z";

struct Setup {
    _dir: tempfile::TempDir,
    path: PathBuf,
    database: Arc<Database>,
}

fn setup() -> Setup {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(DATABASE_FILE);
    let Opened::Ready(database) = storage::open(&path).unwrap() else {
        panic!("a new database is never newer");
    };
    Setup {
        _dir: dir,
        path,
        database: Arc::new(database),
    }
}

fn created() -> Reply {
    Reply::ok(
        fixture("link_token_create.json")
            .replace("link-token-placeholder-1", LINK_TOKEN)
            .replace("2026-12-08T10:30:00Z", LATER),
    )
}

fn waiting() -> Reply {
    Reply::ok(fixture("link_token_get_waiting.json"))
}

fn connected() -> Reply {
    Reply::ok(
        fixture("link_token_get_connected.json")
            .replace("public-token-placeholder-1", PUBLIC_TOKEN),
    )
}

fn exchanged() -> Reply {
    Reply::ok(
        fixture("item_public_token_exchange.json")
            .replace("access-token-placeholder-1", ACCESS_TOKEN),
    )
}

fn accounts() -> Reply {
    Reply::ok(fixture("accounts_get.json"))
}

fn removed() -> Reply {
    Reply::ok(fixture("item_remove.json"))
}

/// The time `milliseconds` from now, negative for a time past, as Plaid writes it.
fn from_now(milliseconds: i64) -> String {
    (jiff::Timestamp::now() + jiff::SignedDuration::from_millis(milliseconds)).to_string()
}

impl Setup {
    fn watcher(&self, fake: &Fake) -> SignIns {
        SignIns::new(
            Arc::clone(&self.database),
            Arc::new(Bank::new(Some(fake.client()))),
            EVERY,
        )
    }

    /// Stores a waiting connect sign-in that expires at `expires_at`, as a server that stopped left it.
    async fn stored(&self, expires_at: &str) -> SignIn {
        self.stored_as(LINK_TOKEN, expires_at).await
    }

    /// [`Setup::stored`] with the link token `link_token`.
    async fn stored_as(&self, link_token: &str, expires_at: &str) -> SignIn {
        let new = NewSignIn {
            kind: SignInKind::Connect,
            link_token: Secret::new(link_token.to_owned()),
            url: Secret::new("https://hosted.plaid.example/link/sentinel-address".to_owned()),
            expires_at: expires_at.parse().unwrap(),
            now: jiff::Timestamp::now(),
        };
        self.database.start_sign_in(new).await.unwrap().unwrap().0
    }

    /// Cancels `session`, as the owner's command does.
    async fn cancel(&self, session: &SignIn) {
        crate::ops::cancel_sign_in(
            &self.database,
            Caller::Owner,
            crate::ops::SignInRequest { id: session.id },
            jiff::Timestamp::now(),
        )
        .await
        .unwrap();
    }

    /// Starts another server on the same database, and checks that it asks Plaid nothing.
    async fn asks_nothing_after_a_start(&self) {
        // Served only if the server asked.
        let fake = serve(vec![waiting(), waiting()]).await;
        let watcher = self.watcher(&fake);
        watcher.resume().await;
        tokio::time::sleep(EVERY * 10).await;
        watcher.stop().await;
        assert!(fake.requests().is_empty());
    }

    /// Backs the database up now, and returns the backup.
    async fn saved(&self) -> PathBuf {
        let folder = self.path.parent().unwrap().join("saved");
        self.database
            .backup(&folder, jiff::Timestamp::now())
            .await
            .unwrap()
    }

    /// Puts another sign-in under the identifier of the stored one, as a restore can.
    fn replace_sign_in(&self) {
        rusqlite::Connection::open(&self.path)
            .unwrap()
            .execute(
                "UPDATE sign_in_sessions SET link_token = 'sentinel-replaced-link-token'",
                [],
            )
            .unwrap();
    }

    /// Restores the backup `saved`, with no Plaid keys stored.
    async fn restored(&self, saved: &std::path::Path) {
        let backups = self.path.parent().unwrap().join("backups");
        self.database
            .restore(saved, &backups, None, &[], jiff::Timestamp::now())
            .await
            .unwrap();
    }

    /// Waits until the sign-ins stored are `expected`, for at most 10 seconds.
    async fn until(&self, expected: &[(&str, bool)]) {
        let expected: Vec<(String, bool)> = expected
            .iter()
            .map(|(state, held)| ((*state).to_owned(), *held))
            .collect();
        for _ in 0..1000 {
            if sign_ins(&self.path) == expected {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(sign_ins(&self.path), expected);
    }
}

/// Waits until the stand-in received `count` requests, for at most 10 seconds.
async fn calls(fake: &Fake, count: usize) {
    for _ in 0..1000 {
        if fake.received() >= count {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(fake.received(), count);
}

/// The paths of the requests the stand-in received.
fn paths(fake: Fake) -> Vec<String> {
    fake.requests()
        .into_iter()
        .map(|request| request.path)
        .collect()
}

#[tokio::test]
async fn a_sign_in_finishes_on_the_server_with_no_command_attached() {
    let (captured, _guard) = capture();

    let setup = setup();
    let fake = serve(vec![
        created(),
        waiting(),
        connected(),
        exchanged(),
        accounts(),
    ])
    .await;
    let watcher = setup.watcher(&fake);
    let bank = Bank::new(Some(fake.client()));
    let started = connect_bank(
        &setup.database,
        Caller::Owner,
        ConnectBankRequest {},
        &bank,
        &watcher,
        jiff::Timestamp::now(),
    )
    .await
    .unwrap();
    // The command ends here; the server carries the sign-in on.
    let shown = format!("{started:?}");
    setup.until(&[("finished", false)]).await;
    watcher.stop().await;
    assert_eq!(
        batches(&setup.path),
        [StoredBatch {
            actor: "owner".to_owned(),
            operation: "connect_bank".to_owned()
        }]
    );
    assert_eq!(
        entries(&setup.path).len(),
        3,
        "the connection and its two accounts"
    );
    let requests = fake.requests();
    let called: Vec<&str> = requests
        .iter()
        .map(|request| request.path.as_str())
        .collect();
    assert_eq!(
        called,
        [
            "/link/token/create",
            "/link/token/get",
            "/link/token/get",
            "/item/public_token/exchange",
            "/accounts/get"
        ]
    );
    assert_eq!(requests[1].body["link_token"], LINK_TOKEN);
    assert_eq!(requests[3].body["public_token"], PUBLIC_TOKEN);
    assert_eq!(requests[4].body["access_token"], ACCESS_TOKEN);
    let logged = captured.text();
    assert!(logged.contains("a bank connection was stored"), "{logged}");
    let journal = format!("{:?}", entries(&setup.path));
    for printed in [shown, logged, journal] {
        assert!(!printed.contains("sentinel"), "{printed}");
    }
}

#[tokio::test]
async fn a_sign_in_whose_accounts_match_closed_ones_waits_for_the_owner_s_answers() {
    let setup = setup();
    add_closed_account(&setup.path, "Old checking", "Placeholder Bank", "0000");
    let fake = serve(vec![connected(), exchanged(), accounts()]).await;
    let watcher = setup.watcher(&fake);
    setup.stored(LATER).await;
    watcher.resume().await;
    setup.until(&[("answering", true)]).await;
    watcher.stop().await;
    assert!(batches(&setup.path).is_empty());
    assert_eq!(
        paths(fake),
        [
            "/link/token/get",
            "/item/public_token/exchange",
            "/accounts/get"
        ]
    );
}

#[tokio::test]
async fn a_server_that_starts_again_resumes_an_answering_sign_in_and_finishes_it() {
    let setup = setup();
    let session = setup.stored(LATER).await;
    let held = storage::HeldConnection {
        access_token: Secret::new(ACCESS_TOKEN.to_owned()),
        provider_item: "item-placeholder-1".to_owned(),
    };
    assert!(
        setup
            .database
            .sign_in_answered(session.id, held)
            .await
            .unwrap()
            .unwrap()
    );
    let fake = serve(vec![Reply::status(500, "{}"), accounts()]).await;
    let watcher = setup.watcher(&fake);
    watcher.resume().await;
    setup.until(&[("finished", false)]).await;
    watcher.stop().await;
    assert_eq!(paths(fake), ["/accounts/get", "/accounts/get"]);
}

#[tokio::test]
async fn a_stored_connection_is_never_exchanged_twice_when_storing_it_fails() {
    let setup = setup();
    add_closed_account(&setup.path, "Old checking", "Placeholder Bank", "0000");
    fail_sign_in_answers(&setup.path);
    let fake = serve(vec![connected(), exchanged(), accounts()]).await;
    let watcher = setup.watcher(&fake);
    setup.stored(LATER).await;
    watcher.resume().await;
    // Let a few steps fail to store the exchanged connection.
    tokio::time::sleep(EVERY * 10).await;
    assert_eq!(sign_ins(&setup.path), [("waiting".to_owned(), false)]);
    stop_failing_sign_in_answers(&setup.path);
    setup.until(&[("answering", true)]).await;
    watcher.stop().await;
    assert_eq!(
        paths(fake),
        [
            "/link/token/get",
            "/item/public_token/exchange",
            "/accounts/get"
        ]
    );
}

#[tokio::test]
async fn a_sign_in_past_its_expiry_that_plaid_does_not_report_finished_ends_as_expired() {
    let setup = setup();
    let fake = serve(vec![waiting()]).await;
    let watcher = setup.watcher(&fake);
    setup.stored(EXPIRED).await;
    watcher.resume().await;
    setup.until(&[("expired", false)]).await;
    watcher.stop().await;
    assert_eq!(paths(fake), ["/link/token/get"]);
}

#[tokio::test]
async fn a_finished_connect_read_after_its_expiry_is_exchanged_and_stored() {
    let setup = setup();
    let fake = serve(vec![connected(), exchanged(), accounts()]).await;
    let watcher = setup.watcher(&fake);
    setup.stored(EXPIRED).await;
    watcher.resume().await;
    setup.until(&[("finished", false)]).await;
    watcher.stop().await;
    assert_eq!(
        paths(fake),
        [
            "/link/token/get",
            "/item/public_token/exchange",
            "/accounts/get"
        ]
    );
}

#[tokio::test]
async fn a_sign_in_past_its_expiry_that_plaid_cannot_answer_is_asked_again() {
    let setup = setup();
    let fake = serve(vec![
        Reply::status(500, "{}"),
        // A key Plaid refuses says nothing about the sign-in, though its status is 400 too.
        Reply::status(400, fixture("error_invalid_api_keys.json")),
        connected(),
        exchanged(),
        accounts(),
    ])
    .await;
    let watcher = setup.watcher(&fake);
    setup.stored(&from_now(-1000)).await;
    watcher.resume().await;
    setup.until(&[("finished", false)]).await;
    watcher.stop().await;
    assert_eq!(paths(fake).len(), 5);
}

#[tokio::test]
async fn a_sign_in_past_its_expiry_whose_link_token_plaid_refuses_ends_as_expired() {
    let setup = setup();
    let fake = serve(vec![Reply::status(
        400,
        fixture("error_invalid_link_token.json"),
    )])
    .await;
    let watcher = setup.watcher(&fake);
    setup.stored(&from_now(-1000)).await;
    watcher.resume().await;
    setup.until(&[("expired", false)]).await;
    watcher.stop().await;
    assert_eq!(paths(fake), ["/link/token/get"]);
}

#[tokio::test]
async fn a_sign_in_plaid_still_cannot_answer_when_it_no_longer_keeps_the_result_ends_as_expired() {
    let setup = setup();
    let fake = serve(vec![Reply::status(500, "{}")]).await;
    let watcher = setup.watcher(&fake);
    setup.stored(EXPIRED).await;
    watcher.resume().await;
    setup.until(&[("expired", false)]).await;
    watcher.stop().await;
    assert_eq!(paths(fake), ["/link/token/get"]);
}

#[tokio::test]
async fn a_cancel_of_a_connect_that_plaid_reports_finished_removes_its_connection_at_plaid() {
    let setup = setup();
    let fake = serve(vec![connected(), exchanged(), removed()]).await;
    let watcher = setup.watcher(&fake);
    let session = setup.stored(LATER).await;
    setup.cancel(&session).await;
    watcher.watch(session);
    calls(&fake, 3).await;
    watcher.stop().await;
    assert_eq!(sign_ins(&setup.path), [("cancelled".to_owned(), false)]);
    let requests = fake.requests();
    let called: Vec<&str> = requests
        .iter()
        .map(|request| request.path.as_str())
        .collect();
    assert_eq!(
        called,
        [
            "/link/token/get",
            "/item/public_token/exchange",
            "/item/remove"
        ]
    );
    assert_eq!(requests[2].body["access_token"], ACCESS_TOKEN);
}

#[tokio::test]
async fn a_connect_finished_at_plaid_long_after_its_cancel_is_removed_at_plaid() {
    let setup = setup();
    let fake = serve(vec![
        waiting(),
        waiting(),
        Reply::status(500, "{}"),
        connected(),
        exchanged(),
        removed(),
    ])
    .await;
    let watcher = setup.watcher(&fake);
    let session = setup.stored(LATER).await;
    setup.cancel(&session).await;
    watcher.watch(session);
    calls(&fake, 6).await;
    watcher.stop().await;
    assert_eq!(sign_ins(&setup.path), [("cancelled".to_owned(), false)]);
    assert_eq!(
        paths(fake)[3..],
        [
            "/link/token/get",
            "/item/public_token/exchange",
            "/item/remove"
        ]
    );
}

#[tokio::test]
async fn a_server_that_starts_again_removes_the_connection_of_a_connect_cancelled_before_the_stop()
{
    let setup = setup();
    let fake = serve(vec![connected(), exchanged(), removed()]).await;
    let watcher = setup.watcher(&fake);
    let session = setup.stored(&from_now(-1000)).await;
    setup.cancel(&session).await;
    watcher.resume().await;
    calls(&fake, 3).await;
    watcher.stop().await;
    assert_eq!(sign_ins(&setup.path), [("cancelled".to_owned(), false)]);
    assert_eq!(
        paths(fake),
        [
            "/link/token/get",
            "/item/public_token/exchange",
            "/item/remove"
        ]
    );
}

#[tokio::test]
async fn a_finished_connect_whose_row_a_restore_replaced_is_removed_at_plaid() {
    let setup = setup();
    let fake = serve(vec![connected(), exchanged(), removed()]).await;
    let watcher = setup.watcher(&fake);
    // The restored database holds another waiting sign-in under the same identifier.
    let other = setup.stored(LATER).await;
    let session = SignIn {
        link_token: Secret::new("sentinel-replaced-link-token".to_owned()),
        ..other
    };
    watcher.watch(session);
    calls(&fake, 3).await;
    watcher.stop().await;
    assert_eq!(sign_ins(&setup.path), [("waiting".to_owned(), false)]);
    assert_eq!(paths(fake)[2], "/item/remove");
}

#[tokio::test]
async fn a_cancelled_connect_whose_public_token_plaid_refuses_ends_after_one_exchange() {
    let setup = setup();
    let fake = serve(vec![
        connected(),
        Reply::status(400, fixture("error_invalid_public_token.json")),
        // Served only if the refused exchange were tried again.
        connected(),
        exchanged(),
        removed(),
    ])
    .await;
    let watcher = setup.watcher(&fake);
    let session = setup.stored(LATER).await;
    setup.cancel(&session).await;
    watcher.watch(session);
    calls(&fake, 2).await;
    tokio::time::sleep(EVERY * 10).await;
    watcher.stop().await;
    assert_eq!(
        paths(fake),
        ["/link/token/get", "/item/public_token/exchange"]
    );
    setup.asks_nothing_after_a_start().await;
}

#[tokio::test]
async fn a_connection_dropped_after_its_exchange_is_removed_at_plaid_and_a_failed_removal_is_tried_again()
 {
    let (captured, _guard) = capture();

    let setup = setup();
    fail_sign_in_answers(&setup.path);
    let fake = serve(vec![
        connected(),
        exchanged(),
        Reply::status(500, "{}"),
        removed(),
    ])
    .await;
    let watcher = setup.watcher(&fake);
    let session = setup.stored(LATER).await;
    watcher.resume().await;
    calls(&fake, 2).await;
    // Let a few steps fail to store the exchanged connection, then end the sign-in before it is stored.
    tokio::time::sleep(EVERY * 5).await;
    setup
        .database
        .end_sign_in(
            session.id,
            storage::Ending::Cancelled,
            jiff::Timestamp::now(),
        )
        .await
        .unwrap()
        .unwrap();
    stop_failing_sign_in_answers(&setup.path);
    calls(&fake, 4).await;
    watcher.stop().await;
    assert_eq!(sign_ins(&setup.path), [("cancelled".to_owned(), false)]);
    let requests = fake.requests();
    let called: Vec<&str> = requests
        .iter()
        .map(|request| request.path.as_str())
        .collect();
    assert_eq!(
        called,
        [
            "/link/token/get",
            "/item/public_token/exchange",
            "/item/remove",
            "/item/remove"
        ]
    );
    assert_eq!(requests[3].body["access_token"], ACCESS_TOKEN);
    let logged = captured.text();
    assert!(
        logged.contains("the connection was removed at Plaid"),
        "{logged}"
    );
    assert!(!logged.contains("sentinel"), "{logged}");
}

#[tokio::test]
async fn a_sign_in_the_owner_left_or_that_plaid_cannot_answer_keeps_waiting() {
    let setup = setup();
    let fake = serve(vec![
        waiting(),
        Reply::ok(fixture("link_token_get_exited.json")),
        Reply::status(500, "{}"),
        Reply::status(400, fixture("error_invalid_api_keys.json")),
        connected(),
        Reply::status(500, "{}"),
        connected(),
        exchanged(),
        accounts(),
    ])
    .await;
    let watcher = setup.watcher(&fake);
    setup.stored(LATER).await;
    watcher.resume().await;
    setup.until(&[("finished", false)]).await;
    watcher.stop().await;
    let called = paths(fake);
    assert_eq!(called.len(), 9);
    assert_eq!(
        called[5..],
        [
            "/item/public_token/exchange",
            "/link/token/get",
            "/item/public_token/exchange",
            "/accounts/get"
        ]
    );
}

#[tokio::test]
async fn a_finished_connect_whose_public_token_plaid_refuses_ends_after_one_exchange() {
    let (captured, _guard) = capture();

    let setup = setup();
    let fake = serve(vec![
        connected(),
        Reply::status(400, fixture("error_invalid_public_token.json")),
        // Served only if the refused exchange were tried again.
        connected(),
        exchanged(),
        accounts(),
    ])
    .await;
    let watcher = setup.watcher(&fake);
    setup.stored(LATER).await;
    watcher.resume().await;
    setup.until(&[("expired", false)]).await;
    // A few more steps would run here if the sign-in were still watched.
    tokio::time::sleep(EVERY * 10).await;
    watcher.stop().await;
    assert_eq!(
        paths(fake),
        ["/link/token/get", "/item/public_token/exchange"]
    );
    let logged = captured.text();
    assert!(!logged.contains("sentinel"), "{logged}");
    assert!(!logged.contains("hosted.plaid.example"), "{logged}");
    assert!(logged.contains("bagang bank connect"), "{logged}");
    // Plaid refuses a public token that expired, that is not valid, or that belongs to another environment than the keys.
    assert!(logged.contains("expired after the 30 minutes"), "{logged}");
    assert!(logged.contains("is not valid"), "{logged}");
    assert!(logged.contains("another Plaid environment"), "{logged}");
    assert!(!logged.contains("as it came after"), "{logged}");
}

#[tokio::test]
async fn a_finished_connect_whose_exchange_plaid_refuses_with_another_code_is_exchanged_again() {
    let setup = setup();
    let fake = serve(vec![
        connected(),
        Reply::status(400, fixture("error_invalid_api_keys.json")),
        connected(),
        exchanged(),
        accounts(),
    ])
    .await;
    let watcher = setup.watcher(&fake);
    setup.stored(LATER).await;
    watcher.resume().await;
    setup.until(&[("finished", false)]).await;
    watcher.stop().await;
    assert_eq!(
        paths(fake),
        [
            "/link/token/get",
            "/item/public_token/exchange",
            "/link/token/get",
            "/item/public_token/exchange",
            "/accounts/get"
        ]
    );
}

#[tokio::test]
async fn a_cancelled_connect_past_its_expiry_is_read_once_and_no_longer_watched() {
    let setup = setup();
    // The replies after the first are served only if the sign-in were still watched.
    let fake = serve(vec![waiting(), waiting(), waiting()]).await;
    let watcher = setup.watcher(&fake);
    let session = setup.stored(&from_now(-1000)).await;
    setup.cancel(&session).await;
    watcher.watch(session);
    calls(&fake, 1).await;
    // A few more steps would run here if the sign-in were still watched.
    tokio::time::sleep(EVERY * 10).await;
    watcher.stop().await;
    assert_eq!(paths(fake), ["/link/token/get"]);
    assert_eq!(sign_ins(&setup.path), [("cancelled".to_owned(), false)]);
    setup.asks_nothing_after_a_start().await;
}

#[tokio::test]
async fn a_cancelled_repair_is_no_longer_watched() {
    let setup = setup();
    let connection = add_connection(&setup.path, "item-old", ACCESS_TOKEN);
    // Served only if the repair were still watched.
    let fake = serve(vec![waiting(), waiting()]).await;
    let watcher = setup.watcher(&fake);
    let session = setup.repairing(connection, LATER).await;
    setup.cancel(&session).await;
    watcher.watch(session);
    tokio::time::sleep(EVERY * 10).await;
    watcher.stop().await;
    assert!(fake.requests().is_empty());
}

#[tokio::test]
async fn a_server_that_starts_again_never_asks_about_a_connect_a_restore_cancelled() {
    let setup = setup();
    let session = setup.stored(LATER).await;
    let folder = setup.path.parent().unwrap();
    let saved = setup
        .database
        .backup(&folder.join("saved"), jiff::Timestamp::now())
        .await
        .unwrap();
    // The backup holds the sign-in open. It ended here, as a restore is refused while one is open.
    setup
        .database
        .end_sign_in(session.id, storage::Ending::Expired, jiff::Timestamp::now())
        .await
        .unwrap()
        .unwrap();
    setup
        .database
        .restore(
            &saved,
            &folder.join("backups"),
            None,
            &[],
            jiff::Timestamp::now(),
        )
        .await
        .unwrap();
    // Served only if the engine asked about it.
    let fake = serve(vec![connected(), exchanged(), removed()]).await;
    let watcher = setup.watcher(&fake);
    watcher.resume().await;
    tokio::time::sleep(EVERY * 10).await;
    watcher.stop().await;
    // The replaced database may hold the connection, so the engine does not remove it at Plaid.
    assert_eq!(sign_ins(&setup.path), [("cancelled".to_owned(), false)]);
    assert!(fake.requests().is_empty());
}

#[tokio::test]
async fn a_watched_sign_in_with_no_plaid_keys_waits_and_stops_with_the_server() {
    let setup = setup();
    let watcher = SignIns::new(
        Arc::clone(&setup.database),
        Arc::new(Bank::default()),
        EVERY,
    );
    setup.stored(EXPIRED).await;
    watcher.resume().await;
    tokio::time::sleep(EVERY * 5).await;
    tokio::time::timeout(Duration::from_secs(1), watcher.stop())
        .await
        .unwrap();
    assert_eq!(sign_ins(&setup.path), [("waiting".to_owned(), false)]);
}

#[tokio::test]
async fn a_server_with_no_open_sign_in_watches_nothing() {
    let setup = setup();
    let fake = serve(vec![]).await;
    let watcher = setup.watcher(&fake);
    watcher.resume().await;
    watcher.stop().await;
    assert!(fake.requests().is_empty());
}

impl Setup {
    /// Stores a waiting repair sign-in of `connection` that expires at `expires_at`.
    async fn repairing(&self, connection: storage::ConnectionId, expires_at: &str) -> SignIn {
        let new = NewSignIn {
            kind: SignInKind::Repair(connection),
            link_token: Secret::new(LINK_TOKEN.to_owned()),
            url: Secret::new("https://hosted.plaid.example/link/sentinel-address".to_owned()),
            expires_at: expires_at.parse().unwrap(),
            now: jiff::Timestamp::now(),
        };
        self.database.start_sign_in(new).await.unwrap().unwrap().0
    }

    /// Stores a connection that needs a repair.
    async fn broken_connection(&self) -> ConnectionId {
        let connection = add_connection(&self.path, "item-old", ACCESS_TOKEN);
        self.database
            .record_repair_needed(
                connection,
                "needs repair".to_owned(),
                jiff::Timestamp::now(),
            )
            .await
            .unwrap()
            .unwrap();
        connection
    }
}

#[tokio::test]
async fn a_repair_finishes_on_the_server_with_no_exchange_and_keeps_the_token() {
    let setup = setup();
    let connection = add_connection(&setup.path, "item-old", ACCESS_TOKEN);
    setup
        .database
        .record_repair_needed(
            connection,
            "needs repair".to_owned(),
            jiff::Timestamp::now(),
        )
        .await
        .unwrap()
        .unwrap();
    // A finished update-mode session may still carry a public token; it is never exchanged.
    let fake = serve(vec![waiting(), connected()]).await;
    let watcher = setup.watcher(&fake);
    let session = setup.repairing(connection, LATER).await;
    watcher.watch(session);
    setup.until(&[("finished", false)]).await;
    watcher.stop().await;
    assert_eq!(paths(fake), ["/link/token/get", "/link/token/get"]);
    assert_eq!(
        batches(&setup.path)[1],
        StoredBatch {
            actor: "owner".to_owned(),
            operation: "repair_connection".to_owned()
        }
    );
    let (needed, repaired) = repair_times(&setup.path, connection);
    assert_eq!(needed, None);
    assert!(repaired.is_some());
    assert_eq!(
        stored_token(&setup.path, connection),
        (ACCESS_TOKEN.to_owned(), "item-old".to_owned(), 1)
    );
    assert!(!format!("{:?}", entries(&setup.path)).contains("sentinel"));
}

#[tokio::test]
async fn a_repair_plaid_reports_finished_with_no_public_token_is_finished() {
    let mut ended = Vec::new();
    for (name, answer) in successes_without_a_token() {
        let (captured, _guard) = capture();
        let setup = setup();
        let connection = setup.broken_connection().await;
        let fake = serve_by_path(vec![("/link/token/get", Reply::ok(answer))]).await;
        let watcher = setup.watcher(&fake);
        let session = setup.repairing(connection, LATER).await;
        watcher.watch(session);
        for _ in 0..500 {
            if sign_ins(&setup.path)[0].0 != "waiting" {
                break;
            }
            tokio::time::sleep(EVERY).await;
        }
        watcher.stop().await;
        assert!(
            paths(fake).iter().all(|path| path == "/link/token/get"),
            "{name}"
        );
        assert_eq!(
            stored_token(&setup.path, connection),
            (ACCESS_TOKEN.to_owned(), "item-old".to_owned(), 1),
            "{name}"
        );
        let (needed, repaired) = repair_times(&setup.path, connection);
        ended.push((
            name,
            sign_ins(&setup.path),
            needed.is_some(),
            repaired.is_some(),
        ));
        let logged = captured.text();
        assert!(
            logged.contains("a bank connection was repaired"),
            "{name}: {logged}"
        );
        assert!(!logged.contains("sentinel"), "{name}: {logged}");
        assert!(!logged.contains("Placeholder Bank"), "{name}: {logged}");
    }
    let expected: Vec<_> = successes_without_a_token()
        .into_iter()
        .map(|(name, _)| (name, vec![("finished".to_owned(), false)], false, true))
        .collect();
    assert_eq!(ended, expected);
}

#[tokio::test]
async fn a_repair_the_owner_left_is_never_finished() {
    let bank = serde_json::json!({"institution_id": "institution-placeholder-1", "name": "Placeholder Bank"});
    let left = serde_json::json!({"error": null, "metadata": {"institution": bank}});
    for ended in [
        serde_json::json!({"exit": left}),
        serde_json::json!({"on_exit": left}),
        serde_json::json!({"exit": left, "results": {"item_add_results": []}}),
        serde_json::json!({"on_exit": left, "results": {"item_add_results": []}}),
    ] {
        let (captured, _guard) = capture();
        let setup = setup();
        let connection = setup.broken_connection().await;
        let answer = Reply::ok(finished_session(ended.clone()));
        let fake = serve_by_path(vec![("/link/token/get", answer)]).await;
        let watcher = setup.watcher(&fake);
        let session = setup.repairing(connection, LATER).await;
        watcher.watch(session);
        calls(&fake, 2).await;
        watcher.stop().await;
        assert_eq!(
            sign_ins(&setup.path),
            [("waiting".to_owned(), false)],
            "{ended}"
        );
        let (needed, repaired) = repair_times(&setup.path, connection);
        assert!(needed.is_some() && repaired.is_none(), "{ended}");
        let logged = captured.text();
        // The engine writes no line about a sign-in that waits; the HTTP client's own lines show that the log is captured.
        assert!(logged.contains("hyper_util"), "{ended}: {logged}");
        assert!(!logged.contains("sentinel"), "{ended}: {logged}");
        assert!(!logged.contains("Placeholder Bank"), "{ended}: {logged}");
    }
}

#[tokio::test]
async fn a_connect_plaid_reports_both_finished_and_left_is_stored_once() {
    let bank = serde_json::json!({"institution_id": "institution-placeholder-1", "name": "Placeholder Bank"});
    for exit in ["exit", "on_exit"] {
        let (captured, _guard) = capture();
        let setup = setup();
        let mut ended = serde_json::json!({
            "results": {"item_add_results": [{"public_token": PUBLIC_TOKEN, "institution": bank}]}
        });
        ended[exit] = serde_json::json!({"error": null, "metadata": null});
        let fake = serve_by_path(vec![
            ("/link/token/get", Reply::ok(finished_session(ended))),
            ("/item/public_token/exchange", exchanged()),
            ("/accounts/get", accounts()),
        ])
        .await;
        let watcher = setup.watcher(&fake);
        setup.stored(LATER).await;
        watcher.resume().await;
        setup.until(&[("finished", false)]).await;
        watcher.stop().await;
        assert_eq!(
            paths(fake),
            [
                "/link/token/get",
                "/item/public_token/exchange",
                "/accounts/get"
            ],
            "{exit}"
        );
        assert_eq!(live_connections(&setup), 1, "{exit}");
        let logged = captured.text();
        assert!(
            logged.contains("a bank connection was stored"),
            "{exit}: {logged}"
        );
        assert!(!logged.contains("sentinel"), "{exit}: {logged}");
        assert!(!logged.contains("Placeholder Bank"), "{exit}: {logged}");
    }
}

#[tokio::test]
async fn a_connect_plaid_reports_finished_with_no_public_token_ends_at_that_answer() {
    for (name, answer) in successes_without_a_token() {
        for expires_at in [LATER, EXPIRED] {
            let (captured, _guard) = capture();
            let setup = setup();
            // Only the first answer can end the sign-in: a waiting one ends none before its address expires.
            let fake = serve(vec![
                Reply::ok(answer.clone()),
                waiting(),
                waiting(),
                waiting(),
            ])
            .await;
            let watcher = setup.watcher(&fake);
            let session = setup.stored(expires_at).await;
            watcher.resume().await;
            setup.until(&[("cancelled", false)]).await;
            watcher.stop().await;
            assert!(
                paths(fake).iter().all(|path| path == "/link/token/get"),
                "{name}"
            );
            assert!(entries(&setup.path).is_empty(), "{name}");
            assert_eq!(live_connections(&setup), 0, "{name}");
            let shown = self::answer(&setup, &session).await;
            assert_eq!(shown["error_code"], "NO_PUBLIC_TOKEN", "{name}");
            let logged = captured.text();
            assert!(logged.contains("NO_PUBLIC_TOKEN"), "{name}: {logged}");
            for text in [logged, shown.to_string()] {
                assert!(!text.contains("sentinel"), "{name}: {text}");
                assert!(!text.contains("Placeholder Bank"), "{name}: {text}");
            }
        }
    }
}

#[tokio::test]
async fn a_finished_repair_read_after_its_expiry_finishes_the_repair() {
    let setup = setup();
    let connection = add_connection(&setup.path, "item-old", ACCESS_TOKEN);
    setup
        .database
        .record_repair_needed(
            connection,
            "needs repair".to_owned(),
            jiff::Timestamp::now(),
        )
        .await
        .unwrap()
        .unwrap();
    let fake = serve(vec![Reply::ok(fixture("link_token_get_repaired.json"))]).await;
    let watcher = setup.watcher(&fake);
    let session = setup.repairing(connection, EXPIRED).await;
    watcher.watch(session);
    setup.until(&[("finished", false)]).await;
    watcher.stop().await;
    assert_eq!(paths(fake), ["/link/token/get"]);
    let (needed, repaired) = repair_times(&setup.path, connection);
    assert_eq!(needed, None);
    assert!(repaired.is_some());
}

#[tokio::test]
async fn a_repair_is_stored_with_the_time_plaid_answered_not_the_time_it_was_asked() {
    let setup = setup();
    let connection = add_connection(&setup.path, "item-old", ACCESS_TOKEN);
    let fake = serve(vec![connected().after(Duration::from_millis(500))]).await;
    let watcher = setup.watcher(&fake);
    let session = setup.repairing(connection, LATER).await;
    let asked = jiff::Timestamp::now().as_millisecond();
    watcher.watch(session);
    setup.until(&[("finished", false)]).await;
    watcher.stop().await;
    let (_, repaired) = repair_times(&setup.path, connection);
    assert!(repaired.unwrap() >= asked + 500);
}

#[tokio::test]
async fn a_repair_of_a_connection_removed_meanwhile_ends_with_no_batch() {
    let (captured, _guard) = capture();
    let setup = setup();
    let connection = add_connection(&setup.path, "item-old", ACCESS_TOKEN);
    let session = setup.repairing(connection, LATER).await;
    // Every removal path ends a waiting repair, so only a database brought back in this state, as by a restore, holds a waiting repair of a removed connection.
    rusqlite::Connection::open(&setup.path)
        .unwrap()
        .execute(
            "UPDATE provider_connections SET removed_at = ?1 WHERE id = ?2",
            rusqlite::params![jiff::Timestamp::now().as_millisecond(), connection.0],
        )
        .unwrap();
    let before = batches(&setup.path).len();
    let fake = serve(vec![Reply::ok(fixture("link_token_get_repaired.json"))]).await;
    let watcher = setup.watcher(&fake);
    watcher.watch(session);
    setup.until(&[("expired", false)]).await;
    watcher.stop().await;
    assert_eq!(batches(&setup.path).len(), before);
    assert_eq!(repair_times(&setup.path, connection), (None, None));
    let logged = captured.text();
    assert!(logged.contains("removed while it was repaired"), "{logged}");
}

#[tokio::test]
async fn a_repair_of_a_removed_connection_never_ends_another_sign_in_of_the_same_identifier() {
    let (captured, _guard) = capture();
    let setup = setup();
    let connection = add_connection(&setup.path, "item-old", ACCESS_TOKEN);
    let session = setup.repairing(connection, LATER).await;
    let other = rusqlite::Connection::open(&setup.path).unwrap();
    other
        .execute(
            "UPDATE provider_connections SET removed_at = ?1 WHERE id = ?2",
            rusqlite::params![jiff::Timestamp::now().as_millisecond(), connection.0],
        )
        .unwrap();
    // The restore has to land after the repair was found removed and before it is ended. The write lock keeps the first of those two writes from finishing while the repair is polled once, so the second is not asked for yet.
    other.execute_batch("BEGIN IMMEDIATE").unwrap();
    let mut ending = std::pin::pin!(super::repaired(
        &setup.database,
        &session,
        jiff::Timestamp::now()
    ));
    tokio::select! {
        biased;
        _ = &mut ending => panic!("the repair ended while the database was locked"),
        () = std::future::ready(()) => {}
    }
    other.execute_batch("COMMIT").unwrap();
    // Writes run in the order asked, so the first one is done when this one is.
    setup
        .database
        .record_repair_needed(
            connection,
            "needs repair".to_owned(),
            jiff::Timestamp::now(),
        )
        .await
        .unwrap()
        .unwrap();
    setup.replace_sign_in();
    ending.await;
    assert_eq!(sign_ins(&setup.path), [("waiting".to_owned(), false)]);
    // The sign-in under the identifier was not ended, so no line says that the repair ended.
    let logged = captured.text();
    assert!(
        !logged.contains("removed while it was repaired"),
        "{logged}"
    );
}

#[tokio::test]
async fn no_token_or_key_appears_in_a_log_line_answer_or_error_of_a_repair_or_a_removal() {
    let (captured, _guard) = capture();

    let setup = setup();
    let connection = add_connection(&setup.path, "item-old", ACCESS_TOKEN);
    let request = || crate::ops::RepairConnectionRequest { connection };
    let mut printed = Vec::new();
    let unreachable = Fake::unreachable().await;
    let watcher = setup.watcher(&unreachable);
    let error = crate::ops::repair_connection(
        &setup.database,
        Caller::Owner,
        request(),
        &Bank::new(Some(unreachable.client())),
        &watcher,
        jiff::Timestamp::now(),
    )
    .await
    .unwrap_err();
    printed.push(format!("{error} {error:?}"));
    watcher.stop().await;

    let fake = serve(vec![created(), Reply::status(500, "{}"), connected()]).await;
    let watcher = setup.watcher(&fake);
    let started = crate::ops::repair_connection(
        &setup.database,
        Caller::Owner,
        request(),
        &Bank::new(Some(fake.client())),
        &watcher,
        jiff::Timestamp::now(),
    )
    .await
    .unwrap();
    printed.push(format!("{started:?}"));
    setup.until(&[("finished", false)]).await;
    watcher.stop().await;
    assert_eq!(fake.requests().len(), 3);

    let fake = serve(vec![
        Reply::status(400, fixture("error_invalid_api_keys.json")),
        removed(),
    ])
    .await;
    let bank = Bank::new(Some(fake.client()));
    let check = crate::ops::CheckRemovalRequest { connection };
    let shown = crate::ops::check_remove_connection(&setup.database, Caller::Owner, check)
        .await
        .unwrap();
    let remove = || crate::ops::RemoveConnectionRequest {
        connection,
        shown: shown.clone(),
    };
    let error = crate::ops::remove_connection(
        &setup.database,
        Caller::Owner,
        remove(),
        &bank,
        jiff::Timestamp::now(),
    )
    .await
    .unwrap_err();
    printed.push(format!("{error} {error:?}"));
    let removed = crate::ops::remove_connection(
        &setup.database,
        Caller::Owner,
        remove(),
        &bank,
        jiff::Timestamp::now(),
    )
    .await
    .unwrap();
    printed.push(format!("{removed:?}"));
    let logged = captured.text();
    assert!(
        logged.contains("a bank connection was repaired"),
        "{logged}"
    );
    printed.push(logged);
    printed.push(format!("{:?}", entries(&setup.path)));
    for printed in printed {
        assert!(!printed.contains("sentinel"), "{printed}");
    }
}

/// The access tokens kept until Plaid removed their connections.
fn to_remove(path: &std::path::Path) -> Vec<String> {
    let conn = rusqlite::Connection::open(path).unwrap();
    let mut statement = conn
        .prepare("SELECT access_token FROM connections_to_remove")
        .unwrap();
    statement
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

#[tokio::test]
async fn a_connect_cancelled_before_a_backup_is_still_removed_at_plaid_after_a_restore() {
    let setup = setup();
    let session = setup.stored(LATER).await;
    setup.cancel(&session).await;
    let folder = setup.path.parent().unwrap();
    let saved = setup
        .database
        .backup(&folder.join("saved"), jiff::Timestamp::now())
        .await
        .unwrap();
    // A key made after the backup is carried over as removed, so the restore writes a batch of its own.
    crate::ops::create_key(
        &setup.database,
        Caller::Owner,
        crate::ops::CreateKeyRequest {
            name: "later".to_owned(),
            kind: crate::storage::KeyKind::Full,
        },
        jiff::Timestamp::now(),
    )
    .await
    .unwrap();
    setup
        .database
        .restore(
            &saved,
            &folder.join("backups"),
            None,
            &[],
            jiff::Timestamp::now(),
        )
        .await
        .unwrap();
    assert!(
        batches(&setup.path)
            .iter()
            .any(|batch| batch.operation == "restore")
    );
    let fake = serve(vec![connected(), exchanged(), removed()]).await;
    let watcher = setup.watcher(&fake);
    watcher.resume().await;
    calls(&fake, 3).await;
    watcher.stop().await;
    assert_eq!(
        paths(fake),
        [
            "/link/token/get",
            "/item/public_token/exchange",
            "/item/remove"
        ]
    );
}

#[tokio::test]
async fn a_removal_that_failed_before_a_stop_is_tried_again_when_the_server_starts() {
    let (captured, _guard) = capture();
    let setup = setup();
    let fake = serve(vec![connected(), exchanged(), Reply::status(500, "{}")]).await;
    let watcher = setup.watcher(&fake);
    let session = setup.stored(LATER).await;
    setup.cancel(&session).await;
    watcher.watch(session);
    calls(&fake, 3).await;
    watcher.stop().await;
    assert_eq!(to_remove(&setup.path), [ACCESS_TOKEN]);

    // The second reply is served only if the removal were tried again after it succeeded.
    let fake = serve(vec![removed(), removed()]).await;
    let watcher = setup.watcher(&fake);
    watcher.resume().await;
    calls(&fake, 1).await;
    tokio::time::sleep(EVERY * 10).await;
    watcher.stop().await;
    let requests = fake.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].path, "/item/remove");
    assert_eq!(requests[0].body["access_token"], ACCESS_TOKEN);
    assert!(to_remove(&setup.path).is_empty());
    let logged = captured.text();
    assert!(
        logged.contains("the connection was removed at Plaid"),
        "{logged}"
    );
    assert!(!logged.contains("sentinel"), "{logged}");
}

#[tokio::test]
async fn a_server_that_starts_again_asks_nothing_about_a_cancelled_connect_already_removed() {
    let setup = setup();
    let fake = serve(vec![connected(), exchanged(), removed()]).await;
    let watcher = setup.watcher(&fake);
    let session = setup.stored(LATER).await;
    setup.cancel(&session).await;
    watcher.watch(session);
    calls(&fake, 3).await;
    watcher.stop().await;

    // Served only if the engine asked again.
    let fake = serve(vec![waiting(), waiting()]).await;
    let watcher = setup.watcher(&fake);
    watcher.resume().await;
    tokio::time::sleep(EVERY * 10).await;
    watcher.stop().await;
    assert!(fake.requests().is_empty());
}

#[tokio::test]
async fn a_sign_in_ended_because_plaid_s_answer_could_not_be_read_is_not_logged_as_tried_again() {
    for cancelled in [false, true] {
        let (captured, _guard) = capture();
        let setup = setup();
        let fake = serve(vec![Reply::status(500, "{}")]).await;
        let watcher = setup.watcher(&fake);
        let session = setup.stored(EXPIRED).await;
        if cancelled {
            setup.cancel(&session).await;
        }
        watcher.watch(session);
        calls(&fake, 1).await;
        tokio::time::sleep(EVERY * 5).await;
        watcher.stop().await;
        let state = if cancelled { "cancelled" } else { "expired" };
        assert_eq!(sign_ins(&setup.path), [(state.to_owned(), false)]);
        let logged = captured.text();
        assert!(!logged.contains("tried again"), "{logged}");
        assert!(logged.contains("could not be read"), "{logged}");
        assert!(!logged.contains("sentinel"), "{logged}");
    }
}

#[tokio::test]
async fn an_exchanged_connection_is_never_stored_in_another_sign_in_of_the_same_identifier() {
    for removal in [removed(), invalid_access_token()] {
        let (captured, _guard) = capture();
        let setup = setup();
        fail_sign_in_answers(&setup.path);
        let fake = serve(vec![connected(), exchanged(), removal, removed()]).await;
        let watcher = setup.watcher(&fake);
        setup.stored(LATER).await;
        watcher.resume().await;
        calls(&fake, 2).await;
        // Let a few steps fail to store the exchanged connection, then put another sign-in under its identifier, as a restore does.
        tokio::time::sleep(EVERY * 5).await;
        setup.replace_sign_in();
        stop_failing_sign_in_answers(&setup.path);
        calls(&fake, 3).await;
        watcher.stop().await;
        assert_eq!(sign_ins(&setup.path), [("waiting".to_owned(), false)]);
        assert_eq!(paths(fake)[2], "/item/remove");
        let logged = captured.text();
        assert!(logged.contains("never stored"), "{logged}");
        assert!(!logged.contains("sign-in ended"), "{logged}");
        assert!(!logged.contains("sentinel"), "{logged}");
    }
}

#[tokio::test]
async fn a_connect_ends_only_its_own_sign_in_and_logs_an_end_only_then() {
    let slow = Duration::from_millis(500);
    // What happens to the sign-in while Plaid answers, and the state that then leaves it in.
    for (meanwhile, left) in [
        (None, None),
        (Some("replaced"), Some("waiting")),
        (Some("cancelled"), Some("cancelled")),
    ] {
        let refused = Reply::status(400, fixture("error_invalid_public_token.json"));
        let limit = at_trial_limit();
        // The state the engine ends it in, the line that says so, and the notice that is written however it ended.
        for (expires_at, replies, ended, end, notice) in [
            (
                EXPIRED,
                vec![waiting().after(slow)],
                "expired",
                "a bank sign-in expired",
                None,
            ),
            (
                EXPIRED,
                vec![Reply::status(500, "{}").after(slow)],
                "expired",
                "so the sign-in ended",
                Some("Plaid may still hold a connection"),
            ),
            (
                LATER,
                vec![connected(), refused.after(slow)],
                "expired",
                "The sign-in ended with no connection",
                Some("cannot remove a connection Plaid may have made"),
            ),
            (
                LATER,
                vec![connected(), limit.after(slow)],
                "cancelled",
                "The sign-in ended, and the exchange",
                Some("connection limit of Plaid's Trial plan"),
            ),
        ] {
            let (captured, _guard) = capture();
            let setup = setup();
            let asked = replies.len();
            let fake = serve(replies).await;
            let watcher = setup.watcher(&fake);
            let session = setup.stored(expires_at).await;
            watcher.resume().await;
            calls(&fake, asked).await;
            match meanwhile {
                Some("replaced") => setup.replace_sign_in(),
                Some(_) => setup.cancel(&session).await,
                None => {}
            }
            watcher.stop().await;
            let state = left.unwrap_or(ended);
            assert_eq!(sign_ins(&setup.path), [(state.to_owned(), false)]);
            let logged = captured.text();
            assert_eq!(logged.contains(end), meanwhile.is_none(), "{end}: {logged}");
            if let Some(notice) = notice {
                assert!(logged.contains(notice), "{notice}: {logged}");
            }
            assert!(!logged.contains("sentinel"), "{logged}");
        }
    }
}

#[tokio::test]
async fn a_sign_in_replaced_at_a_connected_bank_is_not_logged_as_refused() {
    let (captured, _guard) = capture();
    let setup = setup();
    setup.connected_bank().await;
    let fake = serve(vec![
        connected().after(Duration::from_millis(500)),
        healthy(),
    ])
    .await;
    let watcher = setup.watcher(&fake);
    setup.stored_as(SECOND_LINK_TOKEN, LATER).await;
    watcher.resume().await;
    calls(&fake, 1).await;
    setup.replace_sign_in();
    watcher.stop().await;
    assert_eq!(
        sign_ins(&setup.path),
        [
            ("finished".to_owned(), false),
            ("waiting".to_owned(), false)
        ]
    );
    let logged = captured.text();
    assert!(!logged.contains("was refused"), "{logged}");
    assert!(logged.contains("never exchanged"), "{logged}");
    assert!(!logged.contains("sentinel"), "{logged}");
}

#[tokio::test]
async fn a_sign_in_replaced_before_a_step_is_not_logged_as_ended() {
    let (captured, _guard) = capture();
    let setup = setup();
    let fake = serve(vec![Reply::status(500, "{}")]).await;
    let watcher = setup.watcher(&fake);
    let session = setup.stored(EXPIRED).await;
    setup.replace_sign_in();
    watcher.watch(session);
    calls(&fake, 1).await;
    tokio::time::sleep(EVERY * 5).await;
    watcher.stop().await;
    assert_eq!(sign_ins(&setup.path), [("waiting".to_owned(), false)]);
    let logged = captured.text();
    assert!(!logged.contains("the sign-in ended"), "{logged}");
    assert!(
        logged.contains("Plaid may still hold a connection"),
        "{logged}"
    );
    assert!(!logged.contains("sentinel"), "{logged}");
}

#[tokio::test]
async fn a_finished_repair_never_finishes_another_sign_in_of_the_same_identifier() {
    let setup = setup();
    let connection = add_connection(&setup.path, "item-1", ACCESS_TOKEN);
    let repaired = Reply::ok(fixture("link_token_get_repaired.json"));
    let fake = serve(vec![repaired.after(Duration::from_millis(500))]).await;
    let watcher = setup.watcher(&fake);
    setup.repairing(connection, LATER).await;
    let before = batches(&setup.path).len();
    watcher.resume().await;
    calls(&fake, 1).await;
    setup.replace_sign_in();
    watcher.stop().await;
    assert_eq!(sign_ins(&setup.path), [("waiting".to_owned(), false)]);
    assert_eq!(batches(&setup.path).len(), before);
}

#[tokio::test]
async fn a_removal_plaid_refuses_for_an_invalid_access_token_is_not_tried_again() {
    let (captured, _guard) = capture();
    let setup = setup();
    let fake = serve(vec![
        connected(),
        exchanged(),
        Reply::status(
            400,
            fixture("error_invalid_public_token.json")
                .replace("INVALID_PUBLIC_TOKEN", "INVALID_ACCESS_TOKEN"),
        ),
        // Served only if the refused removal were tried again.
        removed(),
        removed(),
    ])
    .await;
    let watcher = setup.watcher(&fake);
    let session = setup.stored(LATER).await;
    setup.cancel(&session).await;
    watcher.watch(session);
    calls(&fake, 3).await;
    tokio::time::sleep(EVERY * 10).await;
    watcher.stop().await;
    assert_eq!(
        paths(fake),
        [
            "/link/token/get",
            "/item/public_token/exchange",
            "/item/remove"
        ]
    );
    assert!(to_remove(&setup.path).is_empty());
    let logged = captured.text();
    assert!(logged.contains("INVALID_ACCESS_TOKEN"), "{logged}");
    assert!(!logged.contains("tried again"), "{logged}");
    assert!(!logged.contains("sentinel"), "{logged}");
}

/// Keys of Plaid's Production environment; the stand-in's own client is of the Sandbox.
fn production_keys() -> crate::key_file::PlaidKeys {
    crate::key_file::PlaidKeys {
        environment: Environment::Production,
        client_id: Secret::new("sentinel-other-id".to_owned()),
        secret: Secret::new("sentinel-other-secret".to_owned()),
    }
}

/// Plaid's refusal of an access token that is not valid.
fn invalid_access_token() -> Reply {
    Reply::status(
        400,
        fixture("error_invalid_public_token.json")
            .replace("INVALID_PUBLIC_TOKEN", "INVALID_ACCESS_TOKEN"),
    )
}

impl Setup {
    /// Stores `production_keys`, which Plaid accepts if it is asked, and returns the answer and how many requests Plaid received.
    async fn store_production_keys(&self) -> (Result<Environment, crate::ops::OpError>, usize) {
        let fake = serve(vec![created()]).await;
        let answer = self.store_production_keys_in(&Bank::default(), &fake).await;
        (answer, fake.requests().len())
    }

    /// Stores `production_keys` in `bank`, checked with `fake`, and returns the answer.
    async fn store_production_keys_in(
        &self,
        bank: &Bank,
        fake: &Fake,
    ) -> Result<Environment, crate::ops::OpError> {
        let keys = production_keys();
        crate::ops::set_plaid_keys(
            &self.database,
            Caller::Owner,
            crate::ops::SetPlaidKeysRequest {
                environment: keys.environment,
                client_id: keys.client_id,
                secret: keys.secret,
            },
            bank,
            self.path.parent().unwrap(),
            |keys| Ok(fake.client_for(keys)),
            jiff::Timestamp::now(),
        )
        .await
        .map(|stored| stored.environment)
    }

    /// Checks that keys of Plaid's Production environment are refused before Plaid is asked, as the data folder holds something of the Sandbox.
    async fn refuses_production_keys(&self) {
        let (answer, asked) = self.store_production_keys().await;
        let refused = answer.unwrap_err();
        assert!(
            matches!(
                refused,
                OpError::PlaidEnvironmentMismatch {
                    held: Environment::Sandbox
                }
            ),
            "{refused}"
        );
        assert!(!refused.to_string().contains("sentinel"), "{refused}");
        assert_eq!(asked, 0);
    }

    /// Leaves a connection of the Sandbox to remove at Plaid, whose removal failed before the server stopped.
    async fn with_a_connection_to_remove(&self) {
        let fake = serve(vec![connected(), exchanged(), Reply::status(500, "{}")]).await;
        let watcher = self.watcher(&fake);
        let session = self.stored(LATER).await;
        self.cancel(&session).await;
        watcher.watch(session);
        calls(&fake, 3).await;
        watcher.stop().await;
        assert_eq!(to_remove(&self.path), [ACCESS_TOKEN]);
    }
}

#[tokio::test]
async fn keys_of_another_environment_are_refused_while_a_connection_is_still_to_be_removed() {
    let setup = setup();
    setup.with_a_connection_to_remove().await;
    setup.refuses_production_keys().await;
    assert_eq!(to_remove(&setup.path), [ACCESS_TOKEN]);
}

#[tokio::test]
async fn a_connection_is_removed_only_with_keys_of_the_environment_it_was_made_in() {
    let setup = setup();
    setup.with_a_connection_to_remove().await;
    let fake = serve(vec![invalid_access_token()]).await;
    let bank = Arc::new(Bank::new(Some(fake.client_for(&production_keys()))));
    let watcher = SignIns::new(Arc::clone(&setup.database), Arc::clone(&bank), EVERY);
    watcher.resume().await;
    tokio::time::sleep(EVERY * 10).await;
    assert!(fake.requests().is_empty());
    assert_eq!(to_remove(&setup.path), [ACCESS_TOKEN]);

    let fake = serve(vec![removed()]).await;
    bank.replace(fake.client());
    calls(&fake, 1).await;
    watcher.stop().await;
    assert_eq!(paths(fake), ["/item/remove"]);
    assert!(to_remove(&setup.path).is_empty());
}

#[tokio::test]
async fn a_connect_cancelled_after_the_backup_is_still_removed_at_plaid_after_a_restore() {
    // The backup is made before the sign-in, or while it waits.
    for waiting_in_the_backup in [false, true] {
        let setup = setup();
        let (session, saved) = if waiting_in_the_backup {
            let session = setup.stored(LATER).await;
            (session, setup.saved().await)
        } else {
            let saved = setup.saved().await;
            (setup.stored(LATER).await, saved)
        };
        setup.cancel(&session).await;
        setup.restored(&saved).await;
        assert_eq!(sign_ins(&setup.path), [("cancelled".to_owned(), false)]);
        let fake = serve(vec![connected(), exchanged(), removed()]).await;
        let watcher = setup.watcher(&fake);
        watcher.resume().await;
        calls(&fake, 3).await;
        watcher.stop().await;
        assert_eq!(
            paths(fake),
            [
                "/link/token/get",
                "/item/public_token/exchange",
                "/item/remove"
            ]
        );
        setup.asks_nothing_after_a_start().await;
    }
}

#[tokio::test]
async fn a_cancelled_connect_a_restore_gave_another_identifier_is_settled_by_the_task_that_watched_it()
 {
    let setup = setup();
    let saved = setup.saved().await;
    // An earlier sign-in the backup lacks, so the restored database gives the cancelled one another identifier.
    let earlier = setup.stored(LATER).await;
    setup
        .database
        .end_sign_in(earlier.id, storage::Ending::Expired, jiff::Timestamp::now())
        .await
        .unwrap()
        .unwrap();
    let session = setup.stored(LATER).await;
    setup.cancel(&session).await;
    setup.restored(&saved).await;
    assert_eq!(sign_ins(&setup.path), [("cancelled".to_owned(), false)]);
    let fake = serve(vec![connected(), exchanged(), removed()]).await;
    let watcher = setup.watcher(&fake);
    watcher.watch(session);
    calls(&fake, 3).await;
    watcher.stop().await;
    assert!(to_remove(&setup.path).is_empty());
    setup.asks_nothing_after_a_start().await;
}

#[tokio::test]
async fn resuming_while_a_sign_in_is_watched_or_its_connection_removed_starts_no_second_task() {
    // Each task takes its first step at once and no other during the test, so every further request is a second task's.
    let every = Duration::from_secs(60);
    for (first, asked) in [
        (vec![waiting()], 1),
        (vec![connected(), exchanged(), Reply::status(500, "{}")], 3),
    ] {
        let setup = setup();
        let mut replies = first;
        replies.extend([waiting(), waiting()]);
        let fake = serve(replies).await;
        let watcher = SignIns::new(
            Arc::clone(&setup.database),
            Arc::new(Bank::new(Some(fake.client()))),
            every,
        );
        let session = setup.stored(LATER).await;
        setup.cancel(&session).await;
        watcher.resume().await;
        calls(&fake, asked).await;
        watcher.resume().await;
        watcher.resume().await;
        tokio::time::sleep(Duration::from_millis(200)).await;
        watcher.stop().await;
        assert_eq!(fake.requests().len(), asked);
    }
}

#[tokio::test]
async fn a_connection_whose_token_cannot_be_stored_is_still_removed_at_plaid() {
    let (captured, _guard) = capture();
    let setup = setup();
    rusqlite::Connection::open(&setup.path)
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER refuse_tokens BEFORE INSERT ON connections_to_remove
             BEGIN SELECT RAISE(ABORT, 'refused by the test'); END;",
        )
        .unwrap();
    let fake = serve(vec![connected(), exchanged(), removed()]).await;
    let watcher = setup.watcher(&fake);
    let session = setup.stored(LATER).await;
    setup.cancel(&session).await;
    watcher.watch(session);
    calls(&fake, 3).await;
    watcher.stop().await;
    let requests = fake.requests();
    assert_eq!(requests.len(), 3);
    assert_eq!(requests[2].path, "/item/remove");
    assert_eq!(requests[2].body["access_token"], ACCESS_TOKEN);
    let logged = captured.text();
    assert!(logged.contains("could not be stored"), "{logged}");
    assert!(!logged.contains("sentinel"), "{logged}");
}

#[tokio::test]
async fn keys_of_another_environment_are_refused_while_a_connect_may_still_make_a_connection() {
    // Plaid keeps the result of a sign-in for six hours after its address expired.
    let expired = from_now(-1000);
    for (expires_at, cancelled) in [(LATER, false), (LATER, true), (expired.as_str(), true)] {
        let setup = setup();
        let session = setup.stored(expires_at).await;
        if cancelled {
            setup.cancel(&session).await;
        }
        setup.refuses_production_keys().await;
    }
}

#[tokio::test]
async fn a_cancelled_connect_whose_result_plaid_no_longer_keeps_does_not_hold_back_other_keys() {
    let setup = setup();
    let session = setup.stored(EXPIRED).await;
    setup.cancel(&session).await;
    let (answer, asked) = setup.store_production_keys().await;
    assert_eq!(answer.unwrap(), Environment::Production);
    assert_eq!(asked, 1);
}

#[tokio::test]
async fn a_connect_is_asked_about_only_with_keys_of_the_environment_it_was_started_in() {
    let (captured, _guard) = capture();
    let setup = setup();
    let session = setup.stored(LATER).await;
    setup.cancel(&session).await;
    // Plaid refuses a link token of another environment as it refuses an expired one.
    let other = serve(vec![Reply::status(
        400,
        fixture("error_invalid_link_token.json"),
    )])
    .await;
    let bank = Arc::new(Bank::new(Some(other.client_for(&production_keys()))));
    let watcher = SignIns::new(Arc::clone(&setup.database), Arc::clone(&bank), EVERY);
    watcher.resume().await;
    tokio::time::sleep(EVERY * 10).await;
    assert!(other.requests().is_empty());

    let fake = serve(vec![connected(), exchanged(), removed()]).await;
    bank.replace(fake.client());
    calls(&fake, 3).await;
    watcher.stop().await;
    assert_eq!(paths(fake)[2], "/item/remove");
    let logged = captured.text();
    assert!(logged.contains("another Plaid environment"), "{logged}");
    assert!(!logged.contains("sentinel"), "{logged}");
}

#[tokio::test]
async fn a_restore_does_not_ask_again_about_a_cancelled_connect_that_was_settled() {
    // The backup is made before the sign-in, or while its cancelled connect was not settled yet.
    for cancelled_in_the_backup in [false, true] {
        let setup = setup();
        let mut saved = setup.saved().await;
        let session = setup.stored(LATER).await;
        setup.cancel(&session).await;
        if cancelled_in_the_backup {
            saved = setup.saved().await;
        }
        let fake = serve(vec![connected(), exchanged(), removed()]).await;
        let watcher = setup.watcher(&fake);
        watcher.watch(session);
        calls(&fake, 3).await;
        watcher.stop().await;
        assert!(to_remove(&setup.path).is_empty());
        setup.restored(&saved).await;
        setup.asks_nothing_after_a_start().await;
    }
}

#[tokio::test]
async fn a_start_settles_a_cancelled_connect_whose_result_plaid_no_longer_keeps() {
    let setup = setup();
    let session = setup.stored(EXPIRED).await;
    setup.cancel(&session).await;
    setup.asks_nothing_after_a_start().await;
    assert_eq!(settled(&setup.path), 1);
}

/// Whether the one sign-in stored is settled, as its row says it.
fn settled(path: &std::path::Path) -> i64 {
    rusqlite::Connection::open(path)
        .unwrap()
        .query_row("SELECT settled FROM sign_in_sessions", [], |row| row.get(0))
        .unwrap()
}

#[tokio::test]
async fn a_start_settles_no_cancelled_repair() {
    let setup = setup();
    let connection = add_connection(&setup.path, "item-1", ACCESS_TOKEN);
    let session = setup.repairing(connection, EXPIRED).await;
    setup.cancel(&session).await;
    setup.asks_nothing_after_a_start().await;
    assert_eq!(settled(&setup.path), 0);
}

#[tokio::test]
async fn a_second_restore_does_not_settle_a_cancelled_connect_that_nobody_asked_about() {
    let source = setup();
    let session = source.stored(LATER).await;
    let waiting_in_it = source.saved().await;
    source.cancel(&session).await;
    let cancelled_in_it = source.saved().await;

    let setup = setup();
    setup.restored(&waiting_in_it).await;
    setup.asks_nothing_after_a_start().await;
    setup.restored(&cancelled_in_it).await;
    let fake = serve(vec![connected(), exchanged(), removed()]).await;
    let watcher = setup.watcher(&fake);
    watcher.resume().await;
    calls(&fake, 3).await;
    watcher.stop().await;
    assert_eq!(paths(fake)[2], "/item/remove");
    assert_eq!(settled(&setup.path), 1);
}

#[tokio::test]
async fn a_connect_started_while_other_keys_are_checked_waits_for_them() {
    let setup = setup();
    let old = serve(vec![created()]).await;
    let production = created_in_production().after(Duration::from_millis(300));
    let new = serve(vec![production, created_in_production()]).await;
    let bank = Arc::new(Bank::new(Some(old.client())));
    let sign_ins = SignIns::new(
        Arc::clone(&setup.database),
        Arc::clone(&bank),
        Duration::from_secs(60),
    );
    let connecting = async {
        calls(&new, 1).await;
        connect_bank(
            &setup.database,
            Caller::Owner,
            ConnectBankRequest {},
            &bank,
            &sign_ins,
            jiff::Timestamp::now(),
        )
        .await
    };
    let (stored, started) = tokio::join!(setup.store_production_keys_in(&bank, &new), connecting);
    assert_eq!(stored.unwrap(), Environment::Production);
    started.unwrap();
    sign_ins.stop().await;
    assert!(old.requests().is_empty());
    assert_eq!(new.requests().len(), 2);
}

#[tokio::test]
async fn keys_of_another_environment_are_refused_while_a_connect_is_being_started() {
    let setup = setup();
    let old = serve(vec![created().after(Duration::from_millis(300))]).await;
    let new = serve(vec![created_in_production()]).await;
    let bank = Arc::new(Bank::new(Some(old.client())));
    let sign_ins = SignIns::new(
        Arc::clone(&setup.database),
        Arc::clone(&bank),
        Duration::from_secs(60),
    );
    let connecting = connect_bank(
        &setup.database,
        Caller::Owner,
        ConnectBankRequest {},
        &bank,
        &sign_ins,
        jiff::Timestamp::now(),
    );
    let storing = async {
        calls(&old, 1).await;
        setup.store_production_keys_in(&bank, &new).await
    };
    let (started, stored) = tokio::join!(connecting, storing);
    started.unwrap();
    sign_ins.stop().await;
    let refused = stored.unwrap_err();
    assert!(
        matches!(
            refused,
            OpError::PlaidEnvironmentMismatch {
                held: Environment::Sandbox
            }
        ),
        "{refused}"
    );
    assert!(new.requests().is_empty());
}

#[tokio::test]
async fn a_restore_started_while_other_keys_are_checked_mixes_no_environments() {
    let source = setup();
    add_connection(&source.path, "item-1", ACCESS_TOKEN);
    let backup = source.saved().await;
    let setup = setup();
    let new = serve(vec![
        created_in_production().after(Duration::from_millis(1500)),
    ])
    .await;
    let bank = Bank::default();
    let data_dir = setup.path.parent().unwrap();
    let backups = data_dir.join("backups");
    let restoring = async {
        calls(&new, 1).await;
        restore(
            &setup.database,
            Caller::Owner,
            RestoreRequest {
                file: backup,
                lose_connections: Vec::new(),
            },
            data_dir,
            &backups,
            jiff::Timestamp::now(),
        )
        .await
    };
    let (stored, restored) = tokio::join!(setup.store_production_keys_in(&bank, &new), restoring);
    assert_eq!(stored.unwrap(), Environment::Production);
    let refused = restored.unwrap_err();
    assert_eq!(refused.code(), "backup_environment_mismatch", "{refused}");
    let held = setup
        .database
        .read(|reader| reader.connection_environments())
        .await
        .unwrap()
        .unwrap();
    assert!(held.is_empty());
}

#[tokio::test]
async fn a_restore_started_while_a_repair_starts_waits_for_its_sign_in() {
    let setup = setup();
    let connection = add_connection(&setup.path, "item-1", ACCESS_TOKEN);
    let backup = setup.saved().await;
    let fake = serve(vec![
        created().after(Duration::from_millis(1000)),
        waiting(),
    ])
    .await;
    let bank = Arc::new(Bank::new(Some(fake.client())));
    let sign_ins = SignIns::new(
        Arc::clone(&setup.database),
        Arc::clone(&bank),
        Duration::from_secs(60),
    );
    let data_dir = setup.path.parent().unwrap();
    let backups = data_dir.join("backups");
    let repairing = repair_connection(
        &setup.database,
        Caller::Owner,
        RepairConnectionRequest { connection },
        &bank,
        &sign_ins,
        jiff::Timestamp::now(),
    );
    let restoring = async {
        calls(&fake, 1).await;
        restore(
            &setup.database,
            Caller::Owner,
            RestoreRequest {
                file: backup,
                lose_connections: Vec::new(),
            },
            data_dir,
            &backups,
            jiff::Timestamp::now(),
        )
        .await
    };
    let (started, restored) = tokio::join!(repairing, restoring);
    sign_ins.stop().await;
    let started = started.unwrap();
    let refused = restored.unwrap_err();
    assert!(
        matches!(refused, OpError::SignInWaiting { id, .. } if id == started.id),
        "{refused}"
    );
}

#[tokio::test]
async fn a_connect_that_waited_past_the_expiry_of_the_open_address_returns_no_address() {
    let setup = setup();
    let new = serve(vec![
        created_in_production().after(Duration::from_millis(2000)),
    ])
    .await;
    let bank = Arc::new(Bank::default());
    let sign_ins = SignIns::new(
        Arc::clone(&setup.database),
        Arc::clone(&bank),
        Duration::from_secs(60),
    );
    let open = NewSignIn {
        kind: SignInKind::Connect,
        link_token: Secret::new("link-production-sentinel".to_owned()),
        url: Secret::new("https://hosted.plaid.example/link/sentinel-address".to_owned()),
        expires_at: from_now(1000).parse().unwrap(),
        now: jiff::Timestamp::now(),
    };
    let (open, _) = setup.database.start_sign_in(open).await.unwrap().unwrap();
    let connecting = async {
        calls(&new, 1).await;
        connect_bank(
            &setup.database,
            Caller::Owner,
            ConnectBankRequest {},
            &bank,
            &sign_ins,
            jiff::Timestamp::now(),
        )
        .await
    };
    let (stored, started) = tokio::join!(setup.store_production_keys_in(&bank, &new), connecting);
    sign_ins.stop().await;
    assert_eq!(stored.unwrap(), Environment::Production);
    let refused = started.unwrap_err();
    assert!(
        matches!(refused, OpError::SignInWaiting { id, .. } if id == open.id),
        "{refused}"
    );
}

/// A new session on Plaid's hosted page, made with keys of Production.
fn created_in_production() -> Reply {
    Reply::ok(
        fixture("link_token_create.json")
            .replace("link-token-placeholder-1", "link-production-sentinel")
            .replace("2026-12-08T10:30:00Z", LATER),
    )
}

#[tokio::test]
async fn a_sign_in_of_another_environment_ends_once_plaid_no_longer_keeps_its_result() {
    for (cancelled, state) in [(false, "expired"), (true, "cancelled")] {
        let setup = setup();
        let session = setup.stored(EXPIRED).await;
        if cancelled {
            setup.cancel(&session).await;
        }
        let fake = serve(vec![waiting()]).await;
        let bank = Arc::new(Bank::new(Some(fake.client_for(&production_keys()))));
        let watcher = SignIns::new(Arc::clone(&setup.database), bank, EVERY);
        watcher.watch(session);
        for _ in 0..1000 {
            if sign_ins(&setup.path) == [(state.to_owned(), false)]
                && settled(&setup.path) == i64::from(cancelled)
            {
                break;
            }
            tokio::time::sleep(EVERY).await;
        }
        watcher.stop().await;
        assert_eq!(sign_ins(&setup.path), [(state.to_owned(), false)]);
        assert_eq!(settled(&setup.path), i64::from(cancelled));
        assert!(fake.requests().is_empty());
    }
}

/// The link token of a second sign-in, of the Sandbox too.
const SECOND_LINK_TOKEN: &str = "link-sandbox-sentinel-second";

/// The result of a finished connect whose institution is `institution`, or that names none at all.
fn connected_at(institution: Option<serde_json::Value>) -> Reply {
    let mut body: serde_json::Value = serde_json::from_str(
        &fixture("link_token_get_connected.json")
            .replace("public-token-placeholder-1", PUBLIC_TOKEN),
    )
    .unwrap();
    let session = &mut body["link_sessions"][0];
    for holder in ["/results/item_add_results/0", "/on_success/metadata"] {
        let holder = session
            .pointer_mut(holder)
            .unwrap()
            .as_object_mut()
            .unwrap();
        match &institution {
            Some(institution) => holder.insert("institution".to_owned(), institution.clone()),
            None => holder.remove("institution"),
        };
    }
    Reply::ok(body.to_string())
}

/// The exchange of a second sign-in, which gives another connection than [`exchanged`].
fn exchanged_second() -> Reply {
    Reply::ok(
        fixture("item_public_token_exchange.json")
            .replace("access-token-placeholder-1", "sentinel-second-access-token")
            .replace("item-placeholder-1", "item-placeholder-2"),
    )
}

/// The accounts of [`exchanged_second`], which are other accounts than those of [`accounts`].
fn accounts_second() -> Reply {
    Reply::ok(
        fixture("accounts_get.json")
            .replace("item-placeholder-1", "item-placeholder-2")
            .replace("account-", "account-second-"),
    )
}

/// The state of a connection Plaid reports healthy.
fn healthy() -> Reply {
    Reply::ok(fixture("item_get_healthy.json"))
}

/// How many connections are stored and not removed.
fn live_connections(setup: &Setup) -> i64 {
    rusqlite::Connection::open(&setup.path)
        .unwrap()
        .query_row(
            "SELECT count(*) FROM provider_connections WHERE removed_at IS NULL",
            [],
            |row| row.get(0),
        )
        .unwrap()
}

/// How many times the stand-in was asked for an exchange.
fn exchanges(fake: Fake) -> usize {
    paths(fake)
        .iter()
        .filter(|path| *path == "/item/public_token/exchange")
        .count()
}

impl Setup {
    /// Connects the bank of [`connected`], and returns its connection.
    async fn connected_bank(&self) -> ConnectionId {
        let fake = serve(vec![connected(), exchanged(), accounts()]).await;
        let session = self.stored(LATER).await;
        let watcher = self.watcher(&fake);
        watcher.resume().await;
        self.until(&[("finished", false)]).await;
        watcher.stop().await;
        let id = session.id;
        let finished = self.database.read(move |reader| reader.sign_in(id)).await;
        finished.unwrap().unwrap().unwrap().connection.unwrap()
    }

    /// Finishes a second sign-in, which Plaid answers with `replies`, until the sign-ins stored are `expected`, and returns it with the paths asked.
    async fn second_sign_in(
        &self,
        replies: Vec<Reply>,
        expected: &[(&str, bool)],
    ) -> (SignIn, Vec<String>) {
        let calls_expected = replies.len();
        let fake = serve(replies).await;
        let session = self.stored_as(SECOND_LINK_TOKEN, LATER).await;
        let watcher = self.watcher(&fake);
        watcher.resume().await;
        self.until(expected).await;
        calls(&fake, calls_expected).await;
        watcher.stop().await;
        (session, paths(fake))
    }

    /// What the owner's command is answered about `session`.
    async fn answered(&self, session: &SignIn) -> OpError {
        sign_in(
            &self.database,
            Caller::Owner,
            SignInRequest { id: session.id },
            &Bank::new(None),
            jiff::Timestamp::now(),
        )
        .await
        .unwrap_err()
    }
}

#[tokio::test]
async fn a_second_sign_in_at_a_connected_bank_is_refused_and_never_exchanged() {
    let (captured, _guard) = capture();
    for second in [
        connected(),
        // The older shape, which names the institution in another place.
        Reply::ok(
            fixture("link_token_get_legacy.json")
                .replace("public-token-placeholder-2", PUBLIC_TOKEN),
        ),
    ] {
        let setup = setup();
        let first = setup.connected_bank().await;
        let before = (
            batches(&setup.path),
            entries(&setup.path),
            account_rows(&setup.path),
        );
        let (session, asked) = setup
            .second_sign_in(
                vec![second, healthy()],
                &[("finished", false), ("expired", false)],
            )
            .await;
        assert_eq!(asked, ["/link/token/get", "/item/get"]);
        let after = (
            batches(&setup.path),
            entries(&setup.path),
            account_rows(&setup.path),
        );
        assert_eq!(after, before, "no account and no journal entry is added");
        assert_eq!(live_connections(&setup), 1);
        assert_eq!(repair_times(&setup.path, first), (None, None));

        let refused = setup.answered(&session).await;
        assert_eq!(refused.code(), "bank_already_connected");
        assert!(
            refused
                .to_string()
                .contains(&format!("connection {}", first.0)),
            "{refused}"
        );
        assert!(
            refused.hint().contains("bagang bank repair"),
            "{}",
            refused.hint()
        );
        for printed in [refused.to_string(), format!("{refused:?}")] {
            assert!(!printed.contains("sentinel"), "{printed}");
        }
        // It was read and answered, so nothing asks Plaid about it again, and the next sign-in can start.
        setup.asks_nothing_after_a_start().await;
        setup.stored_as("link-sandbox-sentinel-third", LATER).await;
    }
    let logged = captured.text();
    assert!(logged.contains("already connected"), "{logged}");
    assert!(!logged.contains("sentinel"), "{logged}");
}

#[tokio::test]
async fn a_refused_sign_in_that_broke_the_first_connection_marks_it_for_repair() {
    for (state, needs_repair) in [
        (Reply::ok(fixture("item_get_login_required.json")), true),
        (
            Reply::status(400, fixture("error_item_login_required.json")),
            true,
        ),
        (healthy(), false),
        // A check that fails takes nothing back: the next sync reads the state again.
        (Reply::status(500, "{}".to_owned()), false),
    ] {
        let setup = setup();
        let first = setup.connected_bank().await;
        let (session, _) = setup
            .second_sign_in(
                vec![connected(), state],
                &[("finished", false), ("expired", false)],
            )
            .await;
        assert_eq!(repair_times(&setup.path, first).0.is_some(), needs_repair);
        assert_eq!(
            connection(&setup.path, first).last_error.as_deref(),
            needs_repair.then_some("the bank connection needs the owner to sign in again")
        );
        assert_eq!(
            setup.answered(&session).await.code(),
            "bank_already_connected"
        );
    }
}

#[tokio::test]
async fn a_refused_sign_in_whose_first_connection_is_gone_at_plaid_removes_it_here() {
    let setup = setup();
    let first = setup.connected_bank().await;
    let (session, _) = setup
        .second_sign_in(
            vec![
                connected(),
                Reply::status(400, fixture("error_item_not_found.json")),
            ],
            &[("finished", false), ("expired", false)],
        )
        .await;
    assert!(connection(&setup.path, first).removed_at.is_some());
    // A repair of a removed connection cannot work, and totals can be wrong after a new connect, so neither is named as the next step.
    let answered = setup.answered(&session).await;
    assert_eq!(answered.code(), "connection_removed");
    assert!(!answered.hint().contains("bagang bank connect"));
    assert!(!answered.hint().contains("bagang bank repair"));
}

#[tokio::test]
async fn a_second_sign_in_with_no_institution_identifier_is_not_refused() {
    for institution in [
        None,
        Some(serde_json::json!(null)),
        Some(serde_json::json!({"name": "Placeholder Bank"})),
        Some(serde_json::json!({"institution_id": null, "name": "Placeholder Bank"})),
        Some(serde_json::json!({"institution_id": "", "name": "Placeholder Bank"})),
    ] {
        let setup = setup();
        setup.connected_bank().await;
        let (_, asked) = setup
            .second_sign_in(
                vec![
                    connected_at(institution.clone()),
                    exchanged_second(),
                    accounts_second(),
                ],
                &[("finished", false), ("finished", false)],
            )
            .await;
        assert_eq!(asked[1], "/item/public_token/exchange", "{institution:?}");
        assert_eq!(live_connections(&setup), 2, "{institution:?}");
    }
}

#[tokio::test]
async fn a_sign_in_at_another_bank_is_not_refused() {
    let setup = setup();
    setup.connected_bank().await;
    let other =
        serde_json::json!({"institution_id": "institution-placeholder-2", "name": "Other Bank"});
    setup
        .second_sign_in(
            vec![
                connected_at(Some(other)),
                exchanged_second(),
                accounts_second(),
            ],
            &[("finished", false), ("finished", false)],
        )
        .await;
    assert_eq!(live_connections(&setup), 2);
}

#[tokio::test]
async fn a_connection_of_the_other_plaid_environment_does_not_block_a_sign_in_at_its_bank() {
    // The bank is named by the sign-in's result, or only by the accounts of its connection.
    for result in [connected(), connected_at(None)] {
        let setup = setup();
        // Plaid is asked about neither: these keys cannot read them.
        rusqlite::Connection::open(&setup.path)
            .unwrap()
            .execute_batch(
                "INSERT INTO batches (id, created_at, actor, operation) VALUES (900, 1, 'owner', 'connect_bank');
                 INSERT INTO provider_connections (environment, provider_item, access_token, created_batch_id, provider_institution)
                     VALUES ('production', 'item-production', 'token-production', 900, 'institution-placeholder-1'),
                         ('production', 'item-unnamed', 'token-unnamed', 900, NULL);",
            )
            .unwrap();
        let fake = serve(vec![result, exchanged(), accounts()]).await;
        setup.stored(LATER).await;
        let watcher = setup.watcher(&fake);
        watcher.resume().await;
        setup.until(&[("finished", false)]).await;
        watcher.stop().await;
        assert_eq!(
            institutions(&setup),
            [
                Some("institution-placeholder-1".to_owned()),
                None,
                Some("institution-placeholder-1".to_owned())
            ]
        );
    }
}

#[tokio::test]
async fn a_removed_connection_does_not_block_a_new_sign_in_at_its_bank() {
    let setup = setup();
    let first = setup.connected_bank().await;
    let fake = serve(vec![removed()]).await;
    let check = crate::ops::CheckRemovalRequest { connection: first };
    let shown = crate::ops::check_remove_connection(&setup.database, Caller::Owner, check)
        .await
        .unwrap();
    remove_connection(
        &setup.database,
        Caller::Owner,
        RemoveConnectionRequest {
            connection: first,
            shown,
        },
        &Bank::new(Some(fake.client())),
        jiff::Timestamp::now(),
    )
    .await
    .unwrap();
    // The accounts match the closed ones, so the owner is asked about them.
    let (_, asked) = setup
        .second_sign_in(
            vec![connected(), exchanged_second(), accounts_second()],
            &[("finished", false), ("answering", true)],
        )
        .await;
    assert_eq!(asked[1], "/item/public_token/exchange");
}

#[tokio::test]
async fn a_removed_connection_whose_bank_was_never_named_is_not_asked_for_it() {
    let setup = setup();
    let first = setup.unnamed_connection();
    let fake = serve(vec![removed()]).await;
    let check = crate::ops::CheckRemovalRequest { connection: first };
    let shown = crate::ops::check_remove_connection(&setup.database, Caller::Owner, check)
        .await
        .unwrap();
    remove_connection(
        &setup.database,
        Caller::Owner,
        RemoveConnectionRequest {
            connection: first,
            shown,
        },
        &Bank::new(Some(fake.client())),
        jiff::Timestamp::now(),
    )
    .await
    .unwrap();
    assert_eq!(institutions(&setup), [None]);
    let (_, asked) = setup
        .second_sign_in(
            vec![connected(), exchanged_second(), accounts_second()],
            &[("finished", false)],
        )
        .await;
    assert_eq!(
        asked,
        [
            "/link/token/get",
            "/item/public_token/exchange",
            "/accounts/get"
        ]
    );
}

#[tokio::test]
async fn a_cancelled_connect_finished_at_a_connected_bank_is_never_exchanged() {
    let setup = setup();
    let first = setup.connected_bank().await;
    let session = setup.stored_as(SECOND_LINK_TOKEN, LATER).await;
    setup.cancel(&session).await;
    let fake = serve(vec![
        connected(),
        Reply::ok(fixture("item_get_login_required.json")),
    ])
    .await;
    let watcher = setup.watcher(&fake);
    watcher.resume().await;
    calls(&fake, 2).await;
    watcher.stop().await;
    assert_eq!(paths(fake), ["/link/token/get", "/item/get"]);
    assert!(
        repair_times(&setup.path, first).0.is_some(),
        "the sign-in broke the first connection, cancelled or not"
    );
    assert_eq!(
        sign_ins(&setup.path),
        [
            ("finished".to_owned(), false),
            ("cancelled".to_owned(), false)
        ]
    );
    setup.asks_nothing_after_a_start().await;
}

/// What Plaid answers about a cancelled connect finished at the first bank, however often it is asked.
fn cancelled_replies() -> Vec<(&'static str, Reply)> {
    vec![
        ("/link/token/get", connected()),
        ("/item/public_token/exchange", exchanged()),
        ("/item/remove", removed()),
        ("/item/get", Reply::ok(fixture("item_get_healthy.json"))),
    ]
}

/// Two sign-ins at one bank that the owner finished together: the one cancelled first is still watched while the one started after it is open. With `exchanging`, the cancelled one is asked about only once the open one is being exchanged, and is stored nowhere yet. Returns how many exchanges each asked for.
async fn finished_together(setup: &Setup, exchanging: bool) -> (usize, usize) {
    let first = setup.stored(LATER).await;
    setup.cancel(&first).await;
    let second = setup.stored_as(SECOND_LINK_TOKEN, LATER).await;
    // Each is asked about at its own stand-in, which answers one request at a time.
    let first_fake = serve_by_path(cancelled_replies()).await;
    let second_fake = serve(vec![
        connected(),
        exchanged_second().after(EVERY * 20),
        accounts_second(),
    ])
    .await;
    let first_watcher = setup.watcher(&first_fake);
    let second_watcher = setup.watcher(&second_fake);
    second_watcher.watch(second);
    if exchanging {
        calls(&second_fake, 2).await;
    }
    first_watcher.watch(first);
    setup
        .until(&[("cancelled", false), ("finished", false)])
        .await;
    for _ in 0..1000 {
        if settled(&setup.path) == 1 && to_remove(&setup.path).is_empty() {
            break;
        }
        tokio::time::sleep(EVERY).await;
    }
    first_watcher.stop().await;
    second_watcher.stop().await;
    assert_eq!(settled(&setup.path), 1);
    assert!(to_remove(&setup.path).is_empty());
    (exchanges(first_fake), exchanges(second_fake))
}

#[tokio::test]
async fn two_sign_ins_at_one_bank_that_finish_at_the_same_time_store_one_connection() {
    let setup = setup();
    let (_, open) = finished_together(&setup, false).await;
    assert_eq!(open, 1);
    assert_eq!(live_connections(&setup), 1);
    assert_eq!(account_rows(&setup.path).len(), 2);
}

#[tokio::test]
async fn a_cancelled_connect_is_not_exchanged_while_another_sign_in_at_its_bank_is() {
    let setup = setup();
    assert_eq!(finished_together(&setup, true).await, (0, 1));
    assert_eq!(live_connections(&setup), 1);
}

#[tokio::test]
async fn a_cancelled_connect_is_removed_at_plaid_when_the_open_one_at_its_bank_fails() {
    let setup = setup();
    let first = setup.stored(LATER).await;
    setup.cancel(&first).await;
    let second = setup.stored_as(SECOND_LINK_TOKEN, LATER).await;
    let first_fake = serve_by_path(cancelled_replies()).await;
    let second_fake = serve(vec![
        connected(),
        Reply::status(400, fixture("error_invalid_public_token.json")).after(EVERY * 20),
    ])
    .await;
    let first_watcher = setup.watcher(&first_fake);
    let second_watcher = setup.watcher(&second_fake);
    second_watcher.watch(second);
    calls(&second_fake, 2).await;
    first_watcher.watch(first);
    setup
        .until(&[("cancelled", false), ("expired", false)])
        .await;
    for _ in 0..1000 {
        if settled(&setup.path) == 1 && to_remove(&setup.path).is_empty() {
            break;
        }
        tokio::time::sleep(EVERY).await;
    }
    first_watcher.stop().await;
    second_watcher.stop().await;
    assert_eq!(live_connections(&setup), 0);
    let mut asked = paths(first_fake);
    asked.dedup();
    assert_eq!(
        asked,
        [
            "/link/token/get",
            "/item/public_token/exchange",
            "/item/remove"
        ]
    );
}

#[tokio::test]
async fn a_second_sign_in_is_refused_when_only_plaids_accounts_named_the_bank_of_the_first() {
    let setup = setup();
    let fake = serve(vec![connected_at(None), exchanged(), accounts()]).await;
    setup.stored(LATER).await;
    let watcher = setup.watcher(&fake);
    watcher.resume().await;
    setup.until(&[("finished", false)]).await;
    watcher.stop().await;
    let (_, asked) = setup
        .second_sign_in(
            vec![connected(), Reply::ok(fixture("item_get_healthy.json"))],
            &[("finished", false), ("expired", false)],
        )
        .await;
    assert_eq!(asked, ["/link/token/get", "/item/get"]);
    assert_eq!(live_connections(&setup), 1);
    assert_eq!(account_rows(&setup.path).len(), 2);
}

#[tokio::test]
async fn a_restore_during_the_check_after_a_refusal_leaves_the_other_bank_alone() {
    for name in [
        "error_item_not_found.json",
        "error_item_login_required.json",
    ] {
        let other = tempfile::tempdir().unwrap();
        let other_path = other.path().join(DATABASE_FILE);
        let Opened::Ready(other_database) = storage::open(&other_path).unwrap() else {
            panic!("a new database is never newer");
        };
        add_connection(&other_path, "item-other", "sentinel-other-token");
        let backup = other_database
            .backup(&other.path().join("backups"), jiff::Timestamp::now())
            .await
            .unwrap();

        let setup = setup();
        let first = setup.connected_bank().await;
        setup.stored_as(SECOND_LINK_TOKEN, LATER).await;
        let fake = serve(vec![
            connected(),
            Reply::status(400, fixture(name)).after(EVERY * 200),
        ])
        .await;
        let watcher = setup.watcher(&fake);
        watcher.resume().await;
        calls(&fake, 2).await;
        // The owner's own restore command, with the turn it holds.
        restore(
            &setup.database,
            Caller::Owner,
            RestoreRequest {
                file: backup,
                lose_connections: vec![first],
            },
            setup.path.parent().unwrap(),
            &setup.path.parent().unwrap().join("backups"),
            jiff::Timestamp::now(),
        )
        .await
        .unwrap();
        let item: String = rusqlite::Connection::open(&setup.path)
            .unwrap()
            .query_row(
                "SELECT provider_item FROM provider_connections WHERE id = ?1",
                [first.0],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(item, "item-other", "the restore finished during the check");
        assert!(connection(&setup.path, first).removed_at.is_none());
        tokio::time::sleep(EVERY * 300).await;
        watcher.stop().await;
        let removed = connection(&setup.path, first).removed_at.is_some();
        let repair = repair_times(&setup.path, first).0.is_some();
        assert!(
            !removed,
            "{name}: the other bank's healthy connection was marked removed"
        );
        assert!(!repair, "{name}: the other bank was marked for repair");
    }
}

/// Each stored connection's identifier for its bank, in the order made.
fn institutions(setup: &Setup) -> Vec<Option<String>> {
    rusqlite::Connection::open(&setup.path)
        .unwrap()
        .prepare("SELECT provider_institution FROM provider_connections ORDER BY id")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

/// The state of a healthy connection whose bank Plaid gives as `institution`.
fn healthy_at(institution: serde_json::Value) -> Reply {
    let mut body: serde_json::Value =
        serde_json::from_str(&fixture("item_get_healthy.json")).unwrap();
    body["item"]["institution_id"] = institution;
    Reply::ok(body.to_string())
}

impl Setup {
    /// Stores a live connection at the bank of [`connected`] as a build before upgrade step 19 left it: with no identifier for its bank.
    fn unnamed_connection(&self) -> ConnectionId {
        add_connection(&self.path, "item-placeholder-1", "sentinel-first-token")
    }

    /// Runs the sync poll, which reads the bank of the connection of [`Setup::unnamed_connection`].
    async fn poll(&self) {
        let fake = serve(vec![
            Reply::ok(fixture("sync/first_loading.json")),
            healthy(),
        ])
        .await;
        crate::sync::poll(&self.database, &fake.client(), jiff::Timestamp::now())
            .await
            .unwrap();
        assert_eq!(
            institutions(self),
            [Some("institution-placeholder-1".to_owned())]
        );
    }

    /// Waits until no connection is left to remove at Plaid, for at most 10 seconds.
    async fn until_all_removed(&self) {
        for _ in 0..1000 {
            if to_remove(&self.path).is_empty() {
                return;
            }
            tokio::time::sleep(EVERY).await;
        }
        assert_eq!(to_remove(&self.path).len(), 0);
    }
}

#[tokio::test]
async fn a_second_sign_in_is_refused_at_a_bank_whose_connection_was_stored_without_its_identifier()
{
    // A connection that waits for a repair is polled only every 4 hours, so the repair case covers a sign-in that comes before its next poll.
    for repair in [false, true] {
        let setup = setup();
        let first = setup.unnamed_connection();
        if repair {
            rusqlite::Connection::open(&setup.path)
                .unwrap()
                .execute(
                    "UPDATE provider_connections SET repair_needed_at = 1, last_failed_at = 1, last_error = 'x'",
                    [],
                )
                .unwrap();
        }
        let state = || {
            Reply::ok(fixture(if repair {
                "item_get_login_required.json"
            } else {
                "item_get_healthy.json"
            }))
        };
        let (session, asked) = setup
            .second_sign_in(vec![connected(), state(), state()], &[("expired", false)])
            .await;
        assert_eq!(asked, ["/link/token/get", "/item/get", "/item/get"]);
        assert_eq!(live_connections(&setup), 1);
        assert_eq!(repair_times(&setup.path, first).0.is_some(), repair);
        let refused = setup.answered(&session).await;
        assert_eq!(refused.code(), "bank_already_connected");
    }
}

#[tokio::test]
async fn a_sign_in_is_not_exchanged_while_the_bank_of_a_connection_cannot_be_read() {
    let (captured, _guard) = capture();
    let setup = setup();
    setup.unnamed_connection();
    let (_, asked) = setup
        .second_sign_in(
            vec![
                connected(),
                Reply::status(500, "{}"),
                connected(),
                Reply::status(400, fixture("error_item_login_required.json")),
                connected(),
                healthy(),
                healthy(),
            ],
            &[("expired", false)],
        )
        .await;
    assert!(!asked.contains(&"/item/public_token/exchange".to_owned()));
    assert_eq!(live_connections(&setup), 1);
    let logged = captured.text();
    assert!(logged.contains("could not be read"), "{logged}");
    assert!(!logged.contains("sentinel"), "{logged}");
}

#[tokio::test]
async fn a_sign_in_is_not_exchanged_while_the_bank_of_a_connection_cannot_be_recorded() {
    // The write that fails, what Plaid says of the unnamed connection, and the line logged.
    for (column, state, line) in [
        (
            "provider_institution",
            healthy as fn() -> Reply,
            "the bank of a connection could not be recorded",
        ),
        (
            "removed_at",
            || Reply::status(400, fixture("error_item_not_found.json")),
            "a connection gone at Plaid could not be removed here",
        ),
    ] {
        let (captured, _guard) = capture();
        let setup = setup();
        setup.unnamed_connection();
        rusqlite::Connection::open(&setup.path)
            .unwrap()
            .execute_batch(&format!(
                "CREATE TRIGGER refuse_banks BEFORE UPDATE OF {column} ON provider_connections
                 BEGIN SELECT RAISE(ABORT, 'refused'); END"
            ))
            .unwrap();
        // The watcher runs past the failed write, so an exchange that follows it would be asked.
        let (_, asked) = setup
            .second_sign_in(
                vec![connected(), state(), connected(), state()],
                &[("waiting", false)],
            )
            .await;
        assert_eq!(asked[..2], ["/link/token/get", "/item/get"]);
        assert!(!asked.contains(&"/item/public_token/exchange".to_owned()));
        let logged = captured.text();
        let found = logged.lines().find(|logged| logged.contains(line));
        assert!(
            found.is_some_and(|found| found.contains("connect_bank") && found.contains("waits")),
            "{logged}"
        );
        assert!(!logged.contains("a sync could not be saved"), "{logged}");
        assert!(!logged.contains("sentinel"), "{logged}");
    }
}

#[tokio::test]
async fn a_connection_plaid_does_not_know_or_names_no_bank_for_blocks_no_sign_in() {
    for (state, live) in [
        (Reply::status(400, fixture("error_item_not_found.json")), 1),
        (healthy_at(serde_json::json!(null)), 2),
        (healthy_at(serde_json::json!("")), 2),
    ] {
        let setup = setup();
        let first = setup.unnamed_connection();
        let (_, asked) = setup
            .second_sign_in(
                vec![connected(), state, exchanged_second(), accounts_second()],
                &[("finished", false)],
            )
            .await;
        assert_eq!(asked[2], "/item/public_token/exchange");
        assert_eq!(live_connections(&setup), live);
        assert_eq!(
            connection(&setup.path, first).removed_at.is_some(),
            live == 1
        );
        assert_eq!(
            institutions(&setup),
            [None, Some("institution-placeholder-1".to_owned())]
        );
    }
}

#[tokio::test]
async fn a_sign_in_whose_bank_turns_out_connected_while_it_is_stored_is_refused_and_removed() {
    for read in [true, false] {
        let state = if read {
            Reply::ok(fixture("item_get_login_required.json"))
        } else {
            Reply::status(500, "{}")
        };
        let (captured, _guard) = capture();
        let setup = setup();
        let first = setup.unnamed_connection();
        let fake = serve(vec![
            connected(),
            healthy_at(serde_json::json!(null)),
            exchanged_second(),
            accounts_second().after(EVERY * 100),
            state,
            Reply::status(500, "{}"),
            removed(),
        ])
        .await;
        let session = setup.stored_as(SECOND_LINK_TOKEN, LATER).await;
        let watcher = setup.watcher(&fake);
        watcher.resume().await;
        calls(&fake, 4).await;
        setup.poll().await;
        let journaled = (batches(&setup.path), entries(&setup.path));
        setup.until(&[("expired", false)]).await;
        calls(&fake, 7).await;
        setup.until_all_removed().await;
        watcher.stop().await;
        let asked = fake.requests();
        assert_eq!(asked[4].path, "/item/get");
        assert_eq!(asked[4].body["access_token"], "sentinel-first-token");
        for removal in &asked[5..] {
            assert_eq!(removal.path, "/item/remove");
            assert_eq!(removal.body["access_token"], "sentinel-second-access-token");
        }
        assert_eq!(live_connections(&setup), 1);
        assert!(account_rows(&setup.path).is_empty());
        assert_eq!((batches(&setup.path), entries(&setup.path)), journaled);
        assert_eq!(repair_times(&setup.path, first).0.is_some(), read);
        assert_eq!(
            setup.answered(&session).await.code(),
            "bank_already_connected"
        );
        let logged = captured.text();
        assert!(logged.contains("already connected"), "{logged}");
        // No line claims that the state of the first connection was read, as the read can fail.
        assert!(!logged.contains("was read"), "{logged}");
        assert!(!logged.contains("sentinel"), "{logged}");
    }
}

#[tokio::test]
async fn an_answer_for_a_bank_that_turned_out_connected_is_refused_and_the_connection_kept_to_remove()
 {
    let setup = setup();
    let first = setup.unnamed_connection();
    add_closed_account(&setup.path, "Old", "Placeholder Bank", "0000");
    let (session, _) = setup
        .second_sign_in(
            vec![
                connected(),
                healthy_at(serde_json::json!(null)),
                exchanged_second(),
                accounts_second(),
            ],
            &[("answering", true)],
        )
        .await;
    setup.poll().await;
    let before = (
        batches(&setup.path),
        entries(&setup.path),
        account_rows(&setup.path),
    );
    let fake = serve(vec![
        accounts_second(),
        Reply::ok(fixture("item_get_login_required.json")),
    ])
    .await;
    let refused = crate::ops::answer_sign_in(
        &setup.database,
        Caller::Owner,
        crate::ops::AnswerSignInRequest {
            id: session.id,
            answers: vec![crate::ops::SignInAnswer {
                provider_account: "account-second-checking-1".to_owned(),
                same_as: None,
            }],
        },
        &Bank::new(Some(fake.client())),
        jiff::Timestamp::now(),
    )
    .await
    .unwrap_err();
    assert_eq!(refused.code(), "bank_already_connected");
    assert_eq!(paths(fake), ["/accounts/get", "/item/get"]);
    let after = (
        batches(&setup.path),
        entries(&setup.path),
        account_rows(&setup.path),
    );
    assert_eq!(after, before, "nothing is added");
    assert_eq!(live_connections(&setup), 1);
    assert!(repair_times(&setup.path, first).0.is_some());
    assert_eq!(sign_ins(&setup.path), [("expired".to_owned(), false)]);
    assert_eq!(to_remove(&setup.path), ["sentinel-second-access-token"]);
    assert_eq!(
        setup.answered(&session).await.code(),
        "bank_already_connected"
    );

    // A server that starts now removes it at Plaid, and the next sign-in can start.
    let fake = serve(vec![removed()]).await;
    let watcher = setup.watcher(&fake);
    watcher.resume().await;
    setup.until_all_removed().await;
    watcher.stop().await;
    assert_eq!(paths(fake), ["/item/remove"]);
    setup.stored_as("link-sandbox-sentinel-third", LATER).await;
}

#[tokio::test]
async fn an_empty_bank_identifier_in_plaids_accounts_is_none() {
    let setup = setup();
    let mut unnamed: serde_json::Value =
        serde_json::from_str(&fixture("accounts_get.json")).unwrap();
    unnamed["item"]["institution_id"] = serde_json::json!("");
    let fake = serve(vec![
        connected_at(None),
        exchanged(),
        Reply::ok(unnamed.to_string()),
    ])
    .await;
    setup.stored(LATER).await;
    let watcher = setup.watcher(&fake);
    watcher.resume().await;
    setup.until(&[("finished", false)]).await;
    watcher.stop().await;
    assert_eq!(institutions(&setup), [None]);
}

fn failed_at_plaid() -> Reply {
    Reply::ok(fixture("link_token_get_failed.json"))
}

/// Plaid's answer with the sessions of each fixture `link_token_get_<name>.json`, in order. Each session starts at its minute after ten o'clock, and one that ended did so 4 minutes later.
fn sessions(named: &[(&str, u32)]) -> Reply {
    let mut all = Vec::new();
    for (name, minute) in named {
        let answer: serde_json::Value =
            serde_json::from_str(&fixture(&format!("link_token_get_{name}.json"))).unwrap();
        for mut session in answer["link_sessions"].as_array().unwrap().clone() {
            session["started_at"] = format!("2026-12-08T10:{minute:02}:00Z").into();
            if !session["finished_at"].is_null() {
                session["finished_at"] = format!("2026-12-08T10:{:02}:00Z", minute + 4).into();
            }
            all.push(session);
        }
    }
    Reply::ok(serde_json::json!({ "link_sessions": all }).to_string())
}

/// The answer of the `sign_in` operation about `session`, as a client receives it.
async fn answer(setup: &Setup, session: &SignIn) -> serde_json::Value {
    let view = sign_in(
        &setup.database,
        Caller::Owner,
        SignInRequest { id: session.id },
        &Bank::new(None),
        jiff::Timestamp::now(),
    )
    .await
    .unwrap();
    serde_json::to_value(view).unwrap()
}

#[tokio::test]
async fn a_connect_or_repair_that_fails_at_plaid_ends_after_one_call_and_keeps_only_the_error_code()
{
    let (captured, _guard) = capture();
    for repair in [false, true] {
        let setup = setup();
        // Only the first answer can end the sign-in: a waiting one never does.
        let fake = serve(vec![failed_at_plaid(), waiting(), waiting(), waiting()]).await;
        let watcher = setup.watcher(&fake);
        let session = if repair {
            let connection = add_connection(&setup.path, "item-old", ACCESS_TOKEN);
            setup.repairing(connection, LATER).await
        } else {
            setup.stored(LATER).await
        };
        watcher.resume().await;
        setup.until(&[("cancelled", false)]).await;
        if repair {
            // A repair still watched would be asked about again by now.
            tokio::time::sleep(EVERY * 10).await;
            assert_eq!(fake.received(), 1);
        }
        watcher.stop().await;
        let answer = answer(&setup, &session).await;
        assert_eq!(answer["state"], "cancelled");
        assert_eq!(answer["error_code"], "INSTITUTION_DOWN");
        assert!(!answer.to_string().contains("-message"), "{answer}");
        for file in std::fs::read_dir(setup.path.parent().unwrap()).unwrap() {
            let stored = std::fs::read(file.unwrap().path()).unwrap();
            assert!(!String::from_utf8_lossy(&stored).contains("-message"));
        }
    }
    let logged = captured.text();
    assert!(logged.contains("INSTITUTION_DOWN"), "{logged}");
    for secret in ["sentinel", "-message", "hosted.plaid.example"] {
        assert!(!logged.contains(secret), "{logged}");
    }
}

/// The answers of Plaid that end a waiting connect at once: a failure, and a success with no public token.
fn endings() -> [Reply; 2] {
    [
        failed_at_plaid(),
        Reply::ok(successes_without_a_token().remove(0).1),
    ]
}

/// Ends the stored connect `session` by the answer `ending` of Plaid, and stops the server that saw it.
async fn end_at_plaid(setup: &Setup, session: SignIn, ending: Reply) {
    let id = session.id;
    let fake = serve(vec![ending, waiting(), waiting(), waiting()]).await;
    let watcher = setup.watcher(&fake);
    watcher.watch(session);
    for _ in 0..1000 {
        let stored = setup.database.read(move |reader| reader.sign_in(id)).await;
        if stored.unwrap().unwrap().unwrap().state != storage::SignInState::Waiting {
            watcher.stop().await;
            return;
        }
        tokio::time::sleep(EVERY).await;
    }
    panic!("the answer of Plaid ends the sign-in");
}

/// Waits until one cancelled connect is settled and no connection is left to remove at Plaid, for at most 10 seconds.
async fn until_settled(setup: &Setup) {
    for _ in 0..1000 {
        if settled(&setup.path) == 1 && to_remove(&setup.path).is_empty() {
            return;
        }
        tokio::time::sleep(EVERY).await;
    }
    panic!("the cancelled connect is settled");
}

#[tokio::test]
async fn a_connect_finished_after_it_ended_at_plaid_is_removed_there_also_after_a_start() {
    for ending in endings() {
        let setup = setup();
        let session = setup.stored(LATER).await;
        end_at_plaid(&setup, session, ending).await;
        let fake = serve_by_path(cancelled_replies()).await;
        let watcher = setup.watcher(&fake);
        watcher.resume().await;
        until_settled(&setup).await;
        watcher.stop().await;
        assert_eq!(
            paths(fake),
            [
                "/link/token/get",
                "/item/public_token/exchange",
                "/item/remove"
            ]
        );
        assert_eq!(sign_ins(&setup.path), [("cancelled".to_owned(), false)]);
        assert_eq!(live_connections(&setup), 0);
        setup.asks_nothing_after_a_start().await;
    }
}

#[tokio::test]
async fn a_public_token_that_comes_after_the_connect_ended_without_one_is_not_forgotten() {
    for ending in endings() {
        let (captured, _guard) = capture();
        let setup = setup();
        let fake = serve(vec![ending, connected(), exchanged(), removed()]).await;
        let watcher = setup.watcher(&fake);
        setup.stored(LATER).await;
        watcher.resume().await;
        until_settled(&setup).await;
        watcher.stop().await;
        assert_eq!(
            paths(fake),
            [
                "/link/token/get",
                "/link/token/get",
                "/item/public_token/exchange",
                "/item/remove"
            ]
        );
        assert_eq!(sign_ins(&setup.path), [("cancelled".to_owned(), false)]);
        assert_eq!(live_connections(&setup), 0);
        assert!(entries(&setup.path).is_empty());
        let logged = captured.text();
        assert!(logged.contains("was removed at Plaid"), "{logged}");
        assert!(!logged.contains("sentinel"), "{logged}");
        assert!(!logged.contains("Placeholder Bank"), "{logged}");
    }
}

#[tokio::test]
async fn a_connect_finished_after_it_ended_at_plaid_leaves_a_new_one_at_its_bank_alone() {
    for late_one_first in [true, false] {
        for ending in endings() {
            let setup = setup();
            let first = setup.stored(LATER).await;
            end_at_plaid(&setup, first, ending).await;
            let second = setup.stored_as(SECOND_LINK_TOKEN, LATER).await;
            // Each is asked about at its own stand-in, which answers one request at a time.
            let late_fake = serve_by_path(cancelled_replies()).await;
            let new_fake = serve(vec![connected(), exchanged_second(), accounts_second()]).await;
            let late = setup.watcher(&late_fake);
            let new = setup.watcher(&new_fake);
            let ended = setup
                .database
                .read(|reader| reader.cancelled_connects(EXPIRED.parse().unwrap()))
                .await
                .unwrap()
                .unwrap()
                .remove(0);
            if late_one_first {
                late.watch(ended);
                until_settled(&setup).await;
                new.watch(second);
            } else {
                new.watch(second);
                setup
                    .until(&[("cancelled", false), ("finished", false)])
                    .await;
                late.watch(ended);
                until_settled(&setup).await;
            }
            setup
                .until(&[("cancelled", false), ("finished", false)])
                .await;
            late.stop().await;
            new.stop().await;
            assert_eq!(live_connections(&setup), 1, "{late_one_first}");
            assert_eq!(exchanges(new_fake), 1, "{late_one_first}");
            // At a bank that is connected by then, no sign-in is ever exchanged.
            assert_eq!(exchanges(late_fake), usize::from(late_one_first));
        }
    }
}

/// [`failed_at_plaid`] with the error code `code`.
fn failed_with(code: &serde_json::Value) -> Reply {
    let mut body: serde_json::Value =
        serde_json::from_str(&fixture("link_token_get_failed.json")).unwrap();
    body["link_sessions"][0]["exit"]["error"]["error_code"] = code.clone();
    Reply::ok(body.to_string())
}

#[tokio::test]
async fn a_sign_in_that_fails_at_plaid_with_an_unreadable_code_ends_without_one() {
    let setup = setup();
    let fake = serve(vec![
        failed_with(&serde_json::json!("placeholder text, not a code")),
        waiting(),
        waiting(),
        waiting(),
    ])
    .await;
    let watcher = setup.watcher(&fake);
    let session = setup.stored(LATER).await;
    watcher.resume().await;
    setup.until(&[("cancelled", false)]).await;
    watcher.stop().await;
    let answer = answer(&setup, &session).await;
    assert_eq!(answer.get("error_code"), Some(&serde_json::Value::Null));
}

#[tokio::test]
async fn an_exit_whose_error_names_no_code_keeps_waiting() {
    let setup = setup();
    let fake = serve(vec![
        failed_with(&serde_json::Value::Null),
        connected(),
        exchanged(),
        accounts(),
    ])
    .await;
    let watcher = setup.watcher(&fake);
    setup.stored(LATER).await;
    watcher.resume().await;
    setup.until(&[("finished", false)]).await;
    watcher.stop().await;
}

#[tokio::test]
async fn a_success_after_a_failure_at_plaid_is_stored() {
    for order in [
        [("failed", 1), ("connected", 6)],
        [("connected", 6), ("failed", 1)],
    ] {
        let setup = setup();
        let fake = serve(vec![sessions(&order), exchanged(), accounts()]).await;
        let watcher = setup.watcher(&fake);
        setup.stored(LATER).await;
        watcher.resume().await;
        setup.until(&[("finished", false)]).await;
        watcher.stop().await;
    }
}

#[tokio::test]
async fn a_repair_that_succeeds_after_a_failure_at_plaid_is_finished() {
    for order in [
        [("failed", 1), ("repaired", 6)],
        [("repaired", 6), ("failed", 1)],
    ] {
        let setup = setup();
        let connection = add_connection(&setup.path, "item-old", ACCESS_TOKEN);
        let fake = serve(vec![sessions(&order)]).await;
        let watcher = setup.watcher(&fake);
        setup.repairing(connection, LATER).await;
        watcher.resume().await;
        setup.until(&[("finished", false)]).await;
        watcher.stop().await;
    }
}

#[tokio::test]
async fn a_failure_at_plaid_ends_a_sign_in_beside_sessions_that_are_not_a_new_try() {
    let abandoned = ("waiting", 1);
    for order in [
        vec![abandoned, ("failed", 6)],
        vec![("failed", 6), abandoned],
        vec![("failed", 1), ("waiting", 6), ("failed", 11)],
        vec![("failed", 11), ("waiting", 6), ("failed", 1)],
        vec![("exited", 1), ("failed", 6)],
        vec![("failed", 6), ("exited", 1)],
        vec![("failed", 1), ("exited", 6)],
        vec![("exited", 6), ("failed", 1)],
    ] {
        let setup = setup();
        let fake = serve(vec![sessions(&order), waiting(), waiting(), waiting()]).await;
        let watcher = setup.watcher(&fake);
        let session = setup.stored(LATER).await;
        watcher.resume().await;
        setup.until(&[("cancelled", false)]).await;
        watcher.stop().await;
        let answer = answer(&setup, &session).await;
        assert_eq!(answer["error_code"], "INSTITUTION_DOWN", "{order:?}");
    }
}

#[tokio::test]
async fn a_success_with_no_public_token_ends_a_connect_beside_sessions_that_are_not_a_new_try() {
    let abandoned = ("waiting", 1);
    // The session of the fixture named repaired finished with no public token.
    for order in [
        vec![abandoned, ("repaired", 6)],
        vec![("repaired", 6), abandoned],
        vec![("repaired", 1), ("waiting", 6), ("repaired", 11)],
        vec![("repaired", 11), ("waiting", 6), ("repaired", 1)],
        vec![("repaired", 1), ("exited", 6)],
        vec![("failed", 1), ("repaired", 6)],
        vec![("repaired", 1), ("failed", 6)],
    ] {
        let setup = setup();
        let fake = serve(vec![sessions(&order), waiting(), waiting(), waiting()]).await;
        let watcher = setup.watcher(&fake);
        let session = setup.stored(LATER).await;
        watcher.resume().await;
        setup.until(&[("cancelled", false)]).await;
        watcher.stop().await;
        let answer = answer(&setup, &session).await;
        assert_eq!(answer["error_code"], "NO_PUBLIC_TOKEN", "{order:?}");
    }
}

#[tokio::test]
async fn a_connect_whose_public_token_comes_later_than_its_finish_is_stored() {
    let now = jiff::Timestamp::now().to_string();
    for finished_at in [now.as_str(), "placeholder text, not a time"] {
        for results in [
            serde_json::Value::Null,
            serde_json::json!({"item_add_results": [{"public_token": null}]}),
        ] {
            let session = serde_json::json!({"finished_at": finished_at, "results": results});
            let setup = setup();
            let fake = serve(vec![
                Reply::ok(finished_session(session.clone())),
                Reply::ok(finished_session(session)),
                connected(),
                exchanged(),
                accounts(),
            ])
            .await;
            let watcher = setup.watcher(&fake);
            setup.stored(LATER).await;
            watcher.resume().await;
            setup.until(&[("finished", false)]).await;
            watcher.stop().await;
            assert_eq!(live_connections(&setup), 1, "{finished_at}");
        }
    }
}

#[tokio::test]
async fn a_connect_finished_at_an_unknown_time_beside_an_older_session_waits_for_its_public_token()
{
    let session = |name: &str| -> serde_json::Value {
        let answer: serde_json::Value =
            serde_json::from_str(&fixture(&format!("link_token_get_{name}.json"))).unwrap();
        answer["link_sessions"][0].clone()
    };
    for older in ["repaired", "failed"] {
        let mut latest = session("repaired");
        latest["finished_at"] = "placeholder text, not a time".into();
        for both in [
            [session(older), latest.clone()],
            [latest.clone(), session(older)],
        ] {
            let answer = serde_json::json!({ "link_sessions": both }).to_string();
            let setup = setup();
            let fake = serve(vec![
                Reply::ok(answer),
                connected(),
                exchanged(),
                accounts(),
            ])
            .await;
            let watcher = setup.watcher(&fake);
            setup.stored(LATER).await;
            watcher.resume().await;
            setup.until(&[("finished", false)]).await;
            watcher.stop().await;
            assert_eq!(live_connections(&setup), 1, "{older}");
        }
    }
}

#[tokio::test]
async fn a_connect_with_no_public_token_ends_30_seconds_after_its_finish() {
    let finish = "2026-12-08T10:05:00Z";
    for (finished_at, now, state) in [
        (finish, "2026-12-08T10:05:29Z", "waiting"),
        (finish, "2026-12-08T10:05:30Z", "cancelled"),
        // The clock of this machine runs behind Plaid's.
        (finish, "2026-12-08T10:04:00Z", "waiting"),
        ("9999-12-30T22:00:00Z", finish, "waiting"),
    ] {
        let setup = setup();
        let answer = finished_session(serde_json::json!({"finished_at": finished_at}));
        let fake = serve(vec![Reply::ok(answer)]).await;
        let session = setup.stored(LATER).await;
        let token = session.link_token.clone();
        let mut claim = super::Claim::take(&Arc::default(), token).unwrap();
        super::step(
            &setup.database,
            &Bank::new(Some(fake.client())),
            &session,
            &mut claim,
            super::Watch::Waiting,
            now.parse().unwrap(),
        )
        .await;
        assert_eq!(sign_ins(&setup.path), [(state.to_owned(), false)], "{now}");
    }
}

#[tokio::test]
async fn a_success_with_no_public_token_and_no_known_end_ends_only_with_the_address() {
    let unreadable = serde_json::json!({"finished_at": "placeholder text, not a time"});
    for answer in [
        sessions(&[("repaired", 1), ("waiting", 6)]),
        Reply::ok(finished_session(unreadable)),
    ] {
        let (captured, _guard) = capture();
        let setup = setup();
        let fake = serve(vec![answer]).await;
        let watcher = setup.watcher(&fake);
        setup.stored(EXPIRED).await;
        watcher.resume().await;
        setup.until(&[("expired", false)]).await;
        watcher.stop().await;
        let logged = captured.text();
        assert!(logged.contains("no public token"), "{logged}");
        assert!(!logged.contains("sentinel"), "{logged}");
    }
}

#[tokio::test]
async fn a_repair_finished_beside_an_open_session_is_finished() {
    let setup = setup();
    let connection = add_connection(&setup.path, "item-old", ACCESS_TOKEN);
    let fake = serve(vec![sessions(&[("repaired", 1), ("waiting", 6)])]).await;
    let watcher = setup.watcher(&fake);
    setup.repairing(connection, LATER).await;
    watcher.resume().await;
    setup.until(&[("finished", false)]).await;
    watcher.stop().await;
}

#[tokio::test]
async fn an_answer_that_ends_a_connect_does_not_end_one_the_owner_is_trying_again() {
    for order in [
        [("failed", 1), ("waiting", 6)],
        [("waiting", 6), ("failed", 1)],
        [("repaired", 1), ("waiting", 6)],
        [("waiting", 6), ("repaired", 1)],
    ] {
        let setup = setup();
        let fake = serve(vec![sessions(&order), connected(), exchanged(), accounts()]).await;
        let watcher = setup.watcher(&fake);
        setup.stored(LATER).await;
        watcher.resume().await;
        setup.until(&[("finished", false)]).await;
        watcher.stop().await;
    }
}

#[tokio::test]
async fn a_cancelled_connect_that_failed_at_plaid_is_still_asked_about() {
    let setup = setup();
    let fake = serve(vec![failed_at_plaid(), connected(), exchanged(), removed()]).await;
    let watcher = setup.watcher(&fake);
    let session = setup.stored(LATER).await;
    setup.cancel(&session).await;
    watcher.watch(session);
    calls(&fake, 4).await;
    watcher.stop().await;
    assert_eq!(sign_ins(&setup.path), [("cancelled".to_owned(), false)]);
    assert_eq!(paths(fake)[3], "/item/remove");
}

#[tokio::test]
async fn a_cancelled_connect_that_failed_at_plaid_is_settled_once_its_address_expired() {
    let setup = setup();
    // The replies after the first are served only if the sign-in were still watched.
    let fake = serve(vec![failed_at_plaid(), waiting(), waiting()]).await;
    let watcher = setup.watcher(&fake);
    let session = setup.stored(&from_now(-1000)).await;
    setup.cancel(&session).await;
    watcher.watch(session);
    until_settled(&setup).await;
    tokio::time::sleep(EVERY * 10).await;
    watcher.stop().await;
    assert_eq!(paths(fake), ["/link/token/get"]);
}

#[tokio::test]
async fn a_failure_at_plaid_read_too_late_changes_no_sign_in() {
    for replaced in [false, true] {
        let setup = setup();
        let slow = failed_at_plaid().after(Duration::from_millis(500));
        let fake = serve(vec![slow]).await;
        let watcher = setup.watcher(&fake);
        let session = setup.stored(LATER).await;
        watcher.resume().await;
        calls(&fake, 1).await;
        let state = if replaced {
            setup.replace_sign_in();
            "waiting"
        } else {
            setup.cancel(&session).await;
            "cancelled"
        };
        watcher.stop().await;
        assert_eq!(sign_ins(&setup.path), [(state.to_owned(), false)]);
        let answer = answer(&setup, &session).await;
        assert!(answer["error_code"].is_null(), "{answer}");
    }
}

/// Plaid's documented refusal once the connections of the Trial plan are used.
fn at_trial_limit() -> Reply {
    Reply::status(429, fixture("error_trial_connection_limit.json"))
}

#[tokio::test]
async fn a_connect_whose_exchange_plaid_refuses_at_the_trial_limit_ends_for_good() {
    // With the long interval only the step that is refused runs before the server stops.
    for every in [EVERY, Duration::from_secs(3600)] {
        for cancelled in [false, true] {
            let (captured, _guard) = capture();
            let setup = setup();
            let session = setup.stored(LATER).await;
            if cancelled {
                setup.cancel(&session).await;
            }
            let fake = serve(vec![
                connected(),
                at_trial_limit(),
                // Served only if the refused exchange were tried again.
                connected(),
                exchanged(),
            ])
            .await;
            let watcher = SignIns::new(
                Arc::clone(&setup.database),
                Arc::new(Bank::new(Some(fake.client()))),
                every,
            );
            watcher.watch(session.clone());
            calls(&fake, 2).await;
            tokio::time::sleep(EVERY * 10).await;
            watcher.stop().await;
            assert_eq!(
                paths(fake),
                ["/link/token/get", "/item/public_token/exchange"]
            );
            assert_eq!(sign_ins(&setup.path), [("cancelled".to_owned(), false)]);
            assert_eq!(settled(&setup.path), 1, "{every:?} {cancelled}");
            setup.asks_nothing_after_a_start().await;
            // A connect the owner cancelled keeps no code; its reason is in the log.
            let code = (!cancelled).then_some("TRIAL_CONNECTION_LIMIT");
            assert_eq!(
                answer(&setup, &session).await["error_code"],
                serde_json::json!(code)
            );
            let logged = captured.text();
            assert!(logged.contains("TRIAL_CONNECTION_LIMIT"), "{logged}");
            assert!(!logged.contains("sentinel"), "{logged}");
        }
    }
}

#[tokio::test]
async fn a_late_public_token_refused_at_the_trial_limit_replaces_the_code_of_the_ended_sign_in() {
    for ending in endings() {
        let (captured, _guard) = capture();
        let setup = setup();
        let session = setup.stored(LATER).await;
        end_at_plaid(&setup, session.clone(), ending).await;
        let fake = serve(vec![
            connected(),
            at_trial_limit(),
            // Served only if the refused exchange were tried again.
            connected(),
            exchanged(),
        ])
        .await;
        let watcher = setup.watcher(&fake);
        watcher.resume().await;
        until_settled(&setup).await;
        tokio::time::sleep(EVERY * 10).await;
        watcher.stop().await;
        assert_eq!(
            paths(fake),
            ["/link/token/get", "/item/public_token/exchange"]
        );
        let answer = answer(&setup, &session).await;
        assert_eq!(answer["state"], "cancelled");
        assert_eq!(answer["error_code"], "TRIAL_CONNECTION_LIMIT");
        setup.asks_nothing_after_a_start().await;
        let logged = captured.text();
        for text in [logged, answer.to_string()] {
            assert!(!text.contains("sentinel"), "{text}");
        }
    }
}

#[tokio::test]
async fn a_refusal_at_the_trial_limit_leaves_a_replaced_sign_in_as_it_is() {
    let setup = setup();
    let session = setup.stored(LATER).await;
    let [_, finished_without_a_token] = endings();
    end_at_plaid(&setup, session.clone(), finished_without_a_token).await;
    setup.replace_sign_in();
    let fake = serve(vec![connected(), at_trial_limit()]).await;
    let watcher = setup.watcher(&fake);
    watcher.watch(session.clone());
    calls(&fake, 2).await;
    tokio::time::sleep(EVERY * 10).await;
    watcher.stop().await;
    assert_eq!(
        answer(&setup, &session).await["error_code"],
        "NO_PUBLIC_TOKEN"
    );
}

#[tokio::test]
async fn a_refusal_at_the_trial_limit_gives_no_code_to_a_sign_in_a_restore_cancelled() {
    let setup = setup();
    let session = setup.stored(LATER).await;
    let saved = setup.saved().await;
    let [_, finished_without_a_token] = endings();
    end_at_plaid(&setup, session.clone(), finished_without_a_token).await;
    // The backup holds the sign-in as waiting, so the restore cancels it, with no code.
    setup.restored(&saved).await;
    let fake = serve(vec![connected(), at_trial_limit()]).await;
    let watcher = setup.watcher(&fake);
    watcher.resume().await;
    calls(&fake, 2).await;
    tokio::time::sleep(EVERY * 10).await;
    watcher.stop().await;
    assert!(answer(&setup, &session).await["error_code"].is_null());
}

#[tokio::test]
async fn a_refused_public_token_of_a_replaced_sign_in_is_not_logged_as_a_cancel() {
    let (captured, _guard) = capture();
    let setup = setup();
    let session = setup.stored(LATER).await;
    setup.replace_sign_in();
    let fake = serve(vec![
        connected(),
        Reply::status(400, fixture("error_invalid_public_token.json")),
    ])
    .await;
    let watcher = setup.watcher(&fake);
    watcher.watch(session);
    calls(&fake, 2).await;
    tokio::time::sleep(EVERY * 10).await;
    watcher.stop().await;
    let logged = captured.text();
    assert!(logged.contains("cancelled or replaced"), "{logged}");
    assert!(logged.contains("may still hold"), "{logged}");
    assert!(!logged.contains("sentinel"), "{logged}");
}

#[tokio::test]
async fn a_finished_connect_whose_exchange_plaid_rate_limits_otherwise_is_exchanged_again() {
    for body in [
        fixture("error_rate_limit.json"),
        "{}".to_owned(),
        "not json".to_owned(),
    ] {
        let setup = setup();
        let fake = serve(vec![
            connected(),
            Reply::status(429, body),
            connected(),
            exchanged(),
            accounts(),
        ])
        .await;
        let watcher = setup.watcher(&fake);
        setup.stored(LATER).await;
        watcher.resume().await;
        setup.until(&[("finished", false)]).await;
        watcher.stop().await;
    }
}

#[tokio::test]
async fn a_sign_in_that_ends_on_plaid_s_page_at_the_trial_limit_keeps_that_code() {
    let setup = setup();
    let session = setup.stored(LATER).await;
    let ending = failed_with(&serde_json::json!("TRIAL_CONNECTION_LIMIT"));
    end_at_plaid(&setup, session.clone(), ending).await;
    assert_eq!(
        answer(&setup, &session).await["error_code"],
        "TRIAL_CONNECTION_LIMIT"
    );
}
