use super::{KeysStored, SetPlaidKeysRequest, set_plaid_keys};
use crate::key_file::{self, PlaidKeys};
use crate::ops::{Agent, Caller, OpError};
use crate::plaid::tests::{Fake, Reply, fixture, serve};
use crate::plaid::{Bank, Environment, PlaidClient, PlaidError};
use crate::secret::Secret;
use crate::storage::testing::add_connection;
use crate::storage::{self, DATABASE_FILE, Database, KeyId, KeyKind, Opened};
use std::path::PathBuf;
use tempfile::TempDir;

const OLD_ID: &str = "sentinel-old-client-id";
const OLD_SECRET: &str = "sentinel-old-secret";
const NEW_ID: &str = "sentinel-new-client-id";
const NEW_SECRET: &str = "sentinel-new-secret";

struct Fixture {
    database: Database,
    path: PathBuf,
    dir: TempDir,
    bank: Bank,
}

fn setup() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(DATABASE_FILE);
    let Opened::Ready(database) = storage::open(&path).unwrap() else {
        panic!("a new database is never newer");
    };
    Fixture {
        database,
        path,
        dir,
        bank: Bank::default(),
    }
}

fn request(environment: Environment) -> SetPlaidKeysRequest {
    SetPlaidKeysRequest {
        environment,
        client_id: Secret::new(NEW_ID.to_owned()),
        secret: Secret::new(NEW_SECRET.to_owned()),
    }
}

/// Stores the old keys, as an earlier run of the prompt did.
fn store_old_keys(held: &Fixture) {
    key_file::write(
        held.dir.path(),
        &PlaidKeys {
            environment: Environment::Sandbox,
            client_id: Secret::new(OLD_ID.to_owned()),
            secret: Secret::new(OLD_SECRET.to_owned()),
        },
    )
    .unwrap();
}

/// Runs `set_plaid_keys` with a client for `fake` that carries the keys it is given.
async fn set(
    held: &Fixture,
    caller: Caller,
    request: SetPlaidKeysRequest,
    fake: &Fake,
) -> Result<KeysStored, OpError> {
    set_plaid_keys(
        &held.database,
        caller,
        request,
        &held.bank,
        held.dir.path(),
        |keys| Ok(fake.client_for(keys)),
        jiff::Timestamp::now(),
    )
    .await
}

fn stored_keys(held: &Fixture) -> Option<(Environment, String, String)> {
    key_file::read(held.dir.path()).unwrap().map(|keys| {
        (
            keys.environment,
            keys.client_id.expose().to_owned(),
            keys.secret.expose().to_owned(),
        )
    })
}

fn assert_no_key(printed: &str) {
    for key in [OLD_ID, OLD_SECRET, NEW_ID, NEW_SECRET, "sentinel"] {
        assert!(!printed.contains(key), "{key} printed in: {printed}");
    }
}

#[tokio::test]
async fn keys_plaid_accepts_are_stored_with_their_environment_and_used_from_then_on() {
    let held = setup();
    let fake = serve(vec![Reply::ok(fixture("link_token_create.json"))]).await;
    let stored = set(&held, Caller::Owner, request(Environment::Sandbox), &fake)
        .await
        .unwrap();
    assert_eq!(
        stored,
        KeysStored {
            environment: Environment::Sandbox,
            replaced: false,
        }
    );
    assert_no_key(&serde_json::to_string(&stored).unwrap());
    assert_eq!(
        stored_keys(&held),
        Some((
            Environment::Sandbox,
            NEW_ID.to_owned(),
            NEW_SECRET.to_owned()
        ))
    );
    let client = held.bank.client().expect("the server now holds a client");
    assert_eq!(client.environment(), Environment::Sandbox);
    let requests = fake.requests();
    assert_eq!(requests.len(), 1, "the keys are checked with one call");
    assert_eq!(requests[0].path, "/link/token/create");
    assert_eq!(requests[0].header("plaid-client-id"), Some(NEW_ID));
    assert_eq!(requests[0].header("plaid-secret"), Some(NEW_SECRET));
}

#[tokio::test]
async fn keys_that_work_replace_the_stored_ones() {
    let held = setup();
    store_old_keys(&held);
    let fake = serve(vec![Reply::ok(fixture("link_token_create.json"))]).await;
    let stored = set(&held, Caller::Owner, request(Environment::Sandbox), &fake)
        .await
        .unwrap();
    assert!(stored.replaced);
    assert_eq!(
        stored_keys(&held).map(|(_, id, secret)| (id, secret)),
        Some((NEW_ID.to_owned(), NEW_SECRET.to_owned()))
    );
}

#[tokio::test]
async fn keys_plaid_refuses_leave_the_stored_keys_and_the_client_as_they_were() {
    let held = setup();
    store_old_keys(&held);
    let fake = serve(vec![Reply::status(
        400,
        fixture("error_invalid_api_keys.json"),
    )])
    .await;
    let error = set(&held, Caller::Owner, request(Environment::Sandbox), &fake)
        .await
        .unwrap_err();
    assert_eq!(error.code(), "plaid_keys_refused");
    assert!(error.to_string().contains("INVALID_API_KEYS"), "{error}");
    assert_no_key(&format!("{error} {error:?} {}", error.hint()));
    assert_eq!(
        stored_keys(&held).map(|(_, id, _)| id),
        Some(OLD_ID.to_owned())
    );
    assert!(held.bank.client().is_none());
}

#[tokio::test]
async fn keys_a_request_cannot_carry_are_refused_and_nothing_is_stored() {
    let held = setup();
    let error = set_plaid_keys(
        &held.database,
        Caller::Owner,
        SetPlaidKeysRequest {
            environment: Environment::Sandbox,
            client_id: Secret::new("sentinel\nid".to_owned()),
            secret: Secret::new(NEW_SECRET.to_owned()),
        },
        &held.bank,
        held.dir.path(),
        |keys| {
            PlaidClient::new(
                keys.environment,
                None,
                keys.client_id.clone(),
                keys.secret.clone(),
            )
        },
        jiff::Timestamp::now(),
    )
    .await
    .unwrap_err();
    assert_eq!(error.code(), "plaid_keys_refused");
    assert_no_key(&format!("{error} {error:?}"));
    assert!(stored_keys(&held).is_none());
}

#[tokio::test]
async fn when_plaid_cannot_be_reached_the_stored_keys_stay() {
    let held = setup();
    store_old_keys(&held);
    let unreachable = Fake::unreachable().await;
    let error = set(
        &held,
        Caller::Owner,
        request(Environment::Sandbox),
        &unreachable,
    )
    .await
    .unwrap_err();
    assert_eq!(error.code(), "plaid_unreachable");
    assert_no_key(&format!("{error} {error:?}"));
    assert_eq!(
        stored_keys(&held).map(|(_, id, _)| id),
        Some(OLD_ID.to_owned())
    );
    assert!(held.bank.client().is_none());
}

#[tokio::test]
async fn keys_of_another_environment_than_the_stored_connections_are_refused_before_any_call() {
    let held = setup();
    add_connection(&held.path, "item-1", "sentinel-access-token");
    let fake = serve(vec![Reply::ok(fixture("link_token_create.json"))]).await;
    let error = set(
        &held,
        Caller::Owner,
        request(Environment::Production),
        &fake,
    )
    .await
    .unwrap_err();
    assert_eq!(error.code(), "plaid_environment_mismatch");
    assert!(stored_keys(&held).is_none());
    assert!(fake.requests().is_empty());
}

#[tokio::test]
async fn keys_of_the_stored_connections_environment_are_accepted() {
    let held = setup();
    add_connection(&held.path, "item-1", "sentinel-access-token");
    let fake = serve(vec![Reply::ok(fixture("link_token_create.json"))]).await;
    set(&held, Caller::Owner, request(Environment::Sandbox), &fake)
        .await
        .unwrap();
}

#[tokio::test]
async fn an_agent_may_not_set_the_keys() {
    let held = setup();
    let fake = serve(vec![Reply::ok(fixture("link_token_create.json"))]).await;
    let agent = Caller::Agent(Agent {
        id: KeyId(1),
        name: "claude".to_owned(),
        kind: KeyKind::Full,
    });
    let error = set(&held, agent, request(Environment::Sandbox), &fake)
        .await
        .unwrap_err();
    assert_eq!(error.code(), "not_allowed");
    assert!(stored_keys(&held).is_none());
    assert!(fake.requests().is_empty());
}

#[tokio::test]
async fn a_client_that_cannot_be_built_is_an_internal_error_and_nothing_is_stored() {
    let held = setup();
    let error = set_plaid_keys(
        &held.database,
        Caller::Owner,
        request(Environment::Sandbox),
        &held.bank,
        held.dir.path(),
        |_| Err(PlaidError::Unreadable),
        jiff::Timestamp::now(),
    )
    .await
    .unwrap_err();
    assert_eq!(error.code(), "plaid_unreachable");
    assert!(stored_keys(&held).is_none());
}

#[test]
fn the_request_is_read_from_json_and_prints_no_key() {
    let request: SetPlaidKeysRequest = serde_json::from_str(
        r#"{"environment": "production", "client_id": "sentinel-new-client-id", "secret": "sentinel-new-secret"}"#,
    )
    .unwrap();
    assert_eq!(request.environment, Environment::Production);
    assert_eq!(request.client_id.expose(), NEW_ID);
    assert_eq!(request.secret.expose(), NEW_SECRET);
    assert_no_key(&format!("{request:?}"));
    let sent = serde_json::to_value(&request).unwrap();
    assert_eq!(sent["client_id"], NEW_ID, "the tool sends the keys it read");
    assert!(
        serde_json::from_str::<SetPlaidKeysRequest>(
            r#"{"environment": "sandbox", "client_id": "a", "secret": "b", "extra": 1}"#
        )
        .is_err()
    );
}

#[tokio::test]
async fn an_outage_or_a_rate_limit_at_plaid_is_unreachable_and_keeps_the_stored_keys() {
    for status in [429, 500, 503] {
        let held = setup();
        store_old_keys(&held);
        let fake = serve(vec![Reply::status(
            status,
            fixture("error_rate_limit.json"),
        )])
        .await;
        let error = set(&held, Caller::Owner, request(Environment::Sandbox), &fake)
            .await
            .unwrap_err();
        assert_eq!(error.code(), "plaid_unreachable", "status {status}");
        assert_eq!(
            stored_keys(&held).map(|(_, id, _)| id),
            Some(OLD_ID.to_owned())
        );
        assert!(held.bank.client().is_none());
    }
}
