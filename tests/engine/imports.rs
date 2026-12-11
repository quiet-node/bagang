//! Runs `bagang import` against `bagang serve`: the owner commands that import a bank file into an account over the owner socket (ADR-0024).

use crate::common::{Folders, Server, stdout};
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
