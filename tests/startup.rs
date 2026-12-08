//! Runs the built `bagang` program, which tests compile without the release mark, and checks that it refuses the default data folder and the default port (ADR-0017 decision 17).

use std::fs;
use std::path::Path;
use std::process::{Command, Output};

/// Runs the program with a home folder of its own and only the given `BAGANG_DATA_DIR`.
fn run(home: &Path, data_dir: Option<&Path>) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_bagang"));
    command.env("HOME", home).env_remove("BAGANG_DATA_DIR");
    if let Some(dir) = data_dir {
        command.env("BAGANG_DATA_DIR", dir);
    }
    command.output().unwrap()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[test]
fn an_unmarked_build_refuses_the_default_data_folder() {
    let home = tempfile::tempdir().unwrap();
    let output = run(home.path(), None);
    assert!(!output.status.success());
    assert!(
        stderr(&output).contains("BAGANG_DATA_DIR"),
        "{}",
        stderr(&output)
    );
    assert_eq!(fs::read_dir(home.path()).unwrap().count(), 0);
}

#[test]
fn an_unmarked_build_stops_without_a_settings_file_and_prints_the_line_to_add() {
    let home = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let output = run(home.path(), Some(data.path()));
    assert!(!output.status.success());
    let path = data.path().join("settings.json");
    let message = stderr(&output);
    assert!(message.contains(&path.display().to_string()), "{message}");
    assert!(message.contains(r#"{"port": 12508}"#), "{message}");
    assert!(!path.exists());
}

#[test]
fn an_unmarked_build_refuses_the_default_port() {
    let home = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    fs::write(data.path().join("settings.json"), r#"{"port": 12507}"#).unwrap();
    let output = run(home.path(), Some(data.path()));
    assert!(!output.status.success());
    assert!(stderr(&output).contains("12507"), "{}", stderr(&output));
}

#[test]
fn an_unmarked_build_runs_with_its_own_folder_and_port() {
    let home = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    fs::write(data.path().join("settings.json"), r#"{"port": 0}"#).unwrap();
    let output = run(home.path(), Some(data.path()));
    assert!(output.status.success(), "{}", stderr(&output));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains(&data.path().display().to_string()),
        "{stdout}"
    );
}

/// Where SQLite keeps the schema version in the database file's header: 4 bytes, big-endian, at offset 60.
const USER_VERSION_OFFSET: usize = 60;

#[test]
fn a_run_creates_the_database_at_the_current_schema_version() {
    let home = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    fs::write(data.path().join("settings.json"), r#"{"port": 0}"#).unwrap();
    for _ in 0..2 {
        let output = run(home.path(), Some(data.path()));
        assert!(output.status.success(), "{}", stderr(&output));
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(stdout.contains("schema version 1"), "{stdout}");
    }
    let header = fs::read(data.path().join("bagang.db")).unwrap();
    assert_eq!(
        header[USER_VERSION_OFFSET..USER_VERSION_OFFSET + 4],
        [0, 0, 0, 1]
    );
}

#[test]
fn a_run_refuses_a_newer_database_and_leaves_it_as_it_was() {
    let home = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    fs::write(data.path().join("settings.json"), r#"{"port": 0}"#).unwrap();
    assert!(run(home.path(), Some(data.path())).status.success());
    let path = data.path().join("bagang.db");
    let mut bytes = fs::read(&path).unwrap();
    bytes[USER_VERSION_OFFSET..USER_VERSION_OFFSET + 4].copy_from_slice(&99_u32.to_be_bytes());
    fs::write(&path, &bytes).unwrap();

    let output = run(home.path(), Some(data.path()));
    assert!(!output.status.success());
    let message = stderr(&output);
    assert!(message.contains("schema version 99"), "{message}");
    assert!(message.contains("version 1"), "{message}");
    assert_eq!(fs::read(&path).unwrap(), bytes);
}
