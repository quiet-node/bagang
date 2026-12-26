//! Runs `bagang import` against `bagang serve`: the owner command that excludes a file import the data folder already holds (ADR-0024), and what the overview shows after an exclusion and after its undo.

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
fn the_owner_excludes_an_import_the_folder_already_held_once_and_an_unknown_import_is_refused() {
    let folders = Folders::new();
    let server = Server::start(&folders);
    let account = seed::account(&folders, "Checking");
    let import = seed::import(&folders, &account, &TWO_ROWS, &[]);
    assert_eq!(server.stop().code(), Some(0));
    let server = Server::start(&folders);
    point_at(&folders, &server);
    let key = create_key(&folders, "reader", "read-only");
    let uncategorized = || {
        let output = folders
            .command(&["overview", "--from", "2026-12-01", "--to", "2026-12-31"])
            .env("BAGANG_API_KEY", &key)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        printed(&output)["data"]["uncategorized"].clone()
    };
    assert_eq!(
        uncategorized(),
        serde_json::json!({"total": -248_766, "count": 2})
    );

    let excluded = folders.run(&["import", "exclude", &import]);
    assert!(excluded.status.success(), "{excluded:?}");
    assert_eq!(printed(&excluded)["data"]["excluded"], true);
    assert_eq!(uncategorized(), serde_json::json!({"total": 0, "count": 0}));
    let again = folders.run(&["import", "exclude", &import]);
    assert_eq!(printed(&again)["data"]["excluded"], false);
    let unknown = folders.run(&["import", "exclude", "99"]);
    assert_eq!(unknown.status.code(), Some(1), "{unknown:?}");
    assert_eq!(printed(&unknown)["error"]["code"], "import_not_found");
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
            "still_loading": [],
            "not_updating": [],
            "refused": [],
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
            "still_loading": [],
            "not_updating": [],
            "refused": [],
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
