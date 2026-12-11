//! Runs `bagang account` against `bagang serve`: the owner commands that list, create, and close accounts over the owner socket (ADR-0024 decisions 12 and 13).

use crate::common::{Folders, Server, create_key, point_at, stdout};
use serde_json::Value;

/// The answer printed by a `bagang` command.
fn printed(output: &std::process::Output) -> Value {
    serde_json::from_str(&stdout(output)).unwrap()
}

#[test]
fn the_owner_creates_lists_and_closes_accounts_over_the_owner_socket() {
    let folders = Folders::new();
    let _server = Server::start(&folders);
    let created = folders.run(&["account", "create", "Credit union checking"]);
    assert!(created.status.success(), "{created:?}");
    let created = printed(&created);
    assert_eq!(created["data"]["name"], "Credit union checking");
    assert_eq!(created["data"]["closed"], false);
    let id = created["data"]["id"].to_string();

    let listed = printed(&folders.run(&["account", "list"]));
    assert_eq!(listed["data"]["total"], 1);
    assert_eq!(listed["data"]["accounts"][0]["institution"], Value::Null);

    let closed = folders.run(&["account", "close", &id]);
    assert!(closed.status.success(), "{closed:?}");
    assert_eq!(printed(&closed)["data"]["closed"], true);
    let again = folders.run(&["account", "close", &id]);
    assert!(again.status.success(), "{again:?}");
    assert_eq!(printed(&again)["data"]["closed"], false);

    let listed = printed(&folders.run(&["account", "list", "--cursor", &id]));
    assert_eq!(listed["data"]["accounts"][0]["closed"], true);

    let unknown = folders.run(&["account", "close", "99"]);
    assert_eq!(unknown.status.code(), Some(1), "{unknown:?}");
    assert_eq!(printed(&unknown)["error"]["code"], "account_not_found");
    let unnamed = folders.run(&["account", "create", ""]);
    assert_eq!(unnamed.status.code(), Some(1), "{unnamed:?}");
    assert_eq!(printed(&unnamed)["error"]["code"], "account_name_invalid");
}

#[test]
fn the_owner_undoes_the_close_of_an_account_with_bagang_undo_owner() {
    let folders = Folders::new();
    let server = Server::start(&folders);
    point_at(&folders, &server);
    let created = printed(&folders.run(&["account", "create", "Checking"]));
    let id = created["data"]["id"].to_string();
    folders.run(&["account", "close", &id]);
    let key = create_key(&folders, "reader", "read-only");
    let history = folders
        .command(&["history"])
        .env("BAGANG_API_KEY", &key)
        .output()
        .unwrap();
    assert!(history.status.success(), "{history:?}");
    let history = printed(&history);
    let batch_of = |operation: &str| {
        history["data"]["entries"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["operation"] == operation)
            .unwrap()["batch"]
            .to_string()
    };
    let closed = batch_of("close_account");

    let undone = folders.run(&["undo", &closed, "--owner"]);
    assert!(undone.status.success(), "{undone:?}");
    assert_eq!(printed(&undone)["data"]["restored"], 1);
    let listed = printed(&folders.run(&["account", "list"]));
    assert_eq!(listed["data"]["accounts"][0]["closed"], false);

    let again = folders.run(&["undo", &closed, "--owner"]);
    assert_eq!(again.status.code(), Some(1), "{again:?}");
    assert_eq!(printed(&again)["error"]["code"], "already_undone");
    let refused = folders.run(&["undo", &batch_of("create_account"), "--owner"]);
    assert_eq!(refused.status.code(), Some(1), "{refused:?}");
    assert_eq!(printed(&refused)["error"]["code"], "batch_not_undoable");
    let preview = folders.run(&["undo", &closed, "--owner", "--preview"]);
    assert_eq!(preview.status.code(), Some(2), "{preview:?}");
}

#[test]
fn an_account_command_without_a_running_engine_exits_3() {
    let folders = Folders::new();
    let output = folders.run(&["account", "list"]);
    assert_eq!(output.status.code(), Some(3), "{output:?}");
}
