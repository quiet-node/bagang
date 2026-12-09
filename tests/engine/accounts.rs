//! Runs `bagang account` against `bagang serve`: the owner commands that list, create, and close accounts over the owner socket (ADR-0024 decisions 12 and 13).

use crate::common::{Folders, Server, stdout};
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
fn an_account_command_without_a_running_engine_exits_3() {
    let folders = Folders::new();
    let output = folders.run(&["account", "list"]);
    assert_eq!(output.status.code(), Some(3), "{output:?}");
}
