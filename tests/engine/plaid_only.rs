//! Runs the commands that version one switches off against `bagang serve`: the two file imports and the account made by hand. Each is refused, because every account and transaction comes from Plaid.

use crate::common::{Folders, Server, stdout};
use serde_json::Value;
use std::process::{Command, Output};

/// Checks that `output` is the refusal, and that the engine still holds no account.
fn refused(folders: &Folders, output: &Output) {
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let answer: Value = serde_json::from_str(&stdout(output)).unwrap();
    assert_eq!(answer["error"]["code"], "plaid_only", "{answer}");
    assert_eq!(
        answer["error"]["message"],
        "this version takes accounts and transactions only from Plaid; nothing was stored"
    );
    let hint = answer["error"]["hint"].as_str().unwrap();
    assert!(hint.contains("bagang bank connect"), "{hint}");

    let listed: Value = serde_json::from_str(&stdout(&folders.run(&["account", "list"]))).unwrap();
    assert_eq!(listed["data"]["total"], 0, "{listed}");
}

/// The paths an import is tried with: a file that exists, a missing one, a device, and a named pipe that nothing writes to, so opening it would never return.
fn paths(folder: &std::path::Path) -> Vec<String> {
    let file = folder.join("statement");
    std::fs::write(&file, "not a bank file").unwrap();
    let pipe = folder.join("pipe");
    assert!(
        Command::new("mkfifo")
            .arg(&pipe)
            .status()
            .unwrap()
            .success()
    );
    [file, folder.join("missing"), "/dev/null".into(), pipe]
        .iter()
        .map(|path| path.to_str().unwrap().to_owned())
        .collect()
}

#[test]
fn an_ofx_import_is_refused_before_its_file_is_opened() {
    let folders = Folders::new();
    let _server = Server::start(&folders);
    let work = tempfile::tempdir().unwrap();
    for path in paths(work.path()) {
        refused(
            &folders,
            &folders.run(&["import", "ofx", &path, "--account", "1"]),
        );
    }
    refused(&folders, &folders.run(&["import", "ofx", "statement.ofx"]));
}

#[test]
fn a_csv_import_is_refused_before_its_file_is_opened() {
    let folders = Folders::new();
    let _server = Server::start(&folders);
    let work = tempfile::tempdir().unwrap();
    for path in paths(work.path()) {
        let output = folders.run(&[
            "import",
            "csv",
            &path,
            "--account",
            "1",
            "--currency",
            "USD",
            "--date-column",
            "Date",
            "--date-format",
            "MM/DD/YYYY",
            "--description-column",
            "Description",
            "--debit-column",
            "Debit",
            "--credit-column",
            "Credit",
        ]);
        refused(&folders, &output);
    }
}

#[test]
fn an_account_made_by_hand_is_refused() {
    let folders = Folders::new();
    let _server = Server::start(&folders);
    for name in ["Checking", ""] {
        refused(&folders, &folders.run(&["account", "create", name]));
    }
}

#[test]
fn the_help_lists_no_switched_off_command() {
    let folders = Folders::new();
    let listed = |group: &str| -> Vec<String> {
        let output = folders.run(&["help", group]);
        assert!(output.status.success(), "{output:?}");
        stdout(&output)
            .lines()
            .filter_map(|line| line.strip_prefix("  "))
            .filter_map(|line| line.split_whitespace().next().map(str::to_owned))
            .collect()
    };
    let import = listed("import");
    assert!(import.contains(&"exclude".to_owned()), "{import:?}");
    for hidden in ["ofx", "csv"] {
        assert!(!import.contains(&hidden.to_owned()), "{import:?}");
    }
    let account = listed("account");
    for shown in ["list", "close"] {
        assert!(account.contains(&shown.to_owned()), "{account:?}");
    }
    assert!(!account.contains(&"create".to_owned()), "{account:?}");
}
