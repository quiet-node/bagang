//! Runs `bagang bank` against `bagang serve`: the guided prompt that stores the Plaid keys, over the owner socket only (ADR-0007 decisions 1 to 3 and 6, ADR-0025 decision 3). No test here reaches Plaid; the engine's own tests check the keys against a local stand-in.

use crate::common::{
    Folders, Server, VERSION, create_key, http, logs, owner, post, stderr, stdout,
};
use crate::seed;
use std::io::{Read, Write};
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

#[test]
fn the_http_port_does_not_offer_the_connect_commands() {
    let folders = Folders::new();
    let server = Server::start(&folders);
    let key = create_key(&folders, "claude", "full");
    let headers = format!(
        "Host: {}\r\nAuthorization: Bearer {key}\r\n",
        server.address
    );
    for command in [
        "connect_bank",
        "sign_in",
        "answer_sign_in",
        "cancel_sign_in",
        "repair_connection",
        "check_remove_connection",
        "remove_connection",
        "bank_accounts",
        "correct_account",
    ] {
        for path in [format!("/op/{command}"), format!("/owner/{command}")] {
            let response = http(&server.address, &post(&path, &headers));
            assert_eq!(response.status, 404, "{path}: {response:?}");
        }
    }
}

#[test]
fn connect_with_no_plaid_keys_asks_for_them_first() {
    let folders = Folders::new();
    let _server = Server::start(&folders);
    let mut child = folders
        .command(&["bank", "connect"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    drop(child.stdin.take());
    let output = child.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let error = stderr(&output);
    assert!(error.contains("Enter the two Plaid keys"), "{error}");
    assert!(error.contains("nothing was stored"), "{error}");
    assert!(!error.contains("already connected"), "{error}");
    assert!(!folders.data.join("plaid-keys.json").exists());
}

#[test]
fn connect_first_lists_the_connected_banks_and_what_a_second_sign_in_can_break() {
    let folders = Folders::new();
    let _server = Server::start(&folders);
    let removed = seed::bank(&folders, Some("Removed Bank"), true);
    seed::account(&folders, "Cash");
    let mut banks = vec![
        (
            seed::bank(&folders, Some("Tartan\u{1b}[2J Bank"), false),
            "Tartan[2J Bank".to_owned(),
        ),
        (
            seed::bank(&folders, None, false),
            "a bank with no name".to_owned(),
        ),
        (
            seed::bank(&folders, Some("\u{200b}"), false),
            "a bank with no name".to_owned(),
        ),
    ];
    // More accounts than one page of sync status holds.
    for number in 1..=60 {
        banks.push((
            seed::bank(&folders, Some(&format!("Bank {number}")), false),
            format!("Bank {number}"),
        ));
    }
    // With no Plaid keys the command stops at their question, which comes after the list.
    let output = folders
        .command(&["bank", "connect"])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let error = stderr(&output);
    let list = &error[..error.find("Enter the two Plaid keys").unwrap()];
    for (connection, bank) in &banks {
        let line = format!("connection {connection}: {bank}\n");
        assert_eq!(list.matches(&line).count(), 1, "{line}{list}");
    }
    assert_eq!(list.matches("\nconnection ").count(), banks.len(), "{list}");
    assert!(!list.contains("Removed Bank"), "{list}");
    assert!(!list.contains(&format!("connection {removed}:")), "{list}");
    assert!(list.contains("can break"), "{list}");
    assert!(
        list.contains("is refused when Plaid says it is the same bank"),
        "{list}"
    );
    assert!(list.contains("bagang bank repair <connection>"), "{list}");
    assert!(!error.contains("sentinel"), "{error}");
}

#[test]
fn connect_first_names_the_repair_as_the_only_step_at_a_connected_bank() {
    let folders = Folders::new();
    let _server = Server::start(&folders);
    seed::bank(&folders, Some("Tartan Bank"), false);
    let output = folders
        .command(&["bank", "connect"])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let error = stderr(&output);
    let list = &error[..error.find("Enter the two Plaid keys").unwrap()];
    assert!(
        list.contains("To sign in again there, run bagang bank repair <connection> instead."),
        "{list}"
    );
    assert!(
        list.contains(
            "If the repair does not help, leave the bank connected: its posted purchases stay counted, and bagang sync-status --owner shows its state. One more account of that bank cannot be shared in this version."
        ),
        "{list}"
    );
    assert!(!list.contains("bagang bank remove"), "{list}");
}

#[test]
fn cancelling_a_sign_in_that_does_not_exist_is_refused_with_its_code() {
    let folders = Folders::new();
    let _server = Server::start(&folders);
    let output = folders.command(&["bank", "cancel", "5"]).output().unwrap();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let answer: serde_json::Value = serde_json::from_str(&stdout(&output)).unwrap();
    assert_eq!(answer["error"]["code"], "sign_in_not_found");
}

#[test]
fn a_command_on_a_connection_that_does_not_exist_is_refused_with_its_code() {
    let folders = Folders::new();
    let _server = Server::start(&folders);
    for command in ["repair", "remove", "accounts"] {
        let output = folders.command(&["bank", command, "5"]).output().unwrap();
        assert_eq!(output.status.code(), Some(1), "{command}: {output:?}");
        let answer: serde_json::Value = serde_json::from_str(&stdout(&output)).unwrap();
        assert_eq!(answer["error"]["code"], "connection_not_found", "{command}");
        let hint = answer["error"]["hint"].as_str().unwrap();
        assert!(
            hint.contains("bagang sync-status --owner"),
            "{command}: {hint}"
        );
        let help = folders
            .command(&["bank", command, "--help"])
            .output()
            .unwrap();
        assert!(help.status.success(), "{command}: {help:?}");
        assert!(
            stdout(&help).contains("sync-status --owner"),
            "{command}: {help:?}"
        );
    }
}

/// Answers the next owner commands on the socket of `folders` in place of the engine, each with the next body of `answers`. Returns the requests.
fn answer_with(folders: &Folders, answers: &[String]) -> std::thread::JoinHandle<Vec<String>> {
    let listener = std::os::unix::net::UnixListener::bind(folders.socket()).unwrap();
    let answers = answers.to_vec();
    std::thread::spawn(move || {
        let mut requests = Vec::new();
        for body in answers {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"}") {
                let mut part = [0; 1024];
                let read = stream.read(&mut part).unwrap();
                assert_ne!(read, 0, "the request ends before its body");
                request.extend_from_slice(&part[..read]);
            }
            let length = body.len();
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n{body}"
            )
            .unwrap();
            requests.push(String::from_utf8(request).unwrap());
        }
        requests
    })
}

/// The number of a connection can stand for another bank after a restore, so the server can judge a removal only by what the command read before it.
#[test]
fn a_removal_carries_what_the_command_read_of_the_connection() {
    for removed in [true, false] {
        let read = serde_json::json!({"institution": "First Platypus Bank", "open_accounts": 2, "connected_at": "2026-12-01T00:00:00Z", "removed": removed});
        let checked = serde_json::json!({"ok": true, "data": read});
        let answered = serde_json::json!({"ok": true, "data": {"removed": !removed}});
        let folders = Folders::new();
        let engine = answer_with(&folders, &[checked.to_string(), answered.to_string()]);
        let output = folders.run(&["bank", "remove", "1", "--yes"]);
        assert!(output.status.success(), "{output:?}");
        let requests = engine.join().unwrap();
        assert!(requests[1].starts_with("POST /owner/remove_connection "));
        let (_, body) = requests[1].split_once("\r\n\r\n").unwrap();
        let sent: serde_json::Value = serde_json::from_str(body).unwrap();
        assert_eq!(sent, serde_json::json!({"connection": 1, "shown": read}));
    }
}

#[test]
fn text_from_a_bank_cannot_control_the_terminal_through_a_printed_answer() {
    let hidden = "Card\u{9b}2J\u{202e}\u{e0049}";
    let account = serde_json::json!({"id": 1, "name": "Card", "institution": null, "last_four": null, "closed": false});
    let accounts = serde_json::json!({"ok": true, "data": {"accounts": [{
        "connection": 1, "provider_account": hidden, "ended": false, "name": hidden, "last_four": hidden,
        "account": account, "choices": [],
    }]}});
    let started = serde_json::json!({"ok": true, "data": {"id": 1, "url": "https://hosted.plaid.example/link/placeholder-1", "expires_at": "2099-01-01T00:00:00Z"}});
    let ended = |state: &str| serde_json::json!({"ok": true, "data": {"state": state, "questions": [], "error_code": hidden}});
    for (args, answers) in [
        (&["status"][..], vec![accounts.clone()]),
        (&["bank", "accounts", "1"], vec![accounts]),
        (
            &["bank", "repair", "1"],
            vec![started.clone(), ended("expired")],
        ),
        (&["bank", "repair", "1"], vec![started, ended("cancelled")]),
    ] {
        let folders = Folders::new();
        let bodies: Vec<String> = answers.iter().map(ToString::to_string).collect();
        let engine = answer_with(&folders, &bodies);
        let output = folders.run(args);
        engine.join().unwrap();
        let printed = stdout(&output);
        assert!(
            printed
                .trim_end()
                .chars()
                .all(|c| c.is_ascii_graphic() || c == ' '),
            "{args:?}: {printed:?}"
        );
        let answer: serde_json::Value = serde_json::from_str(&printed).unwrap();
        assert_eq!(Some(&answer), answers.last(), "{args:?}");
        let errors = stderr(&output);
        assert!(
            errors
                .chars()
                .all(|c| c.is_ascii_graphic() || c == ' ' || c == '\n'),
            "{args:?}: {errors:?}"
        );
    }
}

/// What the help of a removal and the text before its question both warn of.
const COUNTED_WRONG: &str =
    "In this version totals can be wrong after the same bank is connected again";

#[test]
fn a_removal_with_no_terminal_shows_what_ends_removes_nothing_and_names_the_flag() {
    let folders = Folders::new();
    let _server = Server::start(&folders);
    let bank = seed::bank(&folders, Some("Tartan\u{1b}[2J Bank"), false);
    let output = folders
        .command(&["bank", "remove", &bank])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let answer: serde_json::Value = serde_json::from_str(&stdout(&output)).unwrap();
    assert_eq!(answer["ok"], false, "{answer}");
    assert_eq!(answer["error"]["code"], "removal_not_confirmed", "{answer}");
    let error = stderr(&output);
    let ends =
        format!("This ends connection {bank}: Tartan[2J Bank, and closes its 2 open accounts.");
    for said in [&ends, COUNTED_WRONG, "--yes"] {
        assert!(error.contains(said), "{said}: {error}");
    }
    assert!(!error.contains("Remove this bank?"), "{error}");
    assert!(!error.contains("sentinel"), "{error}");
    let status = folders.run(&["sync-status", "--owner"]);
    let status: serde_json::Value = serde_json::from_str(&stdout(&status)).unwrap();
    for account in status["data"]["accounts"].as_array().unwrap() {
        assert_eq!(account["closed"], false, "{status}");
        assert!(account["connection"]["removed_at"].is_null(), "{status}");
    }
}

#[test]
fn removing_a_bank_that_was_removed_answers_that_nothing_was_removed_with_no_question() {
    let folders = Folders::new();
    let _server = Server::start(&folders);
    let bank = seed::bank(&folders, Some("Removed Bank"), true);
    for args in [
        &["bank", "remove", &bank][..],
        &["bank", "remove", &bank, "--yes"],
    ] {
        let output = folders.run(args);
        assert!(output.status.success(), "{args:?}: {output:?}");
        let answer: serde_json::Value = serde_json::from_str(&stdout(&output)).unwrap();
        assert_eq!(answer["data"]["removed"], false, "{args:?}: {answer}");
        assert_eq!(stderr(&output), "", "{args:?}");
    }
}

/// The help warns the owner before a removal, which cannot be undone.
#[test]
fn the_help_of_a_removal_and_of_closing_an_account_says_that_a_removal_cannot_be_undone() {
    let folders = Folders::new();
    for (command, said) in [
        (
            ["bank", "remove"],
            format!("A removal cannot be undone. {COUNTED_WRONG}"),
        ),
        (
            ["account", "close"],
            "An account of a connected bank cannot be closed on its own, unless sync-status shows a not_listed_warning for it: removing the bank closes all its accounts and cannot be undone".to_owned(),
        ),
    ] {
        let output = folders.command(&command).arg("--help").output().unwrap();
        assert!(output.status.success(), "{output:?}");
        let help = stdout(&output);
        assert!(help.contains(&said), "{said}: {help}");
    }
}

/// A `POST` of `body` over the owner socket to `/owner/<command>`, stating the tool's version.
fn owner_post(folders: &Folders, command: &str, body: &str) -> crate::common::Response {
    let request = format!(
        "POST /owner/{command} HTTP/1.1\r\nBagang-Version: {VERSION}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    owner(&folders.socket(), &request)
}

#[test]
fn the_owner_socket_answers_each_connect_command_with_its_code() {
    let folders = Folders::new();
    let _server = Server::start(&folders);
    for (command, body, code) in [
        ("connect_bank", "{}", "plaid_keys_missing"),
        ("connect_bank", r#"{"x": 1}"#, "invalid_request"),
        ("sign_in", r#"{"id": 1}"#, "sign_in_not_found"),
        ("sign_in", "{}", "invalid_request"),
        (
            "answer_sign_in",
            r#"{"id": 1, "answers": []}"#,
            "sign_in_not_found",
        ),
        ("answer_sign_in", "{}", "invalid_request"),
        ("cancel_sign_in", r#"{"id": 1}"#, "sign_in_not_found"),
        ("cancel_sign_in", "{}", "invalid_request"),
        (
            "repair_connection",
            r#"{"connection": 1}"#,
            "connection_not_found",
        ),
        ("repair_connection", "{}", "invalid_request"),
        (
            "check_remove_connection",
            r#"{"connection": 1}"#,
            "connection_not_found",
        ),
        ("check_remove_connection", "{}", "invalid_request"),
        (
            "remove_connection",
            r#"{"connection": 1, "shown": {"institution": null, "open_accounts": 0, "connected_at": "2026-12-01T00:00:00Z", "removed": false}}"#,
            "connection_not_found",
        ),
        (
            "remove_connection",
            r#"{"connection": 1}"#,
            "invalid_request",
        ),
        (
            "bank_accounts",
            r#"{"connection": 1}"#,
            "connection_not_found",
        ),
        ("bank_accounts", "{}", "invalid_request"),
        (
            "correct_account",
            r#"{"connection": 1, "provider_account": "a", "from": 1}"#,
            "connection_not_found",
        ),
        ("correct_account", "{}", "invalid_request"),
    ] {
        let response = owner_post(&folders, command, body);
        let answer: serde_json::Value = serde_json::from_str(&response.body).unwrap();
        assert_eq!(
            answer["error"]["code"], code,
            "{command} {body}: {response:?}"
        );
    }
}
