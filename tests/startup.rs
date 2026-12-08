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
