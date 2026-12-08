//! Runs `bagang key` against `bagang serve`: the owner commands that create, list, and remove keys over the owner socket, the key check on every agent request, and the log line of every refusal (ADR-0005, ADR-0016 decisions 7 to 11).

use crate::common::{Folders, Response, Server, create_key, http, post, stdout};
use serde_json::Value;

/// The answer printed by a `bagang` command.
fn printed(output: &std::process::Output) -> Value {
    serde_json::from_str(&stdout(output)).unwrap()
}

/// An agent request to `path` with the given `Authorization` value, if any.
fn agent(server: &Server, path: &str, authorization: Option<&str>) -> Response {
    let mut headers = format!("Host: {}\r\n", server.address);
    if let Some(value) = authorization {
        headers.push_str(&format!("Authorization: {value}\r\n"));
    }
    http(&server.address, &post(path, &headers))
}

fn assert_refused(response: &Response, status: u16, code: &str) {
    assert_eq!(response.status, status, "{response:?}");
    assert!(
        response.body.contains(&format!(r#""code":"{code}""#)),
        "{response:?}"
    );
}

/// Every log file of the data folder, joined.
fn logs(folders: &Folders) -> String {
    let mut text = String::new();
    for entry in std::fs::read_dir(folders.data.join("logs")).unwrap() {
        text.push_str(&std::fs::read_to_string(entry.unwrap().path()).unwrap());
    }
    text
}

#[test]
fn the_owner_creates_lists_and_removes_keys_over_the_owner_socket() {
    let folders = Folders::new();
    let _server = Server::start(&folders);
    let created = folders.run(&["key", "create", "claude", "--kind", "read-only"]);
    assert!(created.status.success(), "{created:?}");
    let created = printed(&created);
    assert_eq!(created["ok"], true);
    assert_eq!(created["data"]["name"], "claude");
    assert_eq!(created["data"]["kind"], "read_only");
    let key = created["data"]["key"].as_str().unwrap();
    assert!(key.starts_with("bagang_readonly_"), "{key}");
    let id = created["data"]["id"].to_string();

    let listed = folders.run(&["key", "list"]);
    assert!(listed.status.success(), "{listed:?}");
    let text = stdout(&listed);
    assert!(!text.contains(key), "{text}");
    let listed = printed(&listed);
    assert_eq!(listed["data"]["total"], 1);
    assert_eq!(listed["data"]["keys"][0]["name"], "claude");
    assert_eq!(listed["data"]["keys"][0]["removed_at"], Value::Null);

    let removed = folders.run(&["key", "remove", &id]);
    assert!(removed.status.success(), "{removed:?}");
    assert_eq!(printed(&removed)["data"]["removed"], true);
    let again = folders.run(&["key", "remove", &id]);
    assert!(again.status.success(), "{again:?}");
    assert_eq!(printed(&again)["data"]["removed"], false);

    let reused = folders.run(&["key", "create", "claude", "--kind", "full"]);
    assert_eq!(reused.status.code(), Some(1), "{reused:?}");
    assert_eq!(printed(&reused)["error"]["code"], "key_name_taken");
    let listed = printed(&folders.run(&["key", "list", "--cursor", &id]));
    assert_ne!(listed["data"]["keys"][0]["removed_at"], Value::Null);
}

#[test]
fn a_key_command_with_an_unknown_kind_is_a_usage_error() {
    let folders = Folders::new();
    let output = folders.run(&["key", "create", "claude", "--kind", "admin"]);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(stdout(&output).is_empty());
}

#[test]
fn a_key_command_without_a_running_engine_exits_3() {
    let folders = Folders::new();
    let output = folders.run(&["key", "list"]);
    assert_eq!(output.status.code(), Some(3), "{output:?}");
}

#[test]
fn an_agent_request_needs_a_key_that_exists_and_was_not_removed() {
    let folders = Folders::new();
    let server = Server::start(&folders);
    let key = create_key(&folders, "claude", "full");
    let bearer = format!("Bearer {key}");

    let accepted = agent(&server, "/op/anything", Some(&bearer));
    assert_refused(&accepted, 404, "unknown_operation");

    assert_refused(&agent(&server, "/op/anything", None), 401, "key_missing");
    let hex = key.strip_prefix("bagang_full_").unwrap();
    for unknown in [
        format!("Bearer bagang_sorter_{hex}"),
        format!("Basic {key}"),
        key.clone(),
        "Bearer ".to_owned(),
    ] {
        assert_refused(
            &agent(&server, "/op/anything", Some(&unknown)),
            401,
            "key_unknown",
        );
    }

    let listed = printed(&folders.run(&["key", "list"]));
    let id = listed["data"]["keys"][0]["id"].to_string();
    assert!(folders.run(&["key", "remove", &id]).status.success());
    let removed = agent(&server, "/op/anything", Some(&bearer));
    assert_refused(&removed, 401, "key_removed");
    assert!(removed.body.contains("claude"), "{removed:?}");
}

#[test]
fn every_refused_request_is_logged_with_the_key_name_and_reason_and_never_the_key() {
    let folders = Folders::new();
    let server = Server::start(&folders);
    let key = create_key(&folders, "claude", "full");
    let bearer = format!("Bearer {key}");
    let unknown = format!("bagang_full_{}", "ab".repeat(32));

    agent(&server, "/op/anything", None);
    agent(&server, "/op/anything", Some(&format!("Bearer {unknown}")));
    agent(&server, "/op/anything", Some(&bearer));
    let origin = http(
        &server.address,
        &post(
            "/op/anything",
            &format!(
                "Host: {}\r\nOrigin: http://attacker.example\r\nAuthorization: {bearer}\r\n",
                server.address
            ),
        ),
    );
    assert_refused(&origin, 403, "origin_refused");
    let id = printed(&folders.run(&["key", "list"]))["data"]["keys"][0]["id"].to_string();
    assert!(folders.run(&["key", "remove", &id]).status.success());
    agent(&server, "/op/anything", Some(&bearer));
    assert!(server.stop().success());

    let log = logs(&folders);
    let line = |reason: &str| {
        log.lines()
            .filter(|line| line.contains("refused") && line.contains(reason))
            .collect::<Vec<_>>()
    };
    assert_eq!(line("key_missing").len(), 1, "{log}");
    assert_eq!(line("key_unknown").len(), 1, "{log}");
    assert_eq!(line("origin_refused").len(), 1, "{log}");
    let unknown_operation = line("unknown_operation");
    assert_eq!(unknown_operation.len(), 1, "{log}");
    assert!(unknown_operation[0].contains("agent=claude"), "{log}");
    let removed = line("key_removed");
    assert_eq!(removed.len(), 1, "{log}");
    assert!(removed[0].contains("agent=claude"), "{log}");
    assert!(!line("key_missing")[0].contains("agent="), "{log}");
    let hex = key.strip_prefix("bagang_full_").unwrap();
    for secret in [key.as_str(), hex, unknown.as_str(), "abababab"] {
        assert!(!log.contains(secret), "the log holds a key: {log}");
    }
}
