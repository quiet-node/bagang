//! The commands that version one switches off, the two file imports and the account made by hand, because every account and transaction comes from Plaid. The command-line tool refuses each one without asking an engine, and the engine refuses its operation when a request reaches the owner socket of `bagang serve`.

use crate::common::{Folders, Server, VERSION, owner, stdout};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Checks that `answer` is the refusal.
fn refusal(answer: &str) {
    let answer: Value = serde_json::from_str(answer).unwrap();
    assert_eq!(answer["error"]["code"], "plaid_only", "{answer}");
    assert_eq!(
        answer["error"]["message"],
        "this version takes accounts and transactions only from Plaid; nothing was stored"
    );
    let hint = answer["error"]["hint"].as_str().unwrap();
    assert!(hint.contains("bagang bank connect"), "{hint}");
}

/// Runs `bagang` with `command` and then `rest`, and checks that it prints the refusal.
fn refused(folders: &Folders, command: &[&str], rest: &[&OsStr]) {
    let output = folders.command(command).args(rest).output().unwrap();
    assert_eq!(output.status.code(), Some(1), "{rest:?} {output:?}");
    refusal(&stdout(&output));
}

/// Sends the owner command `operation` with `request` straight to the engine's owner socket, past the command-line tool, and checks that the engine refuses it and that no table it would write to gained a row.
fn refused_by_the_engine(folders: &Folders, operation: &str, request: &Value) {
    let before = rows(folders);
    let body = request.to_string();
    let response = owner(
        &folders.socket(),
        &format!(
            "POST /owner/{operation} HTTP/1.1\r\nBagang-Version: {VERSION}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        ),
    );
    assert_eq!(response.status, 403, "{request} {response:?}");
    refusal(&response.body);
    assert_eq!(rows(folders), before, "{request}");
}

/// How many batches, journal entries, accounts, file imports, transactions, and links of a transaction to its source the data folder holds.
fn rows(folders: &Folders) -> [i64; 6] {
    let conn = Connection::open(folders.data.join("bagang.db")).unwrap();
    [
        "SELECT count(*) FROM batches",
        "SELECT count(*) FROM journal_entries",
        "SELECT count(*) FROM accounts",
        "SELECT count(*) FROM file_imports",
        "SELECT count(*) FROM transactions",
        "SELECT count(*) FROM transaction_links",
    ]
    .map(|count| conn.query_row(count, [], |row| row.get(0)).unwrap())
}

/// The paths an import is tried with: a file that exists, a missing one, a device, and a named pipe that nothing writes to, so opening it would never return.
fn paths(folder: &Path) -> [PathBuf; 4] {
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
}

#[test]
fn the_engine_refuses_an_ofx_import_before_it_opens_the_file() {
    let folders = Folders::new();
    let _server = Server::start(&folders);
    let work = tempfile::tempdir().unwrap();
    for file in paths(work.path()) {
        refused_by_the_engine(&folders, "import_ofx", &json!({"file": file, "account": 1}));
    }
}

#[test]
fn the_engine_refuses_a_csv_import_before_it_opens_the_file() {
    let folders = Folders::new();
    let _server = Server::start(&folders);
    let work = tempfile::tempdir().unwrap();
    for file in paths(work.path()) {
        let request = json!({
            "file": file,
            "account": 1,
            "layout": {
                "currency": "USD",
                "date_column": "Date",
                "date_format": "MM/DD/YYYY",
                "description_column": "Description",
                "amount": {"debit_credit": {"debit": "Debit", "credit": "Credit"}},
            },
        });
        refused_by_the_engine(&folders, "import_csv", &request);
    }
}

#[test]
fn the_engine_refuses_an_account_made_by_hand() {
    let folders = Folders::new();
    let _server = Server::start(&folders);
    for name in ["Checking", ""] {
        refused_by_the_engine(&folders, "create_account", &json!({"name": name}));
    }
}

#[test]
fn a_switched_off_command_is_refused_whatever_arguments_it_is_given() {
    let folders = Folders::new();
    for command in [["import", "ofx"], ["import", "csv"], ["account", "create"]] {
        for rest in [
            &[][..],
            &[OsStr::new("april")],
            &[
                OsStr::from_bytes(b"april\xff"),
                OsStr::new("--account"),
                OsStr::new("1"),
            ],
            &[
                OsStr::new("april"),
                OsStr::new("--account"),
                OsStr::new("mine"),
            ],
        ] {
            refused(&folders, &command, rest);
        }
    }
}

#[test]
fn the_help_of_a_working_command_offers_no_import_and_no_account_made_by_hand() {
    let folders = Folders::new();
    for command in [
        &["account"][..],
        &["account", "close"],
        &["import"],
        &["import", "exclude"],
    ] {
        let output = folders.command(command).arg("--help").output().unwrap();
        assert!(output.status.success(), "{output:?}");
        let help = stdout(&output).to_lowercase();
        for offer in ["create", "import a ", "imported again", "accepts no import"] {
            assert!(!help.contains(offer), "{offer}: {help}");
        }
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
