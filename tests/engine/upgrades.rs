//! Upgrades the stored database of every released version to the current schema (ADR-0026 decision 7, ADR-0017). Each stored database is copied to a temporary data folder, and the copy is upgraded.

use crate::common::{
    Folders, Server, create_key, newest_schema_version, point_at, set_mode, status, stdout,
};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::fs;
use std::path::{Path, PathBuf};

/// The stored databases, `tests/upgrades/v<version>.sqlite3`, one for each release.
fn stored_databases() -> Vec<PathBuf> {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/upgrades");
    let mut files: Vec<PathBuf> = fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "sqlite3"))
        .collect();
    files.sort();
    files
}

/// The schema version, which the engine keeps in SQLite's user version: bytes 60 to 63 of the database header, big-endian. Read after the engine has stopped, when the file holds every change.
fn user_version(database: &Path) -> u32 {
    let header = fs::read(database).unwrap();
    u32::from_be_bytes(header[60..64].try_into().unwrap())
}

/// A data folder with a copy of the stored database `original`, and the path of the copy.
fn copy_of(original: &Path) -> (Folders, PathBuf) {
    let folders = Folders::new();
    let copy = folders.data.join("bagang.db");
    fs::copy(original, &copy).unwrap();
    set_mode(&copy, 0o600);
    (folders, copy)
}

fn printed(output: &std::process::Output) -> Value {
    assert!(output.status.success(), "{output:?}");
    serde_json::from_str(&stdout(output)).unwrap()
}

/// Every stored database was made by its release from the test data that `tests/upgrades/README.md` lists. The engine starts on a copy, upgrades it, and keeps the keys and the journal.
#[test]
fn the_stored_database_of_every_release_upgrades_to_the_current_schema() {
    let stored = stored_databases();
    assert!(!stored.is_empty(), "no stored database in tests/upgrades");
    for original in stored {
        let (folders, copy) = copy_of(&original);

        let stored_version = user_version(&original);
        assert!(stored_version >= 1, "{}", original.display());
        let server = Server::start(&folders);
        point_at(&folders, &server);
        let engine = status(&folders);
        assert!(
            engine.as_object().unwrap().contains_key("database_newer")
                && engine["backups"]
                    .as_object()
                    .unwrap()
                    .contains_key("before_upgrade"),
            "{engine}"
        );
        assert_eq!(engine["database_newer"], Value::Null, "{engine}");
        // The engine backs up the database before it upgrades it, and only then.
        assert_eq!(
            engine["backups"]["before_upgrade"].is_null(),
            stored_version == newest_schema_version(),
            "{}: {engine}",
            original.display()
        );
        if stored_version < newest_schema_version() {
            // Named with both versions and the time, and checked before the upgrade ran.
            let backup = Path::new(
                engine["backups"]["before_upgrade"]["file"]
                    .as_str()
                    .unwrap(),
            );
            let name = backup.file_name().unwrap().to_str().unwrap();
            assert!(
                name.starts_with("bagang-before-upgrade-")
                    && name.ends_with(&format!(
                        "-v{stored_version}-to-v{}.db",
                        newest_schema_version()
                    )),
                "{name}"
            );
            assert_eq!(user_version(backup), stored_version, "{name}");
        }
        let keys = printed(&folders.run(&["key", "list"]));
        let names: Vec<(&str, &str, bool)> = keys["data"]["keys"]
            .as_array()
            .unwrap()
            .iter()
            .map(|key| {
                (
                    key["name"].as_str().unwrap(),
                    key["kind"].as_str().unwrap(),
                    key["removed_at"].is_null(),
                )
            })
            .collect();
        assert_eq!(
            names[..4],
            [
                ("sorter-agent", "sorter", true),
                ("reader-agent", "read_only", false),
                ("full-agent", "full", true),
                ("category-agent", "full", true),
            ],
            "{}",
            original.display()
        );

        let key = create_key(&folders, "after-upgrade", "read-only");
        let history = printed(
            &folders
                .command(&["history"])
                .env("BAGANG_API_KEY", &key)
                .output()
                .unwrap(),
        );
        // The test data wrote 7 journal entries, oldest first: 4 keys created, 2 category requests, and the removal of key 2. The key made above wrote one more.
        let entries = history["data"]["entries"].as_array().unwrap();
        let oldest: Vec<&Value> = entries.iter().rev().take(7).map(|e| &e["record"]).collect();
        assert_eq!(
            oldest,
            [
                &serde_json::json!({"key": 1}),
                &serde_json::json!({"key": 2}),
                &serde_json::json!({"key": 3}),
                &serde_json::json!({"key": 4}),
                &serde_json::json!({"category_request": 1}),
                &serde_json::json!({"category_request": 2}),
                &serde_json::json!({"key": 2}),
            ],
            "{}: {history}",
            original.display()
        );
        let text = history.to_string();
        for name in ["Coffee shops", "Side gigs"] {
            assert!(text.contains(name), "{}: {text}", original.display());
        }

        // The starter set of categories is there after the upgrade, covering all three kinds.
        let listed = printed(
            &folders
                .command(&["category", "list"])
                .env("BAGANG_API_KEY", &key)
                .output()
                .unwrap(),
        );
        let kinds: std::collections::BTreeSet<&str> = listed["data"]["categories"]
            .as_array()
            .unwrap()
            .iter()
            .map(|category| category["kind"].as_str().unwrap())
            .collect();
        assert_eq!(
            kinds.into_iter().collect::<Vec<_>>(),
            ["income", "spending", "transfer"],
            "{}: {listed}",
            original.display()
        );

        assert!(server.stop().success());
        assert_eq!(
            user_version(&copy),
            newest_schema_version(),
            "{}",
            original.display()
        );
    }
}

/// One line of text for every object in the list `rows`: its fields `names`, separated by spaces.
fn lines(rows: &Value, names: &str) -> Vec<String> {
    let text = |value: &Value| {
        value
            .as_str()
            .map_or_else(|| value.to_string(), str::to_owned)
    };
    let line = |row: &Value| {
        let fields: Vec<String> = names.split(' ').map(|name| text(&row[name])).collect();
        fields.join(" ")
    };
    rows.as_array().unwrap().iter().map(line).collect()
}

/// The totals of December 2026, the month of all the bank data.
fn december(overview: &Value) -> Value {
    json!({
        "spending": lines(&overview["spending"], "name total"),
        "income": overview["income"],
        "transfers": overview["transfers"],
        "pending": overview["pending"],
        "uncategorized": overview["uncategorized"],
        "refused": lines(&overview["refused"], "connection reason count"),
    })
}

/// Every `table.column` of the database `before` whose values are not the same in `after`, row by row. A column that only `after` has is ignored, so a later upgrade step can add one.
fn changed_columns(before: &Path, after: &Path) -> Vec<String> {
    let [before, after] = [before, after].map(|path| Connection::open(path).unwrap());
    let read = |database: &Connection, sql: &str| -> Vec<String> {
        let mut query = database.prepare(sql).unwrap();
        let rows = query.query_map([], |row| row.get(0)).unwrap();
        rows.collect::<Result<_, _>>().unwrap()
    };
    // Two kinds of table hold no bank data and change while the engine runs: it records each run of a job in `scheduled_jobs`, and SQLite keeps its own records in the `sqlite_*` tables.
    let mut columns = read(
        &before,
        "SELECT tables.name || '.' || columns.name
         FROM sqlite_schema AS tables, pragma_table_info(tables.name) AS columns
         WHERE tables.type = 'table' AND tables.name <> 'scheduled_jobs' AND tables.name NOT GLOB 'sqlite_*'",
    );
    assert!(!columns.is_empty(), "no table to compare");
    columns.retain(|column| {
        let (table, _) = column.split_once('.').unwrap();
        let values = format!("SELECT quote({column}) FROM {table} ORDER BY rowid");
        read(&before, &values) != read(&after, &values)
    });
    columns
}

/// `v0.0.3.sqlite3` is the first stored database with a bank connection. Its test data is in `stored_database.rs`. An upgrade loses, doubles, or changes none of it, the totals stay equal to the cent, and what an agent did can still be undone.
#[test]
fn the_bank_data_of_v0_0_3_is_the_same_after_an_upgrade() {
    let stored = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/upgrades/v0.0.3.sqlite3");
    let (folders, copy) = copy_of(&stored);
    let server = Server::start(&folders);
    point_at(&folders, &server);

    // Read before the test writes anything. The stored file is compared through a copy, because SQLite can write files next to a database that it opens.
    let (_untouched, original) = copy_of(&stored);
    assert_eq!(changed_columns(&original, &copy), [""; 0]);

    let key = create_key(&folders, "after-upgrade", "full");
    let run = |args: &[&str]| {
        let mut command = folders.command(args);
        printed(&command.env("BAGANG_API_KEY", &key).output().unwrap())["data"].take()
    };
    let month = ["overview", "--from", "2026-12-01", "--to", "2026-12-31"];

    let accounts = printed(&folders.run(&["sync-status", "--owner"]))["data"]["accounts"].take();
    assert_eq!(
        lines(&accounts, "id name institution last_four closed"),
        [
            "1 Checking Placeholder Bank 0000 false",
            "2 Credit Card Placeholder Bank null false",
        ]
    );
    for account in accounts.as_array().unwrap() {
        let connection = json!([account["connection"]]);
        let live = "id error initial_import_running needs_repair removed_at";
        assert_eq!(lines(&connection, live), ["1 null false false null"]);
    }

    // Each posted purchase counts once, the two equal ones too, and the pending one stays pending.
    assert_eq!(
        lines(
            &run(&["find"])["transactions"],
            "id account amount posted_date state category counted bank_text",
        ),
        [
            "4 1 1200 2026-12-05 pending null false PARKING GARAGE",
            "6 2 -1000 2026-12-04 posted null true BOOK STORE 22",
            "5 2 3199 2026-12-03 posted null true BOOK STORE 22",
            "3 1 475 2026-12-02 posted null true COFFEE SHOP",
            "2 1 475 2026-12-02 posted null true COFFEE SHOP",
            "1 1 7210 2026-12-01 posted 1 true GROCERY STORE 1700",
        ]
    );
    let mut totals = json!({
        "spending": ["Groceries 7210"],
        "income": 0,
        "transfers": {"total": 0, "count": 0},
        "pending": {"total": 1200, "count": 1},
        "uncategorized": {"total": 3149, "count": 4},
        "refused": ["1 more_than_two_decimals 1"],
    });
    assert_eq!(december(&run(&month)), totals);

    // The category that the sorter key set still names its batch, and the undo of that batch takes it back.
    let explained = run(&["category", "explain", "1"]);
    assert_eq!(explained["category"]["name"], "Groceries", "{explained}");
    let change = &explained["set_by"]["change"];
    assert_eq!(change["batch"], 10, "{explained}");
    assert_eq!(change["agent"], "sorter-agent", "{explained}");
    let undone = run(&["undo", "10"]);
    assert_eq!(undone["restored"], 1, "{undone}");
    assert_eq!(undone["left"], json!([]), "{undone}");
    totals["spending"] = json!([]);
    totals["uncategorized"] = json!({"total": 10359, "count": 5});
    assert_eq!(december(&run(&month)), totals);

    assert!(server.stop().success());
}
