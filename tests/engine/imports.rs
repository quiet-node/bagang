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
