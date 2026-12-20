//! Runs `bagang import` against `bagang serve`: the owner commands that import a bank file into an account over the owner socket (ADR-0024).

use crate::common::{Folders, Server, create_key, point_at, stdout};
use serde_json::Value;

/// The answer printed by a `bagang` command.
fn printed(output: &std::process::Output) -> Value {
    serde_json::from_str(&stdout(output)).unwrap()
}

/// An OFX 1 file with two transactions in US dollars.
const MARCH: &str = "OFXHEADER:100\nDATA:OFXSGML\nVERSION:102\n\n<OFX>\n<BANKMSGSRSV1>\n<STMTTRNRS>\n<STMTRS>\n<CURDEF>USD\n<BANKTRANLIST>\n<STMTTRN>\n<TRNTYPE>DEBIT\n<DTPOSTED>20261201\n<TRNAMT>-12.34\n<FITID>F-1\n<NAME>COFFEE SHOP\n</STMTTRN>\n<STMTTRN>\n<TRNTYPE>CREDIT\n<DTPOSTED>20261202\n<TRNAMT>2500.00\n<FITID>F-2\n<NAME>PAYROLL\n</STMTTRN>\n</BANKTRANLIST>\n</STMTRS>\n</STMTTRNRS>\n</BANKMSGSRSV1>\n</OFX>\n";

#[test]
fn the_owner_imports_an_ofx_file_by_a_relative_path_into_an_open_account() {
    let folders = Folders::new();
    let _server = Server::start(&folders);
    let created = printed(&folders.run(&["account", "create", "Checking"]));
    let id = created["data"]["id"].to_string();
    let work = tempfile::tempdir().unwrap();
    std::fs::write(work.path().join("march.qfx"), MARCH).unwrap();

    let imported = folders
        .command(&["import", "ofx", "march.qfx", "--account", &id])
        .current_dir(work.path())
        .output()
        .unwrap();
    assert!(imported.status.success(), "{imported:?}");
    let report = printed(&imported);
    assert_eq!(report["data"]["added"], 2, "{report}");
    assert_eq!(report["data"]["skipped"], 0, "{report}");
    assert_eq!(report["data"]["import"], 1, "{report}");

    let overlapping = folders
        .command(&["import", "ofx", "march.qfx", "--account", &id])
        .current_dir(work.path())
        .output()
        .unwrap();
    assert!(overlapping.status.success(), "{overlapping:?}");
    let report = printed(&overlapping);
    assert_eq!(report["data"]["added"], 0, "{report}");
    assert_eq!(report["data"]["linked"], 2, "{report}");
    assert_eq!(report["data"]["import"], 2, "{report}");

    let missing = folders
        .command(&["import", "ofx", "april.ofx", "--account", &id])
        .current_dir(work.path())
        .output()
        .unwrap();
    assert_eq!(missing.status.code(), Some(1), "{missing:?}");
    assert_eq!(printed(&missing)["error"]["code"], "file_unreadable");

    folders.run(&["account", "close", &id]);
    let closed = folders
        .command(&["import", "ofx", "march.qfx", "--account", &id])
        .current_dir(work.path())
        .output()
        .unwrap();
    assert_eq!(closed.status.code(), Some(1), "{closed:?}");
    assert_eq!(printed(&closed)["error"]["code"], "account_closed");
}

#[test]
fn an_import_without_an_account_is_a_usage_error() {
    let folders = Folders::new();
    let output = folders.run(&["import", "ofx", "march.ofx"]);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
}

/// A CSV file with a debit and a credit column.
const APRIL: &str =
    "Date,Description,Debit,Credit\n12/1/2026,COFFEE SHOP,12.34,\n12/02/2026,PAYROLL,,2500.00\n";

/// The arguments of `bagang import csv` for `APRIL` into `account`, with `currency`.
fn csv_args<'a>(account: &'a str, currency: &'a str) -> Vec<&'a str> {
    vec![
        "import",
        "csv",
        "april.csv",
        "--account",
        account,
        "--currency",
        currency,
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
    ]
}

#[test]
fn the_owner_imports_a_csv_file_excludes_it_and_imports_it_again_into_the_right_account() {
    let folders = Folders::new();
    let _server = Server::start(&folders);
    let wrong = printed(&folders.run(&["account", "create", "Checking"]))["data"]["id"].to_string();
    let right = printed(&folders.run(&["account", "create", "Savings"]))["data"]["id"].to_string();
    let work = tempfile::tempdir().unwrap();
    std::fs::write(work.path().join("april.csv"), APRIL).unwrap();
    let run = |args: &[&str]| {
        folders
            .command(args)
            .current_dir(work.path())
            .output()
            .unwrap()
    };

    let euro = run(&csv_args(&wrong, "EUR"));
    assert_eq!(euro.status.code(), Some(1), "{euro:?}");
    assert_eq!(printed(&euro)["error"]["code"], "currency_not_usd");

    let imported = run(&csv_args(&wrong, "USD"));
    assert!(imported.status.success(), "{imported:?}");
    let report = printed(&imported);
    assert_eq!(report["data"]["added"], 2, "{report}");
    let import = report["data"]["import"].to_string();

    let excluded = run(&["import", "exclude", &import]);
    assert!(excluded.status.success(), "{excluded:?}");
    assert_eq!(printed(&excluded)["data"]["excluded"], true);
    let again = run(&["import", "exclude", &import]);
    assert_eq!(printed(&again)["data"]["excluded"], false);
    let unknown = run(&["import", "exclude", "99"]);
    assert_eq!(unknown.status.code(), Some(1), "{unknown:?}");
    assert_eq!(printed(&unknown)["error"]["code"], "import_not_found");

    let moved = run(&csv_args(&right, "USD"));
    assert!(moved.status.success(), "{moved:?}");
    assert_ne!(printed(&moved)["data"]["import"].to_string(), import);
}

#[test]
fn a_csv_import_that_leaves_out_part_of_the_layout_is_a_usage_error() {
    let folders = Folders::new();
    let full = csv_args("1", "USD");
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
    let account =
        printed(&folders.run(&["account", "create", "Checking"]))["data"]["id"].to_string();
    let work = tempfile::tempdir().unwrap();
    std::fs::write(work.path().join("april.csv"), APRIL).unwrap();
    let run = |args: &[&str]| {
        folders
            .command(args)
            .current_dir(work.path())
            .output()
            .unwrap()
    };
    assert!(run(&csv_args(&account, "USD")).status.success());
    // The same coffee, posted two days later by the second file: the engine does not match it.
    std::fs::write(
        work.path().join("april.csv"),
        "Date,Description,Debit,Credit\n12/3/2026,COFFEE SHOP,12.34,\n",
    )
    .unwrap();
    let second = printed(&run(&csv_args(&account, "USD")));
    assert_eq!(second["data"]["added"], 1, "{second}");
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
    let account =
        printed(&folders.run(&["account", "create", "Checking"]))["data"]["id"].to_string();
    let work = tempfile::tempdir().unwrap();
    std::fs::write(work.path().join("april.csv"), APRIL).unwrap();
    let run = |args: &[&str]| {
        folders
            .command(args)
            .current_dir(work.path())
            .output()
            .unwrap()
    };
    assert!(run(&csv_args(&account, "USD")).status.success());
    // A second coffee of the same amount, posted two days later by the second file: the engine does not match it.
    std::fs::write(
        work.path().join("april.csv"),
        "Date,Description,Debit,Credit\n12/3/2026,COFFEE SHOP,12.34,\n",
    )
    .unwrap();
    assert!(run(&csv_args(&account, "USD")).status.success());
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
const DECEMBER: &str = "Date,Description,Debit,Credit\n12/1/2026,COFFEE SHOP,4.50,\n12/2/2026,PAYROLL,,2500.00\n12/3/2026,CARD PAYMENT,300.00,\n12/4/2026,GROCER,85.20,\n12/5/2026,GROCER REFUND,,10.00\n";

#[test]
fn the_overview_drops_what_only_an_excluded_import_supplied_and_the_owner_s_undo_brings_it_back() {
    let folders = Folders::new();
    let server = Server::start(&folders);
    point_at(&folders, &server);
    let account =
        printed(&folders.run(&["account", "create", "Checking"]))["data"]["id"].to_string();
    let work = tempfile::tempdir().unwrap();
    let run = |args: &[&str]| {
        folders
            .command(args)
            .current_dir(work.path())
            .output()
            .unwrap()
    };
    std::fs::write(work.path().join("april.csv"), DECEMBER).unwrap();
    let first = printed(&run(&csv_args(&account, "USD")));
    assert_eq!(first["data"]["added"], 5, "{first}");
    let import = first["data"]["import"].to_string();
    // A second file reports the grocery purchase again: it is linked, and stays counted while this file is live.
    std::fs::write(
        work.path().join("april.csv"),
        "Date,Description,Debit,Credit\n12/4/2026,GROCER,85.20,\n",
    )
    .unwrap();
    let second = printed(&run(&csv_args(&account, "USD")));
    assert_eq!(second["data"]["added"], 0, "{second}");
    assert_eq!(second["data"]["linked"], 1, "{second}");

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
