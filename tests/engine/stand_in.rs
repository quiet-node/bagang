//! Runs `bagang bank` against a `bagang serve` whose settings name a local stand-in for Plaid. The stand-in is a listener of the test, so no test here reaches Plaid.

use crate::common::{Folders, Server, create_key, logs, point_at, stderr, stdout};
use crate::mcp::tool_2026;
use serde_json::{Value, json};
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::{Output, Stdio};
use std::sync::{Arc, Mutex};

const KEYS: &str = "sandbox\nsentinel-client-id\nsentinel-plaid-secret\n";

/// One request as it arrived: its path, and its head and body as text.
#[derive(Clone, Debug)]
pub struct Received {
    pub path: String,
    pub text: String,
}

/// A listener on a loopback port of its own that answers each request with `answer` of its path, a status line with any extra headers and a body, and keeps what it received. It listens until the test program ends.
pub struct Listener {
    pub address: String,
    received: Arc<Mutex<Vec<Received>>>,
}

impl Listener {
    pub fn start(answer: impl Fn(&str) -> (String, String) + Send + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let received = Arc::new(Mutex::new(Vec::new()));
        let kept = Arc::clone(&received);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Some((stream, request)) = stream.ok().and_then(read_request) else {
                    continue;
                };
                let (head, body) = answer(&request.path);
                kept.lock().unwrap().push(request);
                respond(stream, &head, &body);
            }
        });
        Self { address, received }
    }

    /// A listener that nothing may call.
    fn unused() -> Self {
        Self::start(|_| ("200 OK".to_owned(), "{}".to_owned()))
    }

    pub fn received(&self) -> Vec<Received> {
        self.received.lock().unwrap().clone()
    }
}

/// Reads one request, or `None` for a connection that sends no whole request.
fn read_request(stream: TcpStream) -> Option<(TcpStream, Received)> {
    let mut reader = BufReader::new(stream);
    let mut text = String::new();
    let mut length = 0;
    loop {
        let start = text.len();
        if reader.read_line(&mut text).ok()? == 0 {
            return None;
        }
        let line = text[start..].trim_end();
        if line.is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            length = value.trim().parse().ok()?;
        }
    }
    let path = text.split_whitespace().nth(1)?.to_owned();
    let mut body = vec![0; length];
    reader.read_exact(&mut body).ok()?;
    text.push_str(&String::from_utf8_lossy(&body));
    Some((reader.into_inner(), Received { path, text }))
}

fn respond(mut stream: TcpStream, head: &str, body: &str) {
    // The caller may have gone away; the test then fails on what it did not receive.
    let _ = write!(
        stream,
        "HTTP/1.1 {head}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
}

fn fixture(name: &str) -> String {
    fs::read_to_string(format!(
        "{}/tests/fixtures/plaid/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap()
}

/// Plaid's answer to `path` for a sign-in that is finished at once and an account list with no transactions yet, with the placeholder tokens of the fixtures.
pub fn placeholders(path: &str) -> (String, String) {
    let body = match path {
        "/link/token/create" => fixture("link_token_create.json")
            .replace("2026-12-08T10:30:00Z", "2999-01-01T00:00:00Z"),
        "/link/token/get" => fixture("link_token_get_connected.json"),
        "/item/public_token/exchange" => fixture("item_public_token_exchange.json"),
        "/item/get" => fixture("item_get_healthy.json"),
        "/accounts/get" => fixture("accounts_get.json"),
        "/transactions/sync" => fixture("transactions_sync_empty.json"),
        "/item/remove" => fixture("item_remove.json"),
        _ => return ("404 Not Found".to_owned(), "{}".to_owned()),
    };
    ("200 OK".to_owned(), body)
}

/// The same answers with sentinels for the tokens, so a test finds a token that leaves the engine.
fn plaid(path: &str) -> (String, String) {
    let (head, body) = placeholders(path);
    let body = body
        .replace("link-token-placeholder-1", "sentinel-link-token")
        .replace("public-token-placeholder-1", "sentinel-public-token")
        .replace("access-token-placeholder-1", "sentinel-access-token");
    (head, body)
}

/// Names `address` as the stand-in in the settings file.
pub fn name_stand_in(folders: &Folders, address: &str) {
    fs::write(
        folders.data.join("settings.json"),
        format!(r#"{{"port": 0, "plaid_stand_in": "{address}"}}"#),
    )
    .unwrap();
}

/// Starts the server with every proxy variable naming `proxy`.
fn serve_behind(folders: &Folders, proxy: &Listener) -> Server {
    let mut serve = folders.command(&["serve"]);
    for name in ["HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY"] {
        let address = format!("http://{}", proxy.address);
        serve.env(name, &address);
        serve.env(name.to_lowercase(), &address);
    }
    serve.env_remove("NO_PROXY").env_remove("no_proxy");
    Server::spawn(serve)
}

/// Runs `bagang bank keys` with the made-up keys on its standard input.
pub fn store_keys(folders: &Folders) -> Output {
    let mut child = folders
        .command(&["bank", "keys"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(KEYS.as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

fn assert_no_secret(texts: &[String]) {
    for text in texts {
        assert!(!text.contains("sentinel"), "{text}");
    }
}

#[test]
fn a_bank_connects_through_the_stand_in_alone_and_its_accounts_are_listed() {
    let folders = Folders::new();
    let stand_in = Listener::start(plaid);
    let proxy = Listener::unused();
    name_stand_in(&folders, &stand_in.address);
    let server = serve_behind(&folders, &proxy);

    let keys = store_keys(&folders);
    assert!(keys.status.success(), "{keys:?}");
    let connected = folders.run(&["bank", "connect"]);
    assert!(connected.status.success(), "{connected:?}");
    let listed = folders.run(&["account", "list"]);
    assert!(listed.status.success(), "{listed:?}");
    for name in ["Checking", "Credit Card"] {
        assert!(stdout(&listed).contains(name), "{}", stdout(&listed));
    }

    let received = stand_in.received();
    for path in [
        "/link/token/create",
        "/link/token/get",
        "/item/public_token/exchange",
        "/accounts/get",
    ] {
        assert!(
            received.iter().any(|request| request.path == path),
            "{path} never reached the stand-in"
        );
    }
    for request in &received {
        assert!(request.text.contains("sentinel-client-id"), "{request:?}");
        assert!(
            request.text.contains("sentinel-plaid-secret"),
            "{request:?}"
        );
    }
    let proxied = proxy.received();
    assert!(proxied.is_empty(), "{proxied:?}");

    // The keys were stored while the server ran, so the bank is read and nothing warns.
    let status = folders.run(&["sync-status", "--owner"]);
    assert!(status.status.success(), "{status:?}");
    let answer: serde_json::Value = serde_json::from_str(&stdout(&status)).unwrap();
    let connection = &answer["data"]["accounts"][0]["connection"];
    assert!(connection["id"].is_i64(), "{answer}");
    assert_eq!(
        connection["not_updating_warning"],
        serde_json::Value::Null,
        "{answer}"
    );

    // An agent gets the same answer from the command line and from MCP.
    let reader = create_key(&folders, "reader", "read-only");
    point_at(&folders, &server);
    let by_command = |args: &[&str]| -> Value {
        let output = folders
            .command(args)
            .env("BAGANG_API_KEY", &reader)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        serde_json::from_str(&stdout(&output)).unwrap()
    };
    let by_mcp = |tool: &str, arguments: Value| {
        let (answer, is_error) = tool_2026(&server, &reader, tool, arguments);
        assert!(!is_error, "{answer}");
        answer
    };
    for overview in [
        by_command(&["overview", "--from", "2026-03-01", "--to", "2026-03-31"]),
        by_mcp(
            "overview",
            json!({"from": "2026-03-01", "to": "2026-03-31"}),
        ),
    ] {
        assert_eq!(overview["data"]["not_updating"], json!([]), "{overview}");
        assert!(
            !overview.to_string().contains("No Plaid keys are stored"),
            "{overview}"
        );
    }
    for status in [
        by_command(&["sync-status"]),
        by_mcp("accounts_and_sync_status", json!({})),
    ] {
        let connection = &status["data"]["accounts"][0]["connection"];
        assert!(connection["id"].is_i64(), "{status}");
        assert_eq!(connection["not_updating_warning"], Value::Null, "{status}");
    }

    // A server started again calls the stand-in with the stored keys.
    let first_run = server.stop_and_read();
    let before = stand_in.received().len();
    name_stand_in(&folders, &stand_in.address);
    let server = serve_behind(&folders, &proxy);
    let again = folders.run(&["bank", "connect"]);
    assert!(stand_in.received().len() > before, "{again:?}");
    let proxied = proxy.received();
    assert!(proxied.is_empty(), "{proxied:?}");
    let second_run = server.stop_and_read();
    assert!(!logs(&folders).contains("no Plaid keys are stored"));
    assert_no_secret(&[
        first_run,
        second_run,
        stdout(&keys),
        stderr(&keys),
        stdout(&connected),
        stderr(&connected),
        stdout(&listed),
        stderr(&listed),
        stdout(&again),
        stderr(&again),
        logs(&folders),
    ]);
}

#[test]
fn a_connected_bank_is_removed_at_plaid_only_with_the_yes_flag_when_there_is_no_terminal() {
    let folders = Folders::new();
    let stand_in = Listener::start(plaid);
    name_stand_in(&folders, &stand_in.address);
    let _server = Server::start(&folders);
    let keys = store_keys(&folders);
    assert!(keys.status.success(), "{keys:?}");
    let connected = folders.run(&["bank", "connect"]);
    assert!(connected.status.success(), "{connected:?}");
    let removals = || {
        let received = stand_in.received();
        received
            .iter()
            .filter(|request| request.path == "/item/remove")
            .count()
    };
    let refused = folders.run(&["bank", "remove", "1"]);
    assert_eq!(refused.status.code(), Some(1), "{refused:?}");
    assert!(
        stdout(&refused).contains("removal_not_confirmed"),
        "{refused:?}"
    );
    assert_eq!(removals(), 0);
    let removed = folders.run(&["bank", "remove", "1", "--yes"]);
    assert!(removed.status.success(), "{removed:?}");
    let answer: Value = serde_json::from_str(&stdout(&removed)).unwrap();
    assert_eq!(answer["data"]["removed"], true, "{answer}");
    assert!(
        stderr(&removed).starts_with("This ends connection 1: "),
        "{removed:?}"
    );
    assert_eq!(removals(), 1);
    assert_no_secret(&[
        stdout(&refused),
        stderr(&refused),
        stdout(&removed),
        stderr(&removed),
    ]);
}

#[test]
fn a_redirect_from_the_stand_in_is_not_followed() {
    let folders = Folders::new();
    let elsewhere = Listener::unused();
    let location = format!("http://{}/link/token/create", elsewhere.address);
    let stand_in = Listener::start(move |_| {
        (
            format!("307 Temporary Redirect\r\nLocation: {location}"),
            "{}".to_owned(),
        )
    });
    name_stand_in(&folders, &stand_in.address);
    let server = Server::start(&folders);

    let keys = store_keys(&folders);
    assert_eq!(keys.status.code(), Some(1), "{keys:?}");
    assert_eq!(stand_in.received().len(), 1);
    let followed = elsewhere.received();
    assert!(followed.is_empty(), "{followed:?}");
    assert!(!folders.data.join("plaid-keys.json").exists());
    let served = server.stop_and_read();
    assert_no_secret(&[served, stdout(&keys), stderr(&keys), logs(&folders)]);
}

#[test]
fn a_stand_in_that_is_not_a_loopback_ip_address_stops_every_command_that_loads_the_settings() {
    let folders = Folders::new();
    for address in [
        "localhost:9000",
        "192.0.2.1:9000",
        "sentinel-client-id:sentinel-plaid-secret@127.0.0.1:9000",
    ] {
        name_stand_in(&folders, address);
        for args in [&["serve"][..], &["status"], &["bank", "connect"]] {
            let output = folders.run(args);
            assert!(!output.status.success(), "{address} {args:?}: {output:?}");
            let error = stderr(&output);
            assert!(error.contains("plaid_stand_in"), "{error}");
            assert_eq!(stdout(&output), "");
            assert_no_secret(&[error]);
        }
        assert!(!folders.socket().exists());
        assert!(!folders.data.join("logs").exists());
    }
}
