//! Upgrades the stored database of every released version to the current schema (ADR-0026 decision 7, ADR-0017). Each stored database is copied to a temporary data folder, and the copy is upgraded.

use crate::common::{
    Folders, Server, create_key, newest_schema_version, point_at, set_mode, status, stdout,
};
use serde_json::Value;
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
        let folders = Folders::new();
        let copy = folders.data.join("bagang.db");
        fs::copy(&original, &copy).unwrap();
        set_mode(&copy, 0o600);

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
