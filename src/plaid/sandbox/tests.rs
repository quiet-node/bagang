//! Offline tests of the Sandbox helpers: the scrubber, the recorder, the Sandbox-only calls, the key check, the by-hand run's checks before it starts, and the lines a run prints. No test here calls the network or reads a real key.

use super::{
    Fail, Leg, RecordError, Recorder, by_hand_setup, empty, line, open_line, sandbox_keys, scrub,
};
use crate::key_file::{self, PlaidKeys};
use crate::ops::OpError;
use crate::plaid::tests::{
    ACCESS_TOKEN, CLIENT_ID, Reply, SECRET, access_token, assert_no_secret, fixture, serve,
};
use crate::plaid::{Environment, PlaidClient, PlaidCode, PlaidError};
use crate::secret::Secret;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::Arc;

fn keys() -> [Secret; 2] {
    [
        Secret::new(CLIENT_ID.to_owned()),
        Secret::new(SECRET.to_owned()),
    ]
}

/// Scrubs the text of `bodies` with the stand-in keys.
fn scrub_all(bodies: &[Value]) -> Result<Vec<String>, RecordError> {
    let texts: Vec<String> = bodies.iter().map(Value::to_string).collect();
    let texts: Vec<&str> = texts.iter().map(String::as_str).collect();
    let [client_id, secret] = keys();
    scrub(&texts, &[&client_id, &secret])
}

/// Scrubs `bodies` with the stand-in keys and parses each result again.
fn scrubbed(bodies: &[Value]) -> Vec<Value> {
    scrub_all(bodies)
        .unwrap()
        .iter()
        .map(|text| serde_json::from_str(text).unwrap())
        .collect()
}

fn refused(bodies: &[Value]) -> bool {
    matches!(scrub_all(bodies), Err(RecordError::Remains))
}

/// The names of the files in `dir`, sorted.
fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

/// Whether `text` is a line the Sandbox workflow prints: `LEG <name> ok` or `LEG <name> fail <CODE>`.
fn printable(text: &str) -> bool {
    let Some(rest) = text.strip_prefix("LEG ") else {
        return false;
    };
    let mut words = rest.split(' ');
    let name = words.next().unwrap_or_default();
    let named = !name.is_empty() && name.bytes().all(|b| b.is_ascii_lowercase() || b == b'_');
    match (words.next(), words.next(), words.next()) {
        (Some("ok"), None, None) => named,
        (Some("fail"), Some(code), None) => named && PlaidCode::parse(code).is_some(),
        _ => false,
    }
}

#[test]
fn each_token_and_identifier_becomes_a_placeholder_named_for_its_kind() {
    let exchange = json!({
        "access_token": "access-sandbox-0f3c9a",
        "item_id": "item-live-1",
        "request_id": "request-live-1"
    });
    let created = json!({
        "public_token": "public-sandbox-77ab",
        "link_token": "link-sandbox-55cd",
        "request_id": "request-live-2"
    });
    let scrubbed = scrubbed(&[exchange, created]);
    assert_eq!(
        scrubbed[0],
        json!({
            "access_token": "access-token-placeholder-1",
            "item_id": "item-placeholder-1",
            "request_id": "request-placeholder-1"
        })
    );
    assert_eq!(
        scrubbed[1],
        json!({
            "public_token": "public-token-placeholder-1",
            "link_token": "link-token-placeholder-1",
            "request_id": "request-placeholder-2"
        })
    );
}

#[test]
fn one_original_keeps_one_placeholder_across_fields_and_responses() {
    let first = json!({
        "accounts": [{"account_id": "acc-live-1", "persistent_account_id": "persist-live-1"}],
        "added": [
            {"transaction_id": "tx-live-1", "account_id": "acc-live-1", "pending": true, "pending_transaction_id": null},
            {"transaction_id": "tx-live-2", "account_id": "acc-live-2", "pending": false, "pending_transaction_id": null}
        ],
        "next_cursor": "cursor-live-1",
        "request_id": "request-live-1"
    });
    let second = json!({
        "added": [{"transaction_id": "tx-live-3", "account_id": "acc-live-1", "pending": false, "pending_transaction_id": "tx-live-1"}],
        "removed": [{"transaction_id": "tx-live-1", "account_id": "acc-live-1"}],
        "next_cursor": "",
        "item": {"item_id": "item-live-1"},
        "request_id": "request-live-2"
    });
    let scrubbed = scrubbed(&[first, second]);
    let pending = &scrubbed[0]["added"][0]["transaction_id"];
    assert_eq!(scrubbed[1]["added"][0]["pending_transaction_id"], *pending);
    assert_eq!(scrubbed[1]["removed"][0]["transaction_id"], *pending);
    let checking = &scrubbed[0]["accounts"][0]["account_id"];
    assert_eq!(scrubbed[0]["added"][0]["account_id"], *checking);
    assert_eq!(scrubbed[1]["added"][0]["account_id"], *checking);
    assert_ne!(scrubbed[0]["added"][1]["account_id"], *checking);
    let transactions: Vec<&Value> = [
        &scrubbed[0]["added"][0]["transaction_id"],
        &scrubbed[0]["added"][1]["transaction_id"],
        &scrubbed[1]["added"][0]["transaction_id"],
    ]
    .into();
    assert_ne!(transactions[0], transactions[1]);
    assert_ne!(transactions[1], transactions[2]);
    assert_ne!(transactions[0], transactions[2]);
    for placeholder in transactions {
        assert!(
            placeholder
                .as_str()
                .unwrap()
                .starts_with("transaction-placeholder-"),
            "{placeholder}"
        );
    }
    assert_eq!(
        scrubbed[0]["added"][0]["pending_transaction_id"],
        Value::Null
    );
    assert_eq!(scrubbed[0]["next_cursor"], "cursor-placeholder-1");
    assert_eq!(scrubbed[1]["next_cursor"], "");
    assert_eq!(scrubbed[1]["item"]["item_id"], "item-placeholder-1");
    assert_eq!(
        scrubbed[0]["accounts"][0]["persistent_account_id"],
        "persistent-account-placeholder-1"
    );
    assert_eq!(scrubbed[0]["added"][0]["pending"], true);
    let text = format!("{scrubbed:?}");
    assert!(!text.contains("live"), "{text}");
}

#[test]
fn a_token_inside_other_text_is_replaced_where_it_stands() {
    let body = json!({
        "link_token": "link-sandbox-55cd",
        "display_message": "the token link-sandbox-55cd expired",
        "error_message": "client sentinel-client-id, secret sentinel-plaid-secret"
    });
    let scrubbed = scrubbed(&[body]);
    assert_eq!(
        scrubbed[0]["display_message"],
        "the token link-token-placeholder-1 expired"
    );
    assert_eq!(
        scrubbed[0]["error_message"],
        "client key-placeholder-1, secret key-placeholder-2"
    );
    assert_no_secret(&scrubbed[0].to_string());
}

#[test]
fn a_hosted_link_address_and_any_text_holding_its_host_are_replaced_whole() {
    let created = json!({
        "hosted_link_url": "https://secure.plaid.example/hl/abc123",
        "link_token": "link-sandbox-55cd"
    });
    let got = json!({
        "metadata": {"redirect": "https://secure.plaid.example/hl/other456?x=1"},
        "link_sessions": [{"link_session_id": "session-live-1", "events": []}]
    });
    let scrubbed = scrubbed(&[created, got]);
    assert_eq!(
        scrubbed[0]["hosted_link_url"],
        "https://hosted.plaid.example/link/placeholder-1"
    );
    assert_eq!(
        scrubbed[1]["metadata"]["redirect"],
        "https://hosted.plaid.example/link/placeholder-2"
    );
    assert_eq!(
        scrubbed[1]["link_sessions"][0]["link_session_id"],
        "link-session-placeholder-1"
    );
    let text = format!("{scrubbed:?}");
    for original in [
        "secure.plaid.example",
        "abc123",
        "other456",
        "session-live-1",
    ] {
        assert!(!text.contains(original), "{original} in {text}");
    }
}

#[test]
fn an_original_that_the_scrubber_cannot_reach_refuses_the_write() {
    // An object key is never rewritten, so an identifier used as a key stays and is caught.
    assert!(refused(&[json!({
        "account_id": "acc-live-1",
        "balances_by_account": {"acc-live-1": 1}
    })]));
    // A key the scrubber was given, sitting in a field name.
    assert!(refused(&[json!({ SECRET: true })]));
    // The host of a hosted-link address, sitting in a field name.
    assert!(refused(&[json!({
        "hosted_link_url": "https://secure.plaid.example/hl/abc123",
        "seen": {"secure.plaid.example": true}
    })]));
}

#[test]
fn a_sandbox_or_production_token_shape_left_anywhere_refuses_the_write() {
    for kind in ["access", "public", "link"] {
        for environment in ["sandbox", "production"] {
            let token = format!("{kind}-{environment}-0f3c9a");
            assert!(refused(&[json!({ "note": token })]), "{token}");
            assert!(refused(&[json!({ token.clone(): 1 })]), "{token}");
        }
    }
    assert!(!refused(&[json!({ "note": "access-token-placeholder-1" })]));
}

#[test]
fn every_identifier_of_a_finished_session_and_of_a_transaction_becomes_a_placeholder() {
    // A finished session's answer to `/link/token/get`, as a connect gives it; a finished repair holds the same fields with no public token.
    let session = json!({
        "link_token": "link-sandbox-55cd",
        "link_sessions": [{
            "link_session_id": "session-live-1",
            "events": [{
                "event_id": "event-live-1",
                "event_name": "HANDOFF",
                "event_metadata": {"institution_id": "ins_live_1", "request_id": "request-live-1"}
            }],
            "finished_at": "2026-12-13T10:05:00Z",
            "on_success": {
                "metadata": {
                    "accounts": [{"id": "acc-live-1", "mask": "0000", "name": "Plaid Checking"}],
                    "institution": {"institution_id": "ins_live_1", "name": "First Platypus Bank"}
                },
                "public_token": "public-sandbox-77ab"
            },
            "results": {"item_add_results": []}
        }],
        "request_id": "request-live-2"
    });
    let synced = json!({
        "accounts": [{"account_id": "acc-live-1"}],
        "added": [{
            "transaction_id": "tx-live-1",
            "account_id": "acc-live-1",
            "merchant_entity_id": "entity-live-1",
            "counterparties": [
                {"entity_id": "entity-live-1", "name": "Merchant"},
                {"entity_id": "entity-live-2", "name": "Other"}
            ]
        }],
        "item": {"item_id": "item-live-1", "institution_id": "ins_live_1"},
        "request_id": "request-live-3"
    });
    let scrubbed = scrubbed(&[session, synced]);
    let text = format!("{scrubbed:?}");
    assert!(!text.contains("live"), "{text}");

    let finished = &scrubbed[0]["link_sessions"][0];
    assert_eq!(finished["events"][0]["event_id"], "event-placeholder-1");
    let account = &finished["on_success"]["metadata"]["accounts"][0];
    // The bare `id` of a session's account is the account's identifier, so both keep one placeholder.
    assert_eq!(account["id"], "account-placeholder-1");
    assert_eq!(scrubbed[1]["accounts"][0]["account_id"], account["id"]);
    assert_eq!(account["name"], "Plaid Checking");
    let institution = &finished["on_success"]["metadata"]["institution"];
    assert_eq!(institution["institution_id"], "institution-placeholder-1");
    assert_eq!(institution["name"], "First Platypus Bank");
    assert_eq!(
        finished["events"][0]["event_metadata"]["institution_id"],
        "institution-placeholder-1"
    );
    assert_eq!(
        scrubbed[1]["item"]["institution_id"],
        "institution-placeholder-1"
    );
    let added = &scrubbed[1]["added"][0];
    assert_eq!(added["merchant_entity_id"], "entity-placeholder-1");
    assert_eq!(
        added["counterparties"][0]["entity_id"],
        "entity-placeholder-1"
    );
    assert_eq!(
        added["counterparties"][1]["entity_id"],
        "entity-placeholder-2"
    );
}

#[tokio::test]
async fn an_amount_keeps_its_text_exactly_as_received() {
    // Read as floating-point numbers, these amounts would be written 72.1, -1500.0, and 0.3.
    let body = r#"{"added": [{"transaction_id": "tx-live-1", "amount": 72.10}, {"transaction_id": "tx-live-2", "amount": -1500.00}, {"transaction_id": "tx-live-3", "amount": 0.30000000000000000001}], "total": 9007199254740993, "pending": true, "next": null, "request_id": "request-live-1"}"#;
    let fake = serve(vec![Reply::ok(body)]).await;
    let recorder = Arc::new(Recorder::default());
    let client = fake.client().recording(Arc::clone(&recorder));
    client.remove(&access_token()).await.unwrap();
    let dir = tempfile::tempdir().unwrap();
    let [client_id, secret] = keys();
    assert_eq!(
        recorder.write(dir.path(), &[&client_id, &secret]).unwrap(),
        1
    );
    let written = std::fs::read_to_string(dir.path().join("01_item_remove_200.json")).unwrap();
    for kept in [
        r#""amount": 72.10"#,
        r#""amount": -1500.00"#,
        r#""amount": 0.30000000000000000001"#,
        r#""total": 9007199254740993"#,
        r#""pending": true"#,
        r#""next": null"#,
        r#""transaction_id": "transaction-placeholder-2""#,
    ] {
        assert!(written.contains(kept), "{kept} not in {written}");
    }
    assert!(!written.contains("live"), "{written}");
    assert!(written.ends_with('\n'));
}

#[tokio::test]
async fn the_recorder_sees_every_answer_before_its_status_is_judged() {
    let fake = serve(vec![
        Reply::ok(fixture("item_remove.json")),
        Reply::status(400, fixture("error_item_login_required.json")),
    ])
    .await;
    let recorder = Arc::new(Recorder::default());
    let client = fake.client().recording(Arc::clone(&recorder));
    client.remove(&access_token()).await.unwrap();
    let error = client.remove(&access_token()).await.unwrap_err();
    assert!(matches!(error, PlaidError::LoginRequired), "{error:?}");
    assert_no_secret(&format!("{recorder:?} {client:?}"));

    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("recorded");
    let [client_id, secret] = keys();
    assert_eq!(recorder.write(&out, &[&client_id, &secret]).unwrap(), 2);
    let names = names(&out);
    assert_eq!(
        names,
        ["01_item_remove_200.json", "02_item_remove_400.json"]
    );
    let refused: Value =
        serde_json::from_str(&std::fs::read_to_string(out.join(&names[1])).unwrap()).unwrap();
    assert_eq!(refused["error_code"], "ITEM_LOGIN_REQUIRED");
    assert_eq!(refused["request_id"], "request-placeholder-2");
}

#[tokio::test]
async fn nothing_is_written_when_one_answer_cannot_be_scrubbed() {
    let exchanged = json!({
        "access_token": "access-sandbox-0f3c9a",
        "item_id": "item-live-1",
        "request_id": "request-live-1"
    });
    let fake = serve(vec![
        Reply::ok(exchanged.to_string()),
        Reply::ok(r#"{"note": "access-sandbox-unknown-1", "request_id": "request-live-2"}"#),
        Reply::status(500, "<html>sentinel-access-token</html>"),
    ])
    .await;
    let recorder = Arc::new(Recorder::default());
    let client = fake.client().recording(Arc::clone(&recorder));
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("recorded");
    let [client_id, secret] = keys();
    client
        .exchange(&Secret::new("public-sandbox-77ab".to_owned()))
        .await
        .unwrap();
    // A token shape in a field the scrubber does not know stays, so the write is refused.
    client.remove(&access_token()).await.unwrap();
    let error = recorder.write(&out, &[&client_id, &secret]).unwrap_err();
    assert!(matches!(error, RecordError::Remains), "{error:?}");
    assert!(!out.exists());
    // An answer that is not JSON cannot be scrubbed at all.
    client.remove(&access_token()).await.unwrap_err();
    let error = recorder.write(&out, &[&client_id, &secret]).unwrap_err();
    assert!(matches!(error, RecordError::NotJson), "{error:?}");
    assert!(!out.exists());
    assert_no_secret(&format!("{error} {error:?}"));
}

#[tokio::test]
async fn a_clean_recording_holds_no_original_and_is_never_written_twice() {
    let exchanged = json!({
        "access_token": "access-token-live-0f3c9a",
        "item_id": "item-live-1",
        "request_id": "request-live-1"
    });
    let fake = serve(vec![Reply::ok(exchanged.to_string())]).await;
    let recorder = Arc::new(Recorder::default());
    let client = fake.client().recording(Arc::clone(&recorder));
    let connection = client
        .exchange(&Secret::new("public-live".to_owned()))
        .await
        .unwrap();
    assert_eq!(connection.access_token.expose(), "access-token-live-0f3c9a");
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("recorded");
    let [client_id, secret] = keys();
    assert_eq!(recorder.write(&out, &[&client_id, &secret]).unwrap(), 1);
    let written =
        std::fs::read_to_string(out.join("01_item_public_token_exchange_200.json")).unwrap();
    assert!(!written.contains("live"), "{written}");
    assert!(written.ends_with('\n'));
    let error = recorder.write(&out, &[&client_id, &secret]).unwrap_err();
    assert!(matches!(error, RecordError::NotEmpty), "{error:?}");
    assert_eq!(names(&out), ["01_item_public_token_exchange_200.json"]);
}

#[tokio::test]
async fn a_record_folder_that_holds_anything_is_refused_before_anything_is_written() {
    let fake = serve(vec![Reply::ok(fixture("item_remove.json"))]).await;
    let recorder = Arc::new(Recorder::default());
    let client = fake.client().recording(Arc::clone(&recorder));
    client.remove(&access_token()).await.unwrap();
    let dir = tempfile::tempdir().unwrap();
    assert!(empty(dir.path()).is_ok());
    assert!(empty(&dir.path().join("not-made")).is_ok());
    std::fs::write(dir.path().join("earlier.json"), "{}").unwrap();
    assert!(matches!(empty(dir.path()), Err(RecordError::NotEmpty)));
    let [client_id, secret] = keys();
    let error = recorder
        .write(dir.path(), &[&client_id, &secret])
        .unwrap_err();
    assert!(matches!(error, RecordError::NotEmpty), "{error:?}");
    assert_eq!(Fail::from(error).code(), "RECORD_DIR_NOT_EMPTY");
    assert_eq!(names(dir.path()), ["earlier.json"]);
}

#[tokio::test]
async fn a_client_not_asked_to_record_records_nothing() {
    let built = PlaidClient::new(
        Environment::Sandbox,
        Secret::new(CLIENT_ID.to_owned()),
        Secret::new(SECRET.to_owned()),
    )
    .unwrap();
    assert!(built.recorder.is_none());
    let fake = serve(vec![
        Reply::ok(fixture("item_remove.json")),
        Reply::status(400, fixture("error_item_login_required.json")),
        Reply::ok(fixture("item_remove.json")),
    ])
    .await;
    let recorder = Arc::new(Recorder::default());
    let recording = fake.client().recording(Arc::clone(&recorder));
    let plain = fake.client();
    assert!(plain.recorder.is_none());
    plain.remove(&access_token()).await.unwrap();
    plain.remove(&access_token()).await.unwrap_err();
    recording.remove(&access_token()).await.unwrap();
    let dir = tempfile::tempdir().unwrap();
    let [client_id, secret] = keys();
    // Only the answer the recording client received is kept: the plain client's success and refusal are not.
    assert_eq!(
        recorder.write(dir.path(), &[&client_id, &secret]).unwrap(),
        1
    );
    assert_eq!(names(dir.path()), ["01_item_remove_200.json"]);
}

#[tokio::test]
async fn the_sandbox_calls_send_what_plaid_documents_and_read_the_answer() {
    let fake = serve(vec![
        Reply::ok(r#"{"public_token": "public-sandbox-77ab", "request_id": "r1"}"#),
        Reply::ok(r#"{"reset_login": true, "request_id": "r2"}"#),
        Reply::ok(r#"{"reset_login": false, "request_id": "r3"}"#),
        Reply::ok(r#"{"request_id": "r4"}"#),
        Reply::status(400, r#"{"error_code": "PRODUCT_NOT_ENABLED"}"#),
    ])
    .await;
    let client = fake.client();
    let public_token = client.sandbox_public_token().await.unwrap();
    assert_eq!(public_token.expose(), "public-sandbox-77ab");
    assert_eq!(format!("{public_token:?}"), "[redacted]");
    client.sandbox_reset_login(&access_token()).await.unwrap();
    let error = client
        .sandbox_reset_login(&access_token())
        .await
        .unwrap_err();
    assert!(matches!(error, PlaidError::Unreadable), "{error:?}");
    client.refresh_transactions(&access_token()).await.unwrap();
    let error = client
        .refresh_transactions(&access_token())
        .await
        .unwrap_err();
    assert_eq!(Fail::from(error).code(), "PRODUCT_NOT_ENABLED");

    let requests = fake.requests();
    let paths: Vec<&str> = requests.iter().map(|r| r.path.as_str()).collect();
    assert_eq!(
        paths,
        [
            "/sandbox/public_token/create",
            "/sandbox/item/reset_login",
            "/sandbox/item/reset_login",
            "/transactions/refresh",
            "/transactions/refresh"
        ]
    );
    assert_eq!(
        requests[0].body,
        json!({
            "institution_id": "ins_109508",
            "initial_products": ["transactions"],
            "options": {
                "override_username": "user_transactions_dynamic",
                "override_password": "pass_good",
                "transactions": {"days_requested": 730}
            }
        })
    );
    for request in &requests[1..] {
        assert_eq!(request.body, json!({ "access_token": ACCESS_TOKEN }));
        assert!(!request.raw_body.contains(SECRET));
    }
}

fn write_keys(dir: &Path, environment: Environment) {
    key_file::write(
        dir,
        &PlaidKeys {
            environment,
            client_id: Secret::new(CLIENT_ID.to_owned()),
            secret: Secret::new(SECRET.to_owned()),
        },
    )
    .unwrap();
}

#[test]
fn the_round_trip_runs_only_with_sandbox_keys_from_the_data_folder() {
    let code = |dir: Option<&Path>| sandbox_keys(dir).unwrap_err().code().to_owned();
    assert_eq!(code(None), "NO_DATA_DIR");
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(code(Some(dir.path())), "NO_KEY_FILE");
    std::fs::write(dir.path().join(crate::data_folder::KEY_FILE), "not json").unwrap();
    assert_eq!(code(Some(dir.path())), "KEY_FILE_UNREADABLE");
    std::fs::remove_file(dir.path().join(crate::data_folder::KEY_FILE)).unwrap();
    write_keys(dir.path(), Environment::Production);
    assert_eq!(code(Some(dir.path())), "NOT_SANDBOX");
    write_keys(dir.path(), Environment::Sandbox);
    let keys = sandbox_keys(Some(dir.path())).unwrap();
    assert_eq!(keys.environment, Environment::Sandbox);
    assert_eq!(keys.client_id.expose(), CLIENT_ID);
}

#[test]
fn a_failure_prints_a_code_and_never_its_text() {
    let cases = [
        (PlaidError::InvalidKeys, "INVALID_KEYS"),
        (PlaidError::Unreadable, "UNREADABLE"),
        (PlaidError::LoginRequired, "ITEM_LOGIN_REQUIRED"),
        (PlaidError::ConnectionGone, "ITEM_NOT_FOUND"),
        (
            PlaidError::Refused {
                status: 400,
                code: PlaidCode::parse("INVALID_FIELD"),
            },
            "INVALID_FIELD",
        ),
        (
            PlaidError::Refused {
                status: 503,
                code: None,
            },
            "HTTP_503",
        ),
    ];
    for (error, code) in cases {
        assert_eq!(Fail::from(error).code(), code);
    }
    assert_eq!(
        Fail::from(OpError::PlaidUnreachable).code(),
        "PLAID_UNREACHABLE"
    );
    assert_eq!(
        Fail::from(OpError::Internal(Box::new(PlaidError::Refused {
            status: 400,
            code: PlaidCode::parse("INVALID_FIELD"),
        })))
        .code(),
        "INVALID_FIELD"
    );
    assert_eq!(
        Fail::from(OpError::Internal(Box::new(std::io::Error::other(
            "sentinel-access-token"
        ))))
        .code(),
        "INTERNAL"
    );
    assert_eq!(Fail::from(RecordError::NotJson).code(), "NOT_JSON");
    assert_eq!(Fail::from(RecordError::Remains).code(), "SCRUB_REFUSED");
    let unwritable = RecordError::Io {
        path: "sentinel-access-token".into(),
        source: std::io::Error::other("sentinel-plaid-secret"),
    };
    assert_eq!(Fail::from(unwritable).code(), "WRITE_FAILED");
    assert_eq!(Fail::new("NO_PENDING").code(), "NO_PENDING");
    for unshaped in [
        "",
        "lower",
        "HAS SPACE",
        "sentinel-access-token",
        &"A".repeat(65),
    ] {
        assert_eq!(Fail::new(unshaped).code(), "UNSHAPED", "{unshaped}");
    }
}

#[tokio::test]
async fn a_transport_failure_prints_a_code_only() {
    let fake = crate::plaid::tests::Fake::unreachable().await;
    let error = fake.client().remove(&access_token()).await.unwrap_err();
    let fail = Fail::from(error);
    assert_eq!(fail.code(), "TRANSPORT");
    assert!(!fail.is_passing());
}

#[test]
fn only_a_rate_limit_or_a_failure_on_plaids_side_is_passing() {
    let refused = |status, code: Option<&str>| {
        Fail::from(PlaidError::Refused {
            status,
            code: code.and_then(PlaidCode::parse),
        })
    };
    for (status, code, printed) in [
        (
            429,
            Some("TRANSACTIONS_SYNC_LIMIT"),
            "TRANSACTIONS_SYNC_LIMIT",
        ),
        (500, Some("INTERNAL_SERVER_ERROR"), "INTERNAL_SERVER_ERROR"),
        (503, None, "HTTP_503"),
        (599, None, "HTTP_599"),
    ] {
        let fail = refused(status, code);
        assert!(fail.is_passing(), "{status}");
        assert_eq!(fail.code(), printed);
    }
    for (status, code) in [(400, Some("INVALID_FIELD")), (404, None), (499, None)] {
        assert!(!refused(status, code).is_passing(), "{status}");
    }
    for lasting in [
        PlaidError::InvalidKeys,
        PlaidError::Unreadable,
        PlaidError::LoginRequired,
        PlaidError::ConnectionGone,
    ] {
        assert!(!Fail::from(lasting).is_passing());
    }
    let reported = Fail::from(OpError::Internal(Box::new(PlaidError::Refused {
        status: 502,
        code: None,
    })));
    assert!(reported.is_passing());
    assert_eq!(reported.code(), "HTTP_502");
    assert!(!Fail::from(OpError::PlaidUnreachable).is_passing());
    assert!(!Fail::new("SYNC_NOT_SAVED").is_passing());
}

#[test]
fn the_open_line_holds_the_address_and_nothing_else() {
    let url = Secret::new("https://secure.plaid.example/hl/abc123".to_owned());
    let open = open_line(&url);
    assert_eq!(open, "OPEN https://secure.plaid.example/hl/abc123");
    // The Sandbox workflow prints leg lines only, so it never prints an address.
    assert!(!printable(&open));
}

#[test]
fn a_by_hand_run_starts_only_at_a_terminal_with_an_empty_record_folder() {
    let code = |terminal, record: Option<PathBuf>| {
        by_hand_setup(terminal, record)
            .unwrap_err()
            .code()
            .to_owned()
    };
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().to_path_buf();
    assert_eq!(code(false, Some(folder.clone())), "NO_TERMINAL");
    assert_eq!(code(false, None), "NO_TERMINAL");
    assert_eq!(code(true, None), "NO_RECORD_DIR");
    assert_eq!(by_hand_setup(true, Some(folder.clone())).unwrap(), folder);
    let not_made = folder.join("not-made");
    assert_eq!(
        by_hand_setup(true, Some(not_made.clone())).unwrap(),
        not_made
    );
    std::fs::write(folder.join("earlier.json"), "{}").unwrap();
    assert_eq!(code(true, Some(folder)), "RECORD_DIR_NOT_EMPTY");
}

#[test]
fn every_leg_line_is_one_the_workflow_prints() {
    let legs = [
        Leg::Setup,
        Leg::Connect,
        Leg::FirstSync,
        Leg::PendingPosts,
        Leg::Repair,
        Leg::SignInByHand,
        Leg::RepairByHand,
        Leg::Remove,
        Leg::Record,
    ];
    let mut names = Vec::new();
    for leg in legs {
        let ok = line(leg, &Ok(()));
        let failed = line(leg, &Err::<(), _>(Fail::new("NO_KEY_FILE")));
        assert!(printable(&ok), "{ok}");
        assert!(printable(&failed), "{failed}");
        assert!(failed.ends_with(" fail NO_KEY_FILE"), "{failed}");
        names.push(ok);
    }
    assert_eq!(
        names,
        [
            "LEG setup ok",
            "LEG connect ok",
            "LEG first_sync ok",
            "LEG pending_posts ok",
            "LEG repair ok",
            "LEG sign_in_by_hand ok",
            "LEG repair_by_hand ok",
            "LEG remove ok",
            "LEG record ok"
        ]
    );
    let unshaped = line(
        Leg::Connect,
        &Err::<(), _>(Fail::new("sentinel-access-token")),
    );
    assert_eq!(unshaped, "LEG connect fail UNSHAPED");
    assert!(!printable("LEG connect fail sentinel-access-token"));
}
