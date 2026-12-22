//! Runs `bagang import` against `bagang serve`: the owner command that excludes a file import the data folder already holds (ADR-0024), and what the owner does with the transactions of one.

use crate::common::{Folders, Server, create_key, point_at, stdout};
use crate::seed;
use serde_json::Value;

/// The answer printed by a `bagang` command.
fn printed(output: &std::process::Output) -> Value {
    serde_json::from_str(&stdout(output)).unwrap()
}

/// A coffee and a paycheck.
const TWO_ROWS: [seed::Row; 2] = [
    ("2026-12-01", 1234, "COFFEE SHOP"),
    ("2026-12-02", -250_000, "PAYROLL"),
];

#[test]
fn the_owner_excludes_an_import_once_and_an_unknown_import_is_refused() {
    let folders = Folders::new();
    let _server = Server::start(&folders);
    let account = seed::account(&folders, "Checking");
    let import = seed::import(&folders, &account, &TWO_ROWS, &[]);

    let excluded = folders.run(&["import", "exclude", &import]);
    assert!(excluded.status.success(), "{excluded:?}");
    assert_eq!(printed(&excluded)["data"]["excluded"], true);
    let again = folders.run(&["import", "exclude", &import]);
    assert_eq!(printed(&again)["data"]["excluded"], false);
    let unknown = folders.run(&["import", "exclude", "99"]);
    assert_eq!(unknown.status.code(), Some(1), "{unknown:?}");
    assert_eq!(printed(&unknown)["error"]["code"], "import_not_found");
}

/// The arguments of `bagang import csv` with the whole layout of a file.
const CSV_ARGS: [&str; 17] = [
    "import",
    "csv",
    "april.csv",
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
];

#[test]
fn a_csv_import_that_leaves_out_part_of_the_layout_is_a_usage_error() {
    let folders = Folders::new();
    let full = CSV_ARGS.to_vec();
    let without = |flag: &str| -> Vec<&str> {
        let at = full.iter().position(|arg| *arg == flag).unwrap();
        let mut args = full.clone();
        args.drain(at..at + 2);
        args
    };
    for flag in [
        "--currency",
        "--date-column",
        "--date-format",
        "--description-column",
        "--debit-column",
        "--credit-column",
    ] {
        let output = folders.run(&without(flag));
        assert_eq!(output.status.code(), Some(2), "{flag}: {output:?}");
    }
    let mut both = full.clone();
    both.extend(["--amount-column", "Amount", "--sign", "positive-left"]);
    assert_eq!(folders.run(&both).status.code(), Some(2));
    let mut no_sign = without("--debit-column");
    no_sign.retain(|arg| *arg != "--credit-column" && *arg != "Credit");
    no_sign.extend(["--amount-column", "Amount"]);
    assert_eq!(folders.run(&no_sign).status.code(), Some(2));
    let mut two_digit_year = full;
    two_digit_year[10] = "MM/DD/YY";
    assert_eq!(folders.run(&two_digit_year).status.code(), Some(2));
}

#[test]
fn the_owner_marks_a_copy_from_a_second_file_as_a_duplicate_and_undoes_the_mark() {
    let folders = Folders::new();
    let server = Server::start(&folders);
    point_at(&folders, &server);
    let account = seed::account(&folders, "Checking");
    let run = |args: &[&str]| folders.run(args);
    seed::import(&folders, &account, &TWO_ROWS, &[]);
    // The same coffee, posted two days later by the second file: the engine does not match it.
    seed::import(
        &folders,
        &account,
        &[("2026-12-03", 1234, "COFFEE SHOP")],
        &[],
    );
    let key = create_key(&folders, "reader", "read-only");
    let uncategorized = || {
        let output = folders
            .command(&["overview", "--from", "2026-12-01", "--to", "2026-12-31"])
            .env("BAGANG_API_KEY", &key)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        printed(&output)["data"]["uncategorized"]["count"].clone()
    };
    assert_eq!(uncategorized(), 3);

    let marked = run(&["duplicate", "3", "--of", "1"]);
    assert!(marked.status.success(), "{marked:?}");
    assert_eq!(printed(&marked)["data"]["marked"], true);
    assert_eq!(uncategorized(), 2);
    let again = run(&["duplicate", "3", "--of", "1"]);
    assert_eq!(printed(&again)["data"]["marked"], false);
    let itself = run(&["duplicate", "1", "--of", "1"]);
    assert_eq!(itself.status.code(), Some(1), "{itself:?}");
    assert_eq!(printed(&itself)["error"]["code"], "duplicate_of_itself");
    let unnamed = run(&["duplicate", "3"]);
    assert_eq!(unnamed.status.code(), Some(2), "{unnamed:?}");

    let history = folders
        .command(&["history"])
        .env("BAGANG_API_KEY", &key)
        .output()
        .unwrap();
    let history = printed(&history);
    let batch = history["data"]["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["operation"] == "mark_duplicate")
        .unwrap()["batch"]
        .to_string();
    let undone = run(&["undo", &batch, "--owner"]);
    assert!(undone.status.success(), "{undone:?}");
    assert_eq!(printed(&undone)["data"]["restored"], 1);
    assert_eq!(uncategorized(), 3);
}

#[test]
fn the_owner_separates_a_marked_copy_from_the_transaction_its_mark_kept_and_undoes_the_separation()
{
    let folders = Folders::new();
    let server = Server::start(&folders);
    point_at(&folders, &server);
    let account = seed::account(&folders, "Checking");
    let run = |args: &[&str]| folders.run(args);
    seed::import(&folders, &account, &TWO_ROWS, &[]);
    // A second coffee of the same amount, posted two days later by the second file: the engine does not match it.
    seed::import(
        &folders,
        &account,
        &[("2026-12-03", 1234, "COFFEE SHOP")],
        &[],
    );
    let key = create_key(&folders, "reader", "read-only");
    let uncategorized = || {
        let output = folders
            .command(&["overview", "--from", "2026-12-01", "--to", "2026-12-31"])
            .env("BAGANG_API_KEY", &key)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        printed(&output)["data"]["uncategorized"]["count"].clone()
    };
    let marked = run(&["duplicate", "3", "--of", "1"]);
    assert!(marked.status.success(), "{marked:?}");
    assert_eq!(uncategorized(), 2);

    // No bank link moved after the mark, so the separation names the transaction the mark kept.
    let separated = run(&["separate", "3", "--from", "1"]);
    assert!(separated.status.success(), "{separated:?}");
    let answer = printed(&separated);
    assert_eq!(answer["data"]["separated"], true, "{answer}");
    let batch = answer["data"]["batch"].to_string();
    assert!(answer["data"]["batch"].is_u64(), "{answer}");
    assert_eq!(uncategorized(), 3);
    let again = printed(&run(&["separate", "3", "--from", "1"]));
    assert_eq!(again["data"]["separated"], false, "{again}");
    assert!(again["data"]["batch"].is_null(), "{again}");

    // The transaction the mark kept is counted, so the undo marks the copy again.
    let undone = run(&["undo", &batch, "--owner"]);
    assert!(undone.status.success(), "{undone:?}");
    assert_eq!(printed(&undone)["data"]["restored"], 1);
    assert_eq!(uncategorized(), 2);
}

/// A month of a checking account: a coffee, a paycheck, a card payment, a grocery purchase, and a grocery refund.
const DECEMBER: [seed::Row; 5] = [
    ("2026-12-01", 450, "COFFEE SHOP"),
    ("2026-12-02", -250_000, "PAYROLL"),
    ("2026-12-03", 30_000, "CARD PAYMENT"),
    ("2026-12-04", 8520, "GROCER"),
    ("2026-12-05", -1000, "GROCER REFUND"),
];

#[test]
fn the_overview_drops_what_only_an_excluded_import_supplied_and_the_owner_s_undo_brings_it_back() {
    let folders = Folders::new();
    let server = Server::start(&folders);
    point_at(&folders, &server);
    let account = seed::account(&folders, "Checking");
    let run = |args: &[&str]| folders.run(args);
    let import = seed::import(&folders, &account, &DECEMBER, &[]);
    // A second file reports the grocery purchase again: it is linked, and stays counted while this file is live.
    seed::import(&folders, &account, &[], &[4]);

    let full = create_key(&folders, "claude", "full");
    let reader = create_key(&folders, "reader", "read-only");
    // Dining out, Paycheck, Credit card payment, and Groceries, by the identifiers the starter set gives them.
    for (transactions, category) in [
        (&["1"][..], "2"),
        (&["2"], "17"),
        (&["3"], "20"),
        (&["4", "5"], "1"),
    ] {
        let mut args = vec!["classify"];
        args.extend(transactions);
        args.extend(["--category", category, "--only-this"]);
        let classified = folders
            .command(&args)
            .env("BAGANG_API_KEY", &full)
            .output()
            .unwrap();
        assert!(classified.status.success(), "{classified:?}");
    }
    let overview = || {
        let output = folders
            .command(&["overview", "--from", "2026-12-01", "--to", "2026-12-31"])
            .env("BAGANG_API_KEY", &reader)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        printed(&output)["data"].clone()
    };
    let before = overview();
    assert_eq!(
        before,
        serde_json::json!({
            "spending": [
                {"category": 1, "name": "Groceries", "total": 7520},
                {"category": 2, "name": "Dining out", "total": 450},
            ],
            "cursor": null,
            "total": 2,
            "income": -250000,
            "transfers": {"total": 30000, "count": 1},
            "pending": {"total": 0, "count": 0},
            "uncategorized": {"total": 0, "count": 0},
        })
    );

    let excluded = run(&["import", "exclude", &import]);
    assert!(excluded.status.success(), "{excluded:?}");
    assert_eq!(printed(&excluded)["data"]["excluded"], true);
    // The grocery purchase stays, through the second file; the refund, the coffee, the paycheck, and the card payment go.
    assert_eq!(
        overview(),
        serde_json::json!({
            "spending": [{"category": 1, "name": "Groceries", "total": 8520}],
            "cursor": null,
            "total": 1,
            "income": 0,
            "transfers": {"total": 0, "count": 0},
            "pending": {"total": 0, "count": 0},
            "uncategorized": {"total": 0, "count": 0},
        })
    );

    let history = folders
        .command(&["history"])
        .env("BAGANG_API_KEY", &reader)
        .output()
        .unwrap();
    let history = printed(&history);
    let batch = history["data"]["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["operation"] == "exclude_import")
        .unwrap()["batch"]
        .to_string();
    let undone = run(&["undo", &batch, "--owner"]);
    assert!(undone.status.success(), "{undone:?}");
    assert_eq!(overview(), before);
}
