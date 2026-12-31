//! A local stand-in for Plaid that answers with the responses in `tests/fixtures/plaid/`, and the tests of the client's plumbing: hosts, headers, errors, and secrets.

use super::{Environment, PlaidClient, PlaidCode, PlaidError, StandIn};
use crate::secret::Secret;
use std::error::Error as _;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::task::JoinHandle;

pub(crate) const CLIENT_ID: &str = "sentinel-client-id";
pub(crate) const SECRET: &str = "sentinel-plaid-secret";
pub(crate) const ACCESS_TOKEN: &str = "sentinel-access-token";

/// Reads a response file of `tests/fixtures/plaid/`.
pub(crate) fn fixture(name: &str) -> String {
    let path = format!("{}/tests/fixtures/plaid/{name}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("{path}: {error}"))
}

/// A page of an update. Its added and modified lists hold the given transactions, each written as `(identifier, amount)`, and its removed list the given identifiers.
pub(crate) fn page_of(
    added: &[(&str, &str)],
    modified: &[(&str, &str)],
    removed: &[&str],
    next: &str,
    more: bool,
) -> String {
    let list = |items: &[(&str, &str)]| {
        items
            .iter()
            .map(|(id, amount)| format!(r#"{{"transaction_id": "{id}", "account_id": "account-checking-1", "amount": {amount}, "iso_currency_code": "USD", "date": "2026-12-01", "authorized_date": null, "name": "SHOP", "pending": false, "pending_transaction_id": null}}"#))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let removed: Vec<_> = removed
        .iter()
        .map(|id| serde_json::json!({"transaction_id": id}))
        .collect();
    format!(
        r#"{{"added": [{}], "modified": [{}], "removed": {}, "next_cursor": "{next}", "has_more": {more}, "transactions_update_status": "HISTORICAL_UPDATE_COMPLETE"}}"#,
        list(added),
        list(modified),
        serde_json::Value::from(removed)
    )
}

/// An answer of `/link/token/get` with one finished session that holds the fields of `ended` and no other sign of how it ended.
pub(crate) fn finished_session(ended: serde_json::Value) -> String {
    let mut answer: serde_json::Value =
        serde_json::from_str(&fixture("link_token_get_repaired.json")).unwrap();
    let session = answer["link_sessions"][0].as_object_mut().unwrap();
    session.remove("results");
    session.extend(ended.as_object().unwrap().clone());
    answer.to_string()
}

/// Every way a finished session can report a success with no public token, each with its name.
pub(crate) fn successes_without_a_token() -> Vec<(&'static str, String)> {
    let bank = serde_json::json!({"institution_id": "institution-placeholder-1", "name": "Placeholder Bank"});
    [
        (
            "results, null token",
            serde_json::json!({"results": {"item_add_results": [{"public_token": null, "institution": bank}]}}),
        ),
        (
            "results, no token",
            serde_json::json!({"results": {"item_add_results": [{"institution": bank}]}}),
        ),
        (
            "results, empty list",
            serde_json::json!({"results": {"item_add_results": []}}),
        ),
        (
            "results, null list",
            serde_json::json!({"results": {"item_add_results": null}}),
        ),
        (
            "on_success, null token",
            serde_json::json!({"on_success": {"public_token": null, "metadata": {"institution": bank}}}),
        ),
        (
            "on_success, no token",
            serde_json::json!({"on_success": {"metadata": {"institution": bank}}}),
        ),
        (
            "results, null token, beside an exit",
            serde_json::json!({"results": {"item_add_results": [{"public_token": null}]}, "exit": {"error": null}}),
        ),
        (
            "on_success, null token, beside an older exit",
            serde_json::json!({"on_success": {"public_token": null}, "on_exit": {"error": null}}),
        ),
    ]
    .into_iter()
    .map(|(name, ended)| (name, finished_session(ended)))
    .collect()
}

/// One answer of the stand-in.
pub(crate) struct Reply {
    status: u16,
    body: String,
    location: Option<String>,
    /// How long the stand-in waits before it answers.
    delay: Duration,
    /// What the stand-in waits for before it answers.
    gate: Option<Arc<tokio::sync::Notify>>,
}

impl Reply {
    pub(crate) fn ok(body: impl Into<String>) -> Self {
        Self::status(200, body)
    }

    pub(crate) fn status(status: u16, body: impl Into<String>) -> Self {
        Self {
            status,
            body: body.into(),
            location: None,
            delay: Duration::ZERO,
            gate: None,
        }
    }

    fn redirect(location: String) -> Self {
        Self {
            status: 302,
            body: String::new(),
            location: Some(location),
            delay: Duration::ZERO,
            gate: None,
        }
    }

    /// The same reply, sent `delay` after its request arrived.
    pub(crate) fn after(self, delay: Duration) -> Self {
        Self { delay, ..self }
    }

    /// The same reply, sent once `gate` is notified.
    pub(crate) fn once(self, gate: &Arc<tokio::sync::Notify>) -> Self {
        Self {
            gate: Some(Arc::clone(gate)),
            ..self
        }
    }
}

/// One request the stand-in received.
#[derive(Debug)]
pub(crate) struct Request {
    pub(crate) method: String,
    pub(crate) path: String,
    pub(crate) headers: Vec<(String, String)>,
    pub(crate) raw_body: String,
    pub(crate) body: serde_json::Value,
}

impl Request {
    pub(crate) fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }
}

/// A stand-in for Plaid on 127.0.0.1 that answers each connection with the next reply, in order.
pub(crate) struct Fake {
    base: String,
    received: Arc<Mutex<Vec<Request>>>,
    task: JoinHandle<()>,
}

pub(crate) async fn serve(replies: Vec<Reply>) -> Fake {
    answering(move |listener, log| async move {
        for reply in replies {
            let (mut stream, _) = listener.accept().await.unwrap();
            let request = read_request(&mut stream).await;
            log.lock().unwrap().push(request);
            answer(&mut stream, &reply).await;
        }
    })
    .await
}

/// A stand-in for polls that answers every read of an account list with `list` and any other request with the next of `replies`, in order, so a test of the rest of a poll does not name the list it ends with. It ends at a request that has no reply left.
pub(crate) async fn serve_polls(list: Reply, replies: Vec<Reply>) -> Fake {
    answering(move |listener, log| async move {
        let mut replies = replies.into_iter();
        loop {
            let (mut stream, _) = listener.accept().await.unwrap();
            let request = read_request(&mut stream).await;
            let next;
            let reply = if request.path == "/accounts/get" {
                &list
            } else {
                let Some(reply) = replies.next() else { return };
                next = reply;
                &next
            };
            log.lock().unwrap().push(request);
            answer(&mut stream, reply).await;
        }
    })
    .await
}

/// A stand-in that answers every request for a path with the reply `replies` names for it, for a test that cannot say how often a path is asked.
pub(crate) async fn serve_by_path(replies: Vec<(&'static str, Reply)>) -> Fake {
    answering(move |listener, log| async move {
        loop {
            let (mut stream, _) = listener.accept().await.unwrap();
            let request = read_request(&mut stream).await;
            let reply = replies.iter().find(|(path, _)| *path == request.path);
            let (_, reply) = reply.unwrap_or_else(|| panic!("no reply for {}", request.path));
            log.lock().unwrap().push(request);
            answer(&mut stream, reply).await;
        }
    })
    .await
}

async fn answering<F: Future<Output = ()> + Send + 'static>(
    run: impl FnOnce(TcpListener, Arc<Mutex<Vec<Request>>>) -> F,
) -> Fake {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let received = Arc::new(Mutex::new(Vec::new()));
    let task = tokio::spawn(run(listener, Arc::clone(&received)));
    Fake {
        base,
        received,
        task,
    }
}

async fn answer(stream: &mut tokio::net::TcpStream, reply: &Reply) {
    tokio::time::sleep(reply.delay).await;
    if let Some(gate) = &reply.gate {
        gate.notified().await;
    }
    let mut head = format!(
        "HTTP/1.1 {} Reply\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n",
        reply.status,
        reply.body.len()
    );
    if let Some(location) = &reply.location {
        head.push_str(&format!("location: {location}\r\n"));
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes()).await.unwrap();
    stream.write_all(reply.body.as_bytes()).await.unwrap();
    stream.shutdown().await.unwrap();
}

async fn read_request(stream: &mut tokio::net::TcpStream) -> Request {
    let mut bytes = Vec::new();
    let mut chunk = [0_u8; 4096];
    let head_end = loop {
        let read = stream.read(&mut chunk).await.unwrap();
        assert!(read > 0, "the client closed the connection mid-request");
        bytes.extend_from_slice(&chunk[..read]);
        if let Some(at) = bytes.windows(4).position(|window| window == b"\r\n\r\n") {
            break at;
        }
    };
    let head = String::from_utf8(bytes[..head_end].to_vec()).unwrap();
    let mut lines = head.split("\r\n");
    let mut request_line = lines.next().unwrap().split(' ');
    let method = request_line.next().unwrap().to_owned();
    let path = request_line.next().unwrap().to_owned();
    let headers: Vec<(String, String)> = lines
        .map(|line| {
            let (key, value) = line.split_once(':').unwrap();
            (key.trim().to_owned(), value.trim().to_owned())
        })
        .collect();
    let length: usize = headers
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case("content-length"))
        .map_or(0, |(_, value)| value.parse().unwrap());
    let body_start = head_end + 4;
    while bytes.len() < body_start + length {
        let read = stream.read(&mut chunk).await.unwrap();
        assert!(read > 0, "the client closed the connection mid-body");
        bytes.extend_from_slice(&chunk[..read]);
    }
    let raw_body = String::from_utf8(bytes[body_start..body_start + length].to_vec()).unwrap();
    let body = if raw_body.is_empty() {
        serde_json::Value::Null
    } else {
        serde_json::from_str(&raw_body).unwrap()
    };
    Request {
        method,
        path,
        headers,
        raw_body,
        body,
    }
}

impl Fake {
    /// The stand-in's address, as the settings hold it.
    pub(crate) fn stand_in(&self) -> StandIn {
        StandIn::parse(self.base.strip_prefix("http://").unwrap()).unwrap()
    }

    pub(crate) fn client(&self) -> PlaidClient {
        PlaidClient::new(
            Environment::Sandbox,
            Some(self.stand_in()),
            Secret::new(CLIENT_ID.to_owned()),
            Secret::new(SECRET.to_owned()),
        )
        .unwrap()
    }

    /// A client of `keys` that calls this stand-in.
    pub(crate) fn client_for(&self, keys: &crate::key_file::PlaidKeys) -> PlaidClient {
        PlaidClient::new(
            keys.environment,
            Some(self.stand_in()),
            keys.client_id.clone(),
            keys.secret.clone(),
        )
        .unwrap()
    }

    /// A stand-in on a port nothing listens on, so every call fails to connect.
    pub(crate) async fn unreachable() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        drop(listener);
        Self {
            base,
            received: Arc::new(Mutex::new(Vec::new())),
            task: tokio::spawn(async {}),
        }
    }

    /// How many requests the stand-in received so far.
    pub(crate) fn received(&self) -> usize {
        self.received.lock().unwrap().len()
    }

    /// The requests received so far. Every request a finished call made is here, because the stand-in records a request before it answers.
    pub(crate) fn requests(self) -> Vec<Request> {
        self.task.abort();
        std::mem::take(&mut *self.received.lock().unwrap())
    }
}

pub(crate) fn access_token() -> Secret {
    Secret::new(ACCESS_TOKEN.to_owned())
}

/// Everything an error can print: its message, its `Debug`, and every source in its chain.
pub(crate) fn everything_printed(error: &PlaidError) -> String {
    let mut printed = format!("{error} {error:?}");
    let mut source = error.source();
    while let Some(cause) = source {
        printed.push_str(&format!(" {cause} {cause:?}"));
        source = cause.source();
    }
    printed
}

pub(crate) fn assert_no_secret(printed: &str) {
    for secret in [CLIENT_ID, SECRET, ACCESS_TOKEN, "sentinel"] {
        assert!(!printed.contains(secret), "{secret} printed in: {printed}");
    }
}

#[test]
fn an_environment_is_named_as_the_key_file_and_the_database_hold_it() {
    for (environment, name) in [
        (Environment::Sandbox, "sandbox"),
        (Environment::Production, "production"),
    ] {
        assert_eq!(environment.as_str(), name);
        assert_eq!(Environment::parse(name), Some(environment));
        assert_eq!(serde_json::to_value(environment).unwrap(), name);
    }
    assert_eq!(Environment::parse("development"), None);
}

#[test]
fn the_bank_holds_the_client_stored_last() {
    let bank = super::Bank::default();
    assert!(bank.client().is_none());
    bank.replace(
        PlaidClient::new(
            Environment::Production,
            None,
            Secret::new(CLIENT_ID.to_owned()),
            Secret::new(SECRET.to_owned()),
        )
        .unwrap(),
    );
    assert_eq!(
        bank.client().unwrap().environment(),
        Environment::Production
    );
    assert_no_secret(&format!("{bank:?}"));
}

#[test]
fn each_environment_calls_its_own_host() {
    assert_eq!(Environment::Sandbox.host(), "https://sandbox.plaid.com");
    assert_eq!(
        Environment::Production.host(),
        "https://production.plaid.com"
    );
}

#[tokio::test]
async fn a_client_with_no_stand_in_calls_the_host_of_its_environment() {
    for (environment, host) in [
        (Environment::Sandbox, "https://sandbox.plaid.com"),
        (Environment::Production, "https://production.plaid.com"),
    ] {
        let client = PlaidClient::new(
            environment,
            None,
            Secret::new(CLIENT_ID.to_owned()),
            Secret::new(SECRET.to_owned()),
        )
        .unwrap();
        assert_eq!(client.base, host);
        assert_no_secret(&format!("{client:?}"));
    }
}

#[tokio::test]
async fn a_client_with_a_stand_in_calls_it_in_place_of_either_environment() {
    for environment in [Environment::Sandbox, Environment::Production] {
        let client = PlaidClient::new(
            environment,
            StandIn::parse("[::1]:9000"),
            Secret::new(CLIENT_ID.to_owned()),
            Secret::new(SECRET.to_owned()),
        )
        .unwrap();
        assert_eq!(client.base, "http://[::1]:9000");
        assert_eq!(client.environment(), environment);
        assert_no_secret(&format!("{client:?}"));
    }
}

#[test]
fn keys_that_a_header_cannot_carry_are_refused_without_printing_them() {
    let error = PlaidClient::new(
        Environment::Production,
        None,
        Secret::new("sentinel\nid".to_owned()),
        Secret::new(SECRET.to_owned()),
    )
    .unwrap_err();
    assert!(matches!(error, PlaidError::InvalidKeys), "{error:?}");
    assert_no_secret(&everything_printed(&error));
}

#[tokio::test]
async fn the_keys_travel_in_headers_and_never_in_the_body_or_the_address() {
    let fake = serve(vec![Reply::ok(fixture("item_remove.json"))]).await;
    fake.client().remove(&access_token()).await.unwrap();
    let requests = fake.requests();
    let request = &requests[0];
    assert_eq!(request.method, "POST");
    assert_eq!(request.path, "/item/remove");
    assert_eq!(request.header("plaid-client-id"), Some(CLIENT_ID));
    assert_eq!(request.header("plaid-secret"), Some(SECRET));
    assert_eq!(request.header("plaid-version"), Some("2020-09-14"));
    assert_eq!(request.header("content-type"), Some("application/json"));
    assert!(!request.raw_body.contains(CLIENT_ID));
    assert!(!request.raw_body.contains(SECRET));
    assert!(!request.path.contains("sentinel"));
    assert_eq!(request.body["access_token"], ACCESS_TOKEN);
}

#[tokio::test]
async fn a_login_error_asks_for_a_repair() {
    let fake = serve(vec![Reply::status(
        400,
        fixture("error_item_login_required.json"),
    )])
    .await;
    let error = fake.client().remove(&access_token()).await.unwrap_err();
    assert!(matches!(error, PlaidError::LoginRequired), "{error:?}");
}

#[tokio::test]
async fn a_refused_grant_of_access_asks_for_a_repair() {
    let fake = serve(vec![Reply::status(
        400,
        fixture("error_access_not_granted.json"),
    )])
    .await;
    let error = fake.client().remove(&access_token()).await.unwrap_err();
    assert!(matches!(error, PlaidError::LoginRequired), "{error:?}");
}

#[tokio::test]
async fn an_unknown_connection_is_reported_as_gone() {
    let fake = serve(vec![Reply::status(
        400,
        fixture("error_item_not_found.json"),
    )])
    .await;
    let error = fake.client().remove(&access_token()).await.unwrap_err();
    assert!(matches!(error, PlaidError::ConnectionGone), "{error:?}");
}

#[tokio::test]
async fn another_error_keeps_its_status_and_code_and_no_message() {
    let fake = serve(vec![Reply::status(429, fixture("error_rate_limit.json"))]).await;
    let error = fake.client().remove(&access_token()).await.unwrap_err();
    match &error {
        PlaidError::Refused { status, code } => {
            assert_eq!(*status, 429);
            assert_eq!(
                code.as_ref().map(PlaidCode::as_str),
                Some("TRANSACTIONS_SYNC_LIMIT")
            );
        }
        other => panic!("{other:?}"),
    }
    let printed = everything_printed(&error);
    assert!(printed.contains("TRANSACTIONS_SYNC_LIMIT"), "{printed}");
    assert!(!printed.contains("rate limit exceeded"), "{printed}");
}

#[tokio::test]
async fn an_error_with_no_readable_code_is_refused_with_none() {
    let fake = serve(vec![
        Reply::status(500, "<html>sentinel-plaid-secret</html>"),
        Reply::status(400, r#"{"error_code": "sentinel-access-token"}"#),
        Reply::status(400, r#"{"error_code": 12}"#),
    ])
    .await;
    let client = fake.client();
    for status in [500, 400, 400] {
        let error = client.remove(&access_token()).await.unwrap_err();
        match &error {
            PlaidError::Refused { status: got, code } => {
                assert_eq!(*got, status);
                assert!(code.is_none(), "{code:?}");
            }
            other => panic!("{other:?}"),
        }
        assert_no_secret(&everything_printed(&error));
    }
}

#[tokio::test]
async fn a_success_that_cannot_be_read_prints_none_of_it() {
    let fake = serve(vec![
        Reply::ok("not json sentinel-access-token"),
        Reply::ok(
            r#"{"access_token": ["sentinel-access-token"], "item_id": "sentinel-plaid-secret"}"#,
        ),
    ])
    .await;
    let client = fake.client();
    let error = client.connection_state(&access_token()).await.unwrap_err();
    assert!(matches!(error, PlaidError::Unreadable), "{error:?}");
    assert_no_secret(&everything_printed(&error));
    let error = client
        .exchange(&Secret::new("sentinel-public-token".to_owned()))
        .await
        .unwrap_err();
    assert!(matches!(error, PlaidError::Unreadable), "{error:?}");
    assert_no_secret(&everything_printed(&error));
}

#[tokio::test]
async fn a_host_that_cannot_be_reached_is_a_transport_error() {
    let client = Fake::unreachable().await.client();
    let error = client.remove(&access_token()).await.unwrap_err();
    assert!(matches!(error, PlaidError::Transport(_)), "{error:?}");
    assert_no_secret(&everything_printed(&error));
}

#[tokio::test]
async fn a_redirect_is_never_followed() {
    let elsewhere = serve(vec![Reply::ok(fixture("item_remove.json"))]).await;
    let fake = serve(vec![Reply::redirect(format!(
        "{}/item/remove",
        elsewhere.base
    ))])
    .await;
    let error = fake.client().remove(&access_token()).await.unwrap_err();
    assert!(
        matches!(error, PlaidError::Refused { status: 302, .. }),
        "{error:?}"
    );
    assert!(elsewhere.requests().is_empty());
}

#[test]
fn a_code_is_kept_only_when_it_looks_like_a_plaid_code() {
    for code in ["ITEM_LOGIN_REQUIRED", "INTERNAL_SERVER_ERROR", "A1"] {
        assert_eq!(
            PlaidCode::parse(code).map(|c| c.to_string()),
            Some(code.to_owned())
        );
    }
    for code in [
        "",
        "item_login_required",
        "ITEM LOGIN",
        "ITEM-LOGIN",
        "ÉCHEC",
        &"A".repeat(65),
    ] {
        assert!(PlaidCode::parse(code).is_none(), "{code}");
    }
}

/// Every file under `tests/fixtures/plaid/`, found at any depth.
fn fixture_files() -> Vec<std::path::PathBuf> {
    let mut found = Vec::new();
    let mut folders = vec![std::path::PathBuf::from(format!(
        "{}/tests/fixtures/plaid",
        env!("CARGO_MANIFEST_DIR")
    ))];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(&folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
            } else {
                found.push(path);
            }
        }
    }
    found
}

#[test]
fn no_response_file_holds_anything_token_shaped() {
    let files = fixture_files();
    assert!(files.len() > 20, "found only {} files", files.len());
    for path in files {
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(
            super::sandbox::token_shaped(&text),
            None,
            "{}",
            path.display()
        );
    }
}

#[test]
fn a_token_a_plaid_address_or_a_random_identifier_is_token_shaped() {
    for (text, why) in [
        (
            r#"{"access_token": "access-sandbox-de3ce8ef-33f8-452c-a685-8671031fc0f6"}"#,
            "token prefix",
        ),
        ("public-production-0a1b", "token prefix"),
        ("link-sandbox-0a1b", "token prefix"),
        ("https://hosted.plaid.com/link/lp0a1b2c", "Plaid address"),
        ("de3ce8ef-33f8-452c-a685-8671031fc0f6", "uuid"),
        (
            r#"{"account_id": "BxBXxLj1m4HMXBm9WZZmCWVbPjX16EHwv99vp"}"#,
            "random identifier",
        ),
        (r#"{"request_id": "m8MDnv9okwxFNBV"}"#, "random identifier"),
        (r#"{"request_id": "mAbCdEfGhIjKlMn"}"#, "random identifier"),
        (r#"{"request_id": "mMDnvokwxFNBVqz"}"#, "random identifier"),
        (
            r#"{"secret": "0a1b2c3d4e5f6a7b8c9d0e1f2a3b4c"}"#,
            "random identifier",
        ),
        (
            r#"{"hosted_link_url": "https://secure.plaid.com/hl/lp9o97618r1r6p93oon62nr025950ro4s3"}"#,
            "Plaid address",
        ),
        ("https://cdn.plaid.com/link", "Plaid address"),
        ("https://hosted.Plaid.com/link/lp0a1b2c", "Plaid address"),
        ("https://secure.PLAID.COM/hl/abc", "Plaid address"),
        ("x-de3ce8ef-33f8-452c-a685-8671031fc0f6-y", "uuid"),
    ] {
        assert_eq!(super::sandbox::token_shaped(text), Some(why), "{text}");
    }
}

#[test]
fn a_placeholder_a_date_or_bank_words_are_not_token_shaped() {
    for text in [
        r#"{"account_id": "account-placeholder-3"}"#,
        r#"{"link_token": "link-token-placeholder-12"}"#,
        "https://hosted.plaid.example/link/placeholder-1",
        "2026-12-08T10:30:00Z",
        "Plaid Checking 0000",
        "INTERNAL_SERVER_ERROR",
        "McDonald's #4412",
        "account-checking-1",
        "https://plaid.com/docs/errors/",
        "TRANSACTIONS_SYNC_LIMIT",
        "documentation",
    ] {
        assert_eq!(super::sandbox::token_shaped(text), None, "{text}");
    }
}
