//! Runs `bagang bank` against `bagang serve`: the guided prompt that stores the Plaid keys, over the owner socket only (ADR-0007 decisions 1 to 3 and 6, ADR-0025 decision 3). No test here reaches Plaid; the engine's own tests check the keys against a local stand-in.

use crate::common::{Folders, Server, create_key, http, logs, post, stderr, stdout};
use std::io::Write;
use std::process::{Output, Stdio};

/// Runs `bagang bank keys` with `answers` on its standard input.
fn keys(folders: &Folders, answers: &str) -> Output {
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
        .write_all(answers.as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

#[test]
fn keys_a_request_cannot_carry_are_refused_and_never_printed_logged_or_stored() {
    let folders = Folders::new();
    let server = Server::start(&folders);
    let output = keys(
        &folders,
        "sandbox\nsentinel-client-id\u{7f}\nsentinel-plaid-secret\n",
    );
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let answer: serde_json::Value = serde_json::from_str(&stdout(&output)).unwrap();
    assert_eq!(answer["error"]["code"], "plaid_keys_refused");
    assert!(!folders.data.join("plaid-keys.json").exists());
    drop(server);
    for printed in [stdout(&output), stderr(&output), logs(&folders)] {
        assert!(!printed.contains("sentinel"), "{printed}");
    }
}

#[test]
fn a_prompt_whose_input_ends_early_sends_and_stores_nothing() {
    let folders = Folders::new();
    let _server = Server::start(&folders);
    let output = keys(&folders, "production\nsentinel-client-id\n");
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let error = stderr(&output);
    assert!(error.contains("nothing was stored"), "{error}");
    assert!(!error.contains("sentinel"), "{error}");
    assert!(!folders.data.join("plaid-keys.json").exists());
}

#[test]
fn the_http_port_does_not_offer_the_plaid_keys_command() {
    let folders = Folders::new();
    let server = Server::start(&folders);
    let key = create_key(&folders, "claude", "full");
    let headers = format!(
        "Host: {}\r\nAuthorization: Bearer {key}\r\n",
        server.address
    );
    for path in ["/op/set_plaid_keys", "/owner/set_plaid_keys"] {
        let response = http(&server.address, &post(path, &headers));
        assert_ne!(response.status, 200, "{path}: {response:?}");
    }
    assert!(!folders.data.join("plaid-keys.json").exists());
}
