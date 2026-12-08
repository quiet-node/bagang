//! The daily backup, the owner's backup command, and the files the engine creates.

use crate::common::{Folders, Server, mode, status, stdout, wait_until};
use std::fs;
use std::path::Path;

fn backups_in(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(folder)
        .map(|entries| {
            entries
                .map(|entry| entry.unwrap().file_name().into_string().unwrap())
                .filter(|name| name.starts_with("bagang-backup-") && name.ends_with(".db"))
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names
}

#[test]
fn the_server_makes_the_daily_backup_soon_after_it_starts_and_status_reports_it() {
    let folders = Folders::new();
    let backups = folders.data.join("backups");
    let _server = Server::start(&folders);
    assert!(wait_until(|| backups_in(&backups).len() == 1));
    assert_eq!(mode(&backups), 0o700);
    assert_eq!(mode(&backups.join(&backups_in(&backups)[0])), 0o600);
    assert!(wait_until(
        || status(&folders)["backups"]["last_backup_at"].is_string()
    ));
    assert!(status(&folders)["backups"]["last_failure"].is_null());
}

#[test]
fn the_backup_command_makes_a_backup_and_states_what_it_holds() {
    let folders = Folders::new();
    let backups = folders.data.join("backups");
    let _server = Server::start(&folders);
    assert!(wait_until(|| backups_in(&backups).len() == 1));
    let output = folders.run(&["backup"]);
    assert!(output.status.success(), "{output:?}");
    let answer: serde_json::Value = serde_json::from_str(&stdout(&output)).unwrap();
    let file = Path::new(answer["data"]["file"].as_str().unwrap()).to_path_buf();
    assert!(file.starts_with(&backups), "{file:?}");
    assert_eq!(mode(&file), 0o600);
    assert_eq!(backups_in(&backups).len(), 2);
    let notice = answer["data"]["notice"].as_str().unwrap();
    assert!(notice.contains("full transaction history"), "{notice}");
    assert!(notice.contains("encrypted storage"), "{notice}");
}

#[test]
fn a_backups_folder_that_cannot_be_reached_fails_the_backup_and_status_reports_it() {
    let folders = Folders::new();
    let unreachable = folders.home.path().join("Volumes/backup-disk/bagang");
    fs::write(
        folders.data.join("settings.json"),
        format!(
            r#"{{"port": 0, "backups_folder": "{}"}}"#,
            unreachable.display()
        ),
    )
    .unwrap();
    let _server = Server::start(&folders);
    assert!(wait_until(
        || status(&folders)["backups"]["last_failure"].is_object()
    ));
    let reported = status(&folders);
    let reason = reported["backups"]["last_failure"]["reason"]
        .as_str()
        .unwrap();
    assert!(reason.contains("cannot be reached"), "{reason}");
    assert!(reason.contains("Volumes/backup-disk/bagang"), "{reason}");
    assert!(reported["backups"]["last_backup_at"].is_null());
    let output = folders.run(&["backup"]);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(
        stdout(&output).contains(r#""code":"backups_unreachable""#),
        "{output:?}"
    );
    assert!(!folders.home.path().join("Volumes").exists());
}

#[test]
fn a_temporary_backup_file_left_by_an_earlier_run_is_removed_at_start() {
    let folders = Folders::new();
    let backups = folders.data.join("backups");
    fs::create_dir(&backups).unwrap();
    let left = [
        backups.join("bagang-backup-20251206T054640.000Z.db.tmp-0123456789abcdef"),
        folders.data.join("bagang.db.tmp-0123456789abcdef"),
    ];
    for file in &left {
        fs::write(file, b"partial").unwrap();
    }
    let _server = Server::start(&folders);
    for file in &left {
        assert!(!file.exists(), "{file:?}");
    }
}

#[test]
fn every_file_the_server_creates_is_for_the_owner_only() {
    let folders = Folders::new();
    let server = Server::start(&folders);
    assert!(wait_until(|| backups_in(&folders.data.join("backups"))
        .len()
        == 1));
    drop(server);
    let logs = folders.data.join("logs");
    let log = fs::read_dir(&logs).unwrap().next().unwrap().unwrap().path();
    assert_eq!(mode(&log), 0o600, "{log:?}");
}
