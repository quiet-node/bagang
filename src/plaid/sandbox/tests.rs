//! Offline tests of the Sandbox helpers: the scrubber, the recorder, the Sandbox-only calls, the key check, the by-hand run's checks before it starts, and the lines a run prints. No test here calls the network or reads a real key.

use super::{
    DYNAMIC, Fail, Leg, RecordError, Recorder, accounted, by_hand_setup, count_code, counted_line,
    empty, first_sync_lines, is_sub_cent, line, open_line, sandbox_keys, scrub, sub_cent_refusals,
    unreadable_cause, unreadable_lines,
};
use crate::key_file::{self, PlaidKeys};
use crate::ops::OpError;
use crate::plaid::tests::{
    ACCESS_TOKEN, CLIENT_ID, Reply, SECRET, access_token, assert_no_secret, fixture, serve,
};
use crate::plaid::{Environment, PlaidClient, PlaidCode, PlaidError};
use crate::secret::Secret;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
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

/// Whether `text` is a line the Sandbox workflow prints: `LEG <name> ok`, `LEG <name> ok <CODE>`, or `LEG <name> fail <CODE>`.
fn printable(text: &str) -> bool {
    let Some(rest) = text.strip_prefix("LEG ") else {
        return false;
    };
    let mut words = rest.split(' ');
    let name = words.next().unwrap_or_default();
    let named = !name.is_empty() && name.bytes().all(|b| b.is_ascii_lowercase() || b == b'_');
    match (words.next(), words.next(), words.next()) {
        (Some("ok"), None, None) => named,
        (Some("ok" | "fail"), Some(code), None) => named && PlaidCode::parse(code).is_some(),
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
            ],
            "payment_meta": {"ppd_id": "ppd-live-1", "reference_number": null},
            "category_id": "13005000"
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
    assert_eq!(added["payment_meta"]["ppd_id"], "ppd-placeholder-1");
    // A code of Plaid's public category list names no connection, so it is kept.
    assert_eq!(added["category_id"], "13005000");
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
        None,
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
    let public_token = client.sandbox_public_token(DYNAMIC).await.unwrap();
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
        Leg::Restore,
        Leg::Repair,
        Leg::SignInByHand,
        Leg::RepairByHand,
        Leg::UnreadableCount,
        Leg::UnreadableCause,
        Leg::UnreadableCauseCount,
        Leg::RefusedSubCent,
        Leg::TrialBank,
        Leg::TrialOauthBank,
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
            "LEG restore ok",
            "LEG repair ok",
            "LEG sign_in_by_hand ok",
            "LEG repair_by_hand ok",
            "LEG unreadable_count ok",
            "LEG unreadable_cause ok",
            "LEG unreadable_cause_count ok",
            "LEG refused_sub_cent ok",
            "LEG trial_bank ok",
            "LEG trial_oauth_bank ok",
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

/// Each field of a transaction the client reads, and its value as JSON text.
const READABLE: [(&str, &str); 9] = [
    ("transaction_id", r#""tx-1""#),
    ("account_id", r#""acc-1""#),
    ("amount", "12.34"),
    ("iso_currency_code", r#""USD""#),
    ("date", r#""2026-12-01""#),
    ("authorized_date", r#""2026-11-30""#),
    ("name", r#""Coffee""#),
    ("pending", "false"),
    ("pending_transaction_id", "null"),
];

/// The JSON text of the readable transaction with the field `name` set to the JSON text `value`, or left out when `value` is `None`.
fn changed(name: &str, value: Option<&str>) -> String {
    let fields: Vec<String> = READABLE
        .iter()
        .filter_map(|&(field, text)| match (field == name, value) {
            (false, _) => Some(format!("\"{field}\": {text}")),
            (true, Some(value)) => Some(format!("\"{field}\": {value}")),
            (true, None) => None,
        })
        .collect();
    format!("{{{}}}", fields.join(", "))
}

fn cause(name: &str, value: Option<&str>) -> Option<String> {
    unreadable_cause(&changed(name, value))
}

#[test]
fn a_readable_transaction_or_one_in_another_currency_has_no_cause() {
    assert_eq!(cause("none", None), None);
    // Not in US dollars is skipped as such, never as unreadable, whatever its amount holds.
    for currency in [Some(r#""EUR""#), Some("null"), None] {
        assert_eq!(cause("iso_currency_code", currency), None);
    }
    let euros = changed("iso_currency_code", Some(r#""EUR""#)).replace("12.34", "1.5e2");
    assert_eq!(unreadable_cause(&euros), None);
    for optional in ["authorized_date", "pending_transaction_id"] {
        assert_eq!(cause(optional, None), None, "{optional}");
        assert_eq!(cause(optional, Some("null")), None, "{optional}");
    }
    assert_eq!(cause("pending_transaction_id", Some(r#""tx-0""#)), None);
    for amount in ["-4.22", "12", "0.5", "-0", "1500.00"] {
        assert_eq!(cause("amount", Some(amount)), None, "{amount}");
    }
}

#[test]
fn a_required_field_absent_or_null_is_named_as_missing() {
    for (field, code) in [
        ("transaction_id", "UNREADABLE_MISSING_TRANSACTION_ID"),
        ("account_id", "UNREADABLE_MISSING_ACCOUNT_ID"),
        ("amount", "UNREADABLE_MISSING_AMOUNT"),
        ("date", "UNREADABLE_MISSING_DATE"),
        ("name", "UNREADABLE_MISSING_NAME"),
        ("pending", "UNREADABLE_MISSING_PENDING"),
    ] {
        assert_eq!(cause(field, None).as_deref(), Some(code), "{field} absent");
        assert_eq!(
            cause(field, Some("null")).as_deref(),
            Some(code),
            "{field} null"
        );
    }
}

#[test]
fn a_field_of_another_json_type_is_named_as_such() {
    for (field, value, code) in [
        ("transaction_id", "7", "UNREADABLE_TYPE_TRANSACTION_ID"),
        ("account_id", "true", "UNREADABLE_TYPE_ACCOUNT_ID"),
        ("amount", r#""12.34""#, "UNREADABLE_TYPE_AMOUNT"),
        ("amount", "{}", "UNREADABLE_TYPE_AMOUNT"),
        (
            "iso_currency_code",
            "840",
            "UNREADABLE_TYPE_ISO_CURRENCY_CODE",
        ),
        ("date", "20261201", "UNREADABLE_TYPE_DATE"),
        ("authorized_date", "[]", "UNREADABLE_TYPE_AUTHORIZED_DATE"),
        ("name", r#"["Coffee"]"#, "UNREADABLE_TYPE_NAME"),
        ("pending", r#""false""#, "UNREADABLE_TYPE_PENDING"),
        ("pending", "0", "UNREADABLE_TYPE_PENDING"),
        (
            "pending_transaction_id",
            "1",
            "UNREADABLE_TYPE_PENDING_TRANSACTION_ID",
        ),
    ] {
        assert_eq!(cause(field, Some(value)).as_deref(), Some(code), "{field}");
    }
    assert_eq!(
        unreadable_cause("[]").as_deref(),
        Some("UNREADABLE_NOT_OBJECT")
    );
    assert_eq!(
        unreadable_cause(r#""tx-1""#).as_deref(),
        Some("UNREADABLE_NOT_OBJECT")
    );
}

#[test]
fn an_amount_with_an_exponent_is_named_as_such() {
    for amount in ["1.5e2", "1E3", "-2e-1"] {
        assert_eq!(
            cause("amount", Some(amount)).as_deref(),
            Some("UNREADABLE_AMOUNT_EXPONENT"),
            "{amount}"
        );
    }
}

#[test]
fn an_amount_with_more_than_two_decimals_names_how_many_up_to_9_and_whether_its_tail_is_zero() {
    for (amount, code) in [
        ("12.345", "UNREADABLE_AMOUNT_DECIMALS_3_NONZERO_TAIL"),
        ("12.340", "UNREADABLE_AMOUNT_DECIMALS_3_ZERO_TAIL"),
        ("-0.100", "UNREADABLE_AMOUNT_DECIMALS_3_ZERO_TAIL"),
        ("-0.0001", "UNREADABLE_AMOUNT_DECIMALS_4_NONZERO_TAIL"),
        ("12.340000", "UNREADABLE_AMOUNT_DECIMALS_6_ZERO_TAIL"),
        ("12.345678", "UNREADABLE_AMOUNT_DECIMALS_6_NONZERO_TAIL"),
        ("12.340001", "UNREADABLE_AMOUNT_DECIMALS_6_NONZERO_TAIL"),
        ("4.123456789", "UNREADABLE_AMOUNT_DECIMALS_9_NONZERO_TAIL"),
        (
            "4.30000000000000004",
            "UNREADABLE_AMOUNT_DECIMALS_9_NONZERO_TAIL",
        ),
        (
            "4.3000000000000000",
            "UNREADABLE_AMOUNT_DECIMALS_9_ZERO_TAIL",
        ),
    ] {
        assert_eq!(
            cause("amount", Some(amount)).as_deref(),
            Some(code),
            "{amount}"
        );
    }
}

#[test]
fn the_lines_of_an_unreadable_sync_hold_fixed_words_and_counts_only() {
    let mut causes = BTreeMap::new();
    causes.insert("UNREADABLE_MISSING_NAME".to_owned(), 2);
    causes.insert("UNREADABLE_AMOUNT_DECIMALS_6_ZERO_TAIL".to_owned(), 35);
    assert_eq!(
        unreadable_lines(37, &causes),
        [
            "LEG unreadable_count fail N_37",
            "LEG unreadable_cause fail UNREADABLE_AMOUNT_DECIMALS_6_ZERO_TAIL",
            "LEG unreadable_cause_count fail UNREADABLE_AMOUNT_DECIMALS_6_ZERO_TAIL_N_35",
            "LEG unreadable_cause fail UNREADABLE_MISSING_NAME",
            "LEG unreadable_cause_count fail UNREADABLE_MISSING_NAME_N_2",
        ]
    );
    assert_eq!(
        unreadable_lines(1, &BTreeMap::new()),
        [
            "LEG unreadable_count fail N_1",
            "LEG unreadable_cause fail UNREADABLE_UNKNOWN",
        ]
    );
}

#[test]
fn the_lines_of_an_unreadable_sync_stop_at_8_causes_and_all_match_the_workflow_filter() {
    let causes: BTreeMap<String, usize> = (0..12)
        .map(|n| (format!("UNREADABLE_MISSING_FIELD{n:02}"), 20_000))
        .collect();
    let lines = unreadable_lines(30_000, &causes);
    assert_eq!(lines.len(), 1 + 2 * 8);
    assert_eq!(
        lines[1],
        "LEG unreadable_cause fail UNREADABLE_MISSING_FIELD00"
    );
    assert_eq!(
        lines[2],
        "LEG unreadable_cause_count fail UNREADABLE_MISSING_FIELD00_N_9999"
    );
    assert!(!lines.iter().any(|line| line.contains("FIELD08")));
    for line in &lines {
        assert!(printable(line), "{line}");
    }
}

/// The cause of an amount with `decimals` decimal places and a digit other than `0` past the second.
fn sub_cent(decimals: u8) -> String {
    format!("UNREADABLE_AMOUNT_DECIMALS_{decimals}_NONZERO_TAIL")
}

#[test]
fn a_cause_is_a_sub_cent_refusal_only_for_an_amount_with_a_digit_other_than_0_past_its_cents() {
    for decimals in 3..=9 {
        assert!(is_sub_cent(&sub_cent(decimals)), "{decimals}");
        let zero = format!("UNREADABLE_AMOUNT_DECIMALS_{decimals}_ZERO_TAIL");
        assert!(!is_sub_cent(&zero), "{zero}");
    }
    for other in [
        "UNREADABLE_AMOUNT_DECIMALS_2_NONZERO_TAIL",
        "UNREADABLE_AMOUNT_DECIMALS_10_NONZERO_TAIL",
        "UNREADABLE_AMOUNT_DECIMALS__NONZERO_TAIL",
        "UNREADABLE_AMOUNT_DECIMALS_3_NONZERO_TAIL_N_1",
        "X_UNREADABLE_AMOUNT_DECIMALS_3_NONZERO_TAIL",
        "UNREADABLE_AMOUNT_EXPONENT",
        "UNREADABLE_AMOUNT_OTHER",
        "UNREADABLE_MISSING_AMOUNT",
        "UNREADABLE_UNKNOWN",
        "",
    ] {
        assert!(!is_sub_cent(other), "{other}");
    }
    for (amount, refused_as_sub_cent) in [
        ("12.345", true),
        ("-0.0001", true),
        ("12.340001", true),
        ("4.30000000000000004", true),
        ("12.340", false),
        ("12.340000", false),
        ("1.5e2", false),
    ] {
        let cause = cause("amount", Some(amount)).unwrap();
        assert_eq!(is_sub_cent(&cause), refused_as_sub_cent, "{amount}");
    }
}

#[test]
fn only_sub_cent_refusals_pass_and_the_first_sync_prints_how_many() {
    let causes = BTreeMap::from([
        (sub_cent(4), 1),
        (sub_cent(5), 15),
        (sub_cent(6), 14),
        (sub_cent(7), 5),
    ]);
    assert_eq!(sub_cent_refusals(35, &causes), Ok(35));
    assert_eq!(sub_cent_refusals(0, &BTreeMap::new()), Ok(0));
    let passed = first_sync_lines(&Ok(35));
    assert_eq!(
        passed,
        ["LEG first_sync ok", "LEG refused_sub_cent ok N_35"]
    );
    for line in &passed {
        assert!(printable(line), "{line}");
    }
    assert_eq!(first_sync_lines(&Ok(0)), ["LEG first_sync ok"]);
    assert_eq!(
        first_sync_lines(&Ok(123_456)),
        ["LEG first_sync ok", "LEG refused_sub_cent ok N_9999"]
    );
    assert_eq!(
        first_sync_lines(&Err(Fail::new("UNREADABLE_MISSING_NAME"))),
        ["LEG first_sync fail UNREADABLE_MISSING_NAME"]
    );
    // A trial's one line says that it refused nothing, too.
    for (refused, expected) in [
        (Ok(0), "LEG trial_bank ok N_0"),
        (Ok(35), "LEG trial_bank ok N_35"),
        (
            Err(Fail::new("UNREADABLE_MISSING_NAME")),
            "LEG trial_bank fail UNREADABLE_MISSING_NAME",
        ),
    ] {
        let line = counted_line(Leg::TrialBank, &refused);
        assert_eq!(line, expected);
        assert!(printable(&line), "{line}");
    }
}

#[test]
fn a_refusal_for_any_other_cause_fails_with_that_cause() {
    let mixed = BTreeMap::from([(sub_cent(3), 2), ("UNREADABLE_MISSING_NAME".to_owned(), 1)]);
    assert_eq!(
        sub_cent_refusals(3, &mixed).unwrap_err().code(),
        "UNREADABLE_MISSING_NAME"
    );
    // A zero tail sorts after a nonzero one, so every cause is judged, never the first alone.
    let zero = BTreeMap::from([
        (sub_cent(3), 1),
        ("UNREADABLE_AMOUNT_DECIMALS_3_ZERO_TAIL".to_owned(), 1),
    ]);
    assert_eq!(
        sub_cent_refusals(2, &zero).unwrap_err().code(),
        "UNREADABLE_AMOUNT_DECIMALS_3_ZERO_TAIL"
    );
    let many: BTreeMap<String, usize> = (3..=9)
        .map(|decimals| (sub_cent(decimals), 1))
        .chain([("UNREADABLE_TYPE_NAME".to_owned(), 1)])
        .collect();
    assert_eq!(
        sub_cent_refusals(8, &many).unwrap_err().code(),
        "UNREADABLE_TYPE_NAME"
    );
}

#[test]
fn refusals_the_answers_do_not_account_for_fail() {
    let one = BTreeMap::from([(sub_cent(3), 1)]);
    // The engine refused more than the answers show a cause for.
    assert_eq!(
        sub_cent_refusals(2, &one).unwrap_err().code(),
        "UNREADABLE_UNKNOWN"
    );
    assert_eq!(
        sub_cent_refusals(1, &BTreeMap::new()).unwrap_err().code(),
        "UNREADABLE_UNKNOWN"
    );
    // The answers show a cause for more than the engine refused, so it read an amount it must refuse.
    assert_eq!(
        sub_cent_refusals(0, &one).unwrap_err().code(),
        "UNREADABLE_NOT_SKIPPED"
    );
}

#[test]
fn the_transactions_stored_must_be_exactly_those_that_read() {
    let set =
        |ids: &[&str]| -> BTreeSet<String> { ids.iter().map(|id| (*id).to_owned()).collect() };
    assert_eq!(
        accounted(&set(&["tx-1", "tx-2"]), &set(&["tx-1", "tx-2"])),
        Ok(())
    );
    assert_eq!(accounted(&set(&[]), &set(&[])), Ok(()));
    assert_eq!(
        accounted(&set(&["tx-1"]), &set(&["tx-1", "tx-2"]))
            .unwrap_err()
            .code(),
        "STORED_NOT_READABLE"
    );
    assert_eq!(
        accounted(&set(&["tx-1", "tx-2"]), &set(&["tx-1"]))
            .unwrap_err()
            .code(),
        "READABLE_NOT_STORED"
    );
}

#[test]
fn an_amount_out_of_range_is_named_other() {
    assert_eq!(
        cause("amount", Some("99999999999999999999")).as_deref(),
        Some("UNREADABLE_AMOUNT_OTHER")
    );
}

#[test]
fn a_date_or_an_authorized_date_not_shaped_as_a_day_is_named_as_such() {
    for date in [r#""12/01/2026""#, r#""2026-13-01""#, r#""""#] {
        assert_eq!(
            cause("date", Some(date)).as_deref(),
            Some("UNREADABLE_DATE_FORMAT"),
            "{date}"
        );
        assert_eq!(
            cause("authorized_date", Some(date)).as_deref(),
            Some("UNREADABLE_AUTHORIZED_DATE_FORMAT"),
            "{date}"
        );
    }
}

#[test]
fn every_cause_is_a_code_built_from_fixed_words_and_never_from_a_value() {
    let sentinel = r#""sentinel-access-token""#;
    for field in READABLE.map(|(field, _)| field) {
        for value in [Some(sentinel), Some("7"), Some("null"), None] {
            if let Some(code) = cause(field, value) {
                assert!(PlaidCode::parse(&code).is_some(), "{code}");
                assert!(code.starts_with("UNREADABLE_"), "{code}");
                assert_eq!(Fail::new(&code).code(), code);
            }
        }
    }
    assert_eq!(count_code(0), "N_0");
    assert_eq!(count_code(37), "N_37");
    assert_eq!(count_code(9999), "N_9999");
    assert_eq!(count_code(123_456), "N_9999");
}

/// A `/transactions/sync` page that adds `added` and modifies `modified`, given as JSON texts.
fn page(added: &[String], modified: &[String], has_more: bool) -> String {
    page_removing(added, modified, &[], has_more)
}

/// A `/transactions/sync` page that adds `added`, modifies `modified`, and removes the transactions `removed` names.
fn page_removing(
    added: &[String],
    modified: &[String],
    removed: &[&str],
    has_more: bool,
) -> String {
    let removed: Vec<String> = removed
        .iter()
        .map(|id| format!(r#"{{"transaction_id": "{id}"}}"#))
        .collect();
    format!(
        r#"{{"added": [{}], "modified": [{}], "removed": [{}], "next_cursor": "cursor-{}", "has_more": {has_more}, "transactions_update_status": "HISTORICAL_UPDATE_COMPLETE", "request_id": "request-1"}}"#,
        added.join(", "),
        modified.join(", "),
        removed.join(", "),
        u8::from(has_more)
    )
}

/// The JSON text `transaction` with its identifier `tx-1` replaced by `id`.
fn with_id(transaction: &str, id: &str) -> String {
    transaction.replace(r#""tx-1""#, &format!(r#""{id}""#))
}

#[tokio::test]
async fn the_recorder_reads_the_pages_kept_since_a_sync_began_as_the_client_reads_them() {
    let readable = changed("none", None);
    let pending_sub_cent = with_id(
        &changed("amount", Some("12.345")).replace(r#""pending": false"#, r#""pending": true"#),
        "tx-2",
    );
    let first = page(&[readable.clone(), pending_sub_cent], &[], true);
    let fake = serve(vec![
        Reply::ok(fixture("item_remove.json")),
        Reply::status(429, fixture("error_rate_limit.json")),
        Reply::ok(first.clone()),
        Reply::status(500, "{}"),
        Reply::ok(first),
        Reply::ok(page_removing(
            &[with_id(&changed("name", None), "tx-3")],
            &[
                with_id(&changed("iso_currency_code", Some(r#""EUR""#)), "tx-4"),
                with_id(&readable, "tx-5"),
            ],
            &["tx-5"],
            false,
        )),
    ])
    .await;
    let recorder = Arc::new(Recorder::default());
    let client = fake.client().recording(Arc::clone(&recorder));
    client.remove(&access_token()).await.unwrap();
    client.fetch_changes(&access_token(), "").await.unwrap_err();
    // Only answers that hold pages are read: a removal and a refusal hold no transaction.
    let none = recorder.held_since(0);
    assert!(none.causes.is_empty());
    assert_eq!(none.pending_refused, 0);
    assert!(none.read.is_empty());
    let since = recorder.kept();
    // A fetch that fails after its first page keeps that page, and the sync tried again fetches it once more.
    client.fetch_changes(&access_token(), "").await.unwrap_err();
    let retry = recorder.kept();
    let changes = client.fetch_changes(&access_token(), "").await.unwrap();
    assert_eq!(changes.skipped.unreadable, 2);
    assert_eq!(changes.skipped.not_usd, 1);
    let held = recorder.held_since(retry);
    assert_eq!(
        held.causes,
        BTreeMap::from([(sub_cent(3), 1), ("UNREADABLE_MISSING_NAME".to_owned(), 1)])
    );
    assert_eq!(held.pending_refused, 1);
    // A transaction the same pages remove is stored too, and one not in US dollars is skipped.
    assert_eq!(
        held.read,
        BTreeSet::from(["tx-1".to_owned(), "tx-5".to_owned()])
    );
    // Counted from before the failed fetch, its page is counted twice.
    let twice = recorder.held_since(since);
    assert_eq!(
        twice.causes,
        BTreeMap::from([(sub_cent(3), 2), ("UNREADABLE_MISSING_NAME".to_owned(), 1)])
    );
    assert_eq!(twice.pending_refused, 2);
}

#[tokio::test]
async fn a_transaction_has_a_cause_exactly_when_the_client_skips_it_as_unreadable() {
    let mut cases = vec![
        "[]".to_owned(),
        r#""tx-1""#.to_owned(),
        changed("none", None),
    ];
    for (field, _) in READABLE {
        for value in [
            None,
            Some("null"),
            Some("7"),
            Some("true"),
            Some(r#""text""#),
            Some("[]"),
            Some("{}"),
        ] {
            cases.push(changed(field, value));
        }
    }
    for amount in [
        "1.5e2",
        "-2e-1",
        "12.345",
        "4.123456789",
        "99999999999999999999",
        "-4.22",
        "12",
    ] {
        cases.push(changed("amount", Some(amount)));
    }
    for date in [r#""12/01/2026""#, r#""2026-13-01""#, r#""""#] {
        cases.push(changed("date", Some(date)));
        cases.push(changed("authorized_date", Some(date)));
    }
    cases.push(changed("iso_currency_code", Some(r#""EUR""#)).replace("12.34", "1.5e2"));
    let fake = serve(
        cases
            .iter()
            .map(|case| Reply::ok(page(std::slice::from_ref(case), &[], false)))
            .collect(),
    )
    .await;
    let client = fake.client();
    for case in &cases {
        let changes = client.fetch_changes(&access_token(), "").await.unwrap();
        let cause = unreadable_cause(case);
        assert_eq!(
            changes.skipped.unreadable,
            usize::from(cause.is_some()),
            "{case} {cause:?}"
        );
    }
}
