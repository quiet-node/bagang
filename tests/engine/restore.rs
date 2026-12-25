//! Restore over the owner socket, and the mode of a database newer than the engine.

use crate::common::{
    Folders, Server, VERSION, create_key, http, owner, post, set_mode, status, stderr, stdout,
    wait_until,
};
use crate::seed;
use std::fs;
use std::path::PathBuf;

/// Where SQLite keeps the schema version in the database file's header: 4 bytes, big-endian, at offset 60.
const USER_VERSION_OFFSET: usize = 60;

/// Runs `bagang backup` and returns the file it made.
fn backup(folders: &Folders) -> PathBuf {
    let output = folders.run(&["backup"]);
    assert!(output.status.success(), "{output:?}");
    let answer: serde_json::Value = serde_json::from_str(&stdout(&output)).unwrap();
    PathBuf::from(answer["data"]["file"].as_str().unwrap())
}

/// An agent request with `key` to a path no operation has: it passes the key check only with an active key.
fn agent_request(server: &Server, key: &str) -> crate::common::Response {
    let headers = format!(
        "Host: {}\r\nBagang-Version: {VERSION}\r\nAuthorization: Bearer {key}\r\n",
        server.address
    );
    http(&server.address, &post("/op/nothing", &headers))
}

#[test]
fn a_restore_by_a_relative_path_brings_back_the_backup_and_lists_the_active_keys() {
    let folders = Folders::new();
    let server = Server::start(&folders);
    let kept = create_key(&folders, "kept", "full");
    let file = backup(&folders);
    let later = create_key(&folders, "later", "full");

    let output = folders
        .command(&["restore", file.file_name().unwrap().to_str().unwrap()])
        .current_dir(file.parent().unwrap())
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let answer: serde_json::Value = serde_json::from_str(&stdout(&output)).unwrap();
    let active: Vec<&str> = answer["data"]["active_keys"]
        .as_array()
        .unwrap()
        .iter()
        .map(|key| key["name"].as_str().unwrap())
        .collect();
    assert_eq!(active, ["kept"]);
    assert!(
        answer["data"]["notice"]
            .as_str()
            .unwrap()
            .contains("cannot be undone")
    );
    let before = PathBuf::from(answer["data"]["before_restore"]["file"].as_str().unwrap());
    assert!(before.exists(), "{before:?}");

    assert_eq!(agent_request(&server, &kept).status, 404);
    let refused = agent_request(&server, &later);
    assert_eq!(refused.status, 401, "{refused:?}");
    assert!(
        refused.body.contains(r#""code":"key_removed""#),
        "{refused:?}"
    );
}

#[test]
fn a_newer_database_serves_only_status_and_restore_until_a_backup_is_restored() {
    let folders = Folders::new();
    let server = Server::start(&folders);
    let key = create_key(&folders, "kept", "full");
    // A backup made before the daily one is recorded restores a database that names none, and the scheduler makes the next only at its next check, up to a minute later.
    assert!(wait_until(
        || status(&folders)["backups"]["last_backup_at"].is_string()
    ));
    let last_backup_at = status(&folders)["backups"]["last_backup_at"].clone();
    let file = backup(&folders);
    assert_eq!(server.stop().code(), Some(0));
    let path = folders.data.join("bagang.db");
    let mut bytes = fs::read(&path).unwrap();
    bytes[USER_VERSION_OFFSET..USER_VERSION_OFFSET + 4].copy_from_slice(&99_u32.to_be_bytes());
    fs::write(&path, &bytes).unwrap();

    let server = Server::start(&folders);
    let reported = status(&folders);
    assert_eq!(reported["database_newer"]["found"], 99, "{reported}");
    for args in [
        &["key", "list"][..],
        &["key", "create", "another", "--kind", "full"],
        &["key", "remove", "1"],
        &["backup"],
        &["account", "list"],
        &["account", "close", "1"],
    ] {
        let output = folders.run(args);
        assert_eq!(output.status.code(), Some(1), "{args:?} {output:?}");
        assert!(
            stdout(&output).contains(r#""code":"database_newer""#),
            "{args:?} {output:?}"
        );
    }
    // The command-line tool refuses `account create` before it reaches the engine, so the engine is asked directly.
    let create = owner(
        &folders.socket(),
        &post(
            "/owner/create_account",
            &format!("Bagang-Version: {VERSION}\r\n"),
        ),
    );
    assert!(
        create.body.contains(r#""code":"database_newer""#),
        "{create:?}"
    );
    let unknown = owner(
        &folders.socket(),
        &post("/owner/nothing", &format!("Bagang-Version: {VERSION}\r\n")),
    );
    assert!(
        unknown.body.contains(r#""code":"unknown_operation""#),
        "{unknown:?}"
    );
    let refused = agent_request(&server, &key);
    assert_eq!(refused.status, 503, "{refused:?}");
    assert!(
        refused.body.contains(r#""code":"database_newer""#),
        "{refused:?}"
    );

    let output = folders.run(&["restore", file.to_str().unwrap()]);
    assert!(output.status.success(), "{output:?}");
    assert!(status(&folders)["database_newer"].is_null());
    assert!(folders.run(&["key", "list"]).status.success());
    assert_eq!(agent_request(&server, &key).status, 404);
    assert_eq!(
        status(&folders)["backups"]["last_backup_at"],
        last_backup_at
    );
}

#[test]
fn a_restore_of_a_file_that_is_not_a_backup_changes_nothing() {
    let folders = Folders::new();
    let _server = Server::start(&folders);
    create_key(&folders, "kept", "full");
    let notes = folders.home.path().join("notes.txt");
    fs::write(&notes, "text").unwrap();
    let output = folders.run(&["restore", notes.to_str().unwrap()]);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(
        stdout(&output).contains(r#""code":"backup_invalid""#),
        "{output:?}"
    );
    let listed = folders.run(&["key", "list"]);
    assert!(stdout(&listed).contains(r#""total":1"#), "{listed:?}");
}

#[test]
fn a_backup_with_no_bank_connection_is_restored_under_stored_keys_with_no_lost_connection_notice() {
    let folders = Folders::new();
    fs::write(
        folders.data.join("plaid-keys.json"),
        r#"{"environment": "production", "client_id": "sentinel-client-id", "secret": "sentinel-secret"}"#,
    )
    .unwrap();
    set_mode(&folders.data.join("plaid-keys.json"), 0o600);
    let _server = Server::start(&folders);
    let file = backup(&folders);
    let output = folders.run(&["restore", file.to_str().unwrap()]);
    assert!(output.status.success(), "{output:?}");
    assert!(
        !stderr(&output).contains("provider connections"),
        "{output:?}"
    );
    assert!(!stdout(&output).contains("sentinel"), "{output:?}");
}

#[test]
fn an_unreadable_key_file_refuses_a_restore_and_a_key_made_after_the_backup_stays_active() {
    let folders = Folders::new();
    let server = Server::start(&folders);
    let file = backup(&folders);
    let later = create_key(&folders, "later", "full");
    fs::write(folders.data.join("plaid-keys.json"), "not keys").unwrap();
    let output = folders.run(&["restore", file.to_str().unwrap()]);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(
        stdout(&output).contains(r#""code":"internal""#),
        "{output:?}"
    );
    assert_eq!(
        agent_request(&server, &later).status,
        404,
        "the key made after the backup stays active"
    );
}

#[test]
fn the_yes_flag_restores_a_backup_that_loses_no_connection_and_asks_nothing() {
    let folders = Folders::new();
    let _server = Server::start(&folders);
    let file = backup(&folders);
    let output = folders.run(&["restore", "--yes", file.to_str().unwrap()]);
    assert!(output.status.success(), "{output:?}");
    let answer: serde_json::Value = serde_json::from_str(&stdout(&output)).unwrap();
    assert_eq!(answer["ok"], true, "{output:?}");
    assert!(!stderr(&output).contains("yes or no"), "{output:?}");
    assert!(
        !stderr(&output).contains("provider connections"),
        "{output:?}"
    );
}

#[test]
fn a_restore_warns_of_missing_plaid_keys_only_when_the_backup_holds_a_live_bank_connection() {
    for removed in [false, true] {
        let folders = Folders::new();
        let _server = Server::start(&folders);
        seed::bank(&folders, Some("Tartan Bank"), removed);
        let file = backup(&folders);
        let output = folders.run(&["restore", "--yes", file.to_str().unwrap()]);
        assert!(output.status.success(), "{output:?}");
        let answer: serde_json::Value = serde_json::from_str(&stdout(&output)).unwrap();
        let warning = &answer["data"]["bank_keys_warning"];
        assert_eq!(warning.is_null(), removed, "{output:?}");
        if !removed {
            assert_eq!(
                warning,
                "No Plaid keys are stored, so the bank connections of the restored database are not read. Store the keys with bagang bank keys."
            );
        }
    }
}

#[test]
fn a_restore_warns_of_missing_plaid_keys_by_the_restored_database_and_not_by_the_replaced_one() {
    let folders = Folders::new();
    let _server = Server::start(&folders);
    let without_bank = backup(&folders);
    seed::bank(&folders, Some("Tartan Bank"), false);
    let with_bank = backup(&folders);
    // Each restore replaces a database of the other kind.
    for (file, warns) in [(without_bank, false), (with_bank, true)] {
        let output = folders.run(&["restore", "--yes", file.to_str().unwrap()]);
        assert!(output.status.success(), "{output:?}");
        let answer: serde_json::Value = serde_json::from_str(&stdout(&output)).unwrap();
        assert_eq!(
            answer["data"]["bank_keys_warning"].is_string(),
            warns,
            "{output:?}"
        );
    }
}
