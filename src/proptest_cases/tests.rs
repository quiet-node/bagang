use super::{cases, config, refused_step};
use proptest::prelude::any;
use proptest::test_runner::{Config, TestRunner};
use std::cell::{Cell, RefCell};
use std::ffi::OsStr;
use std::path::Path;
use std::process::{Command, Output};

/// How many cases a property test with `config` runs.
fn cases_run(config: Config) -> u32 {
    let mut runner = TestRunner::new(config);
    let run = Cell::new(0);
    runner
        .run(&(0u8..=255), |_| {
            run.set(run.get() + 1);
            Ok(())
        })
        .unwrap();
    run.get()
}

#[test]
fn a_set_value_is_the_case_count() {
    assert_eq!(cases(256, Some(OsStr::new("3"))), 3);
    assert_eq!(
        cases_run(Config::with_cases(cases(256, Some(OsStr::new("3"))))),
        3
    );
}

#[test]
fn an_unset_value_keeps_the_default() {
    assert_eq!(cases(48, None), 48);
    assert_eq!(cases_run(Config::with_cases(cases(48, None))), 48);
}

#[test]
fn a_value_that_is_not_a_positive_whole_number_stops_the_run() {
    for value in ["", "0", "-1", "ten", "1.5", " 3"] {
        assert!(
            std::panic::catch_unwind(|| cases(48, Some(OsStr::new(value)))).is_err(),
            "{value:?} was accepted"
        );
    }
}

#[test]
fn the_config_reads_the_process_environment() {
    let expected = std::env::var("PROPTEST_CASES")
        .ok()
        .map_or(7, |value| value.parse().unwrap());
    assert_eq!(config(7).cases, expected);
    assert_eq!(cases_run(config(7)), expected);
}

/// A child process of the test binary that runs only this module's test `name`.
fn a_child(name: &str) -> Command {
    let module = module_path!()
        .split_once("::")
        .map_or(module_path!(), |(_, rest)| rest);
    let mut child = Command::new(std::env::current_exe().unwrap());
    child.args(["--exact", &format!("{module}::{name}")]);
    child
}

/// Runs only this module's test `name` in a child process whose `PROPTEST_CASES` is `value`.
fn run_in_a_child(name: &str, value: &OsStr) -> Output {
    a_child(name).env("PROPTEST_CASES", value).output().unwrap()
}

#[test]
fn a_child_given_three_cases_runs_three() {
    let child = run_in_a_child("the_config_reads_the_process_environment", OsStr::new("3"));
    let stdout = String::from_utf8_lossy(&child.stdout);
    assert!(
        child.status.success() && stdout.contains("1 passed"),
        "{stdout}"
    );
}

/// The values that a property test with [`refused_step`] gets.
fn values_of_the_refused_step() -> Vec<u32> {
    let mut runner = TestRunner::new(refused_step());
    let values = RefCell::new(Vec::new());
    runner
        .run(&any::<u32>(), |value| {
            values.borrow_mut().push(value);
            Ok(())
        })
        .unwrap();
    values.into_inner()
}

#[test]
fn the_refused_step_gets_the_same_cases_in_every_run() {
    let values = values_of_the_refused_step();
    assert_eq!(values.len(), 48);
    assert_eq!(values_of_the_refused_step(), values);
}

#[test]
fn a_child_given_three_cases_keeps_those_of_the_refused_step() {
    let child = run_in_a_child(
        "the_refused_step_gets_the_same_cases_in_every_run",
        OsStr::new("3"),
    );
    let stdout = String::from_utf8_lossy(&child.stdout);
    assert!(
        child.status.success() && stdout.contains("1 passed"),
        "{stdout}"
    );
}

#[cfg(unix)]
#[test]
fn a_value_that_is_not_unicode_stops_the_run() {
    use std::os::unix::ffi::OsStrExt;
    let child = run_in_a_child(
        "the_config_reads_the_process_environment",
        OsStr::from_bytes(b"\xff"),
    );
    let output = format!(
        "{}{}",
        String::from_utf8_lossy(&child.stdout),
        String::from_utf8_lossy(&child.stderr)
    );
    assert!(
        !child.status.success()
            && output.contains("PROPTEST_CASES must be a positive whole number"),
        "{output}"
    );
}

#[cfg(unix)]
#[test]
fn the_unicode_check_holds_when_test_output_is_not_captured() {
    let child = a_child("a_value_that_is_not_unicode_stops_the_run")
        .env("RUST_TEST_NOCAPTURE", "1")
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&child.stdout);
    assert!(
        child.status.success() && stdout.contains("1 passed"),
        "{stdout}"
    );
}

/// The `proptest!` blocks under `dir` whose first line does not take the configuration from `config` or `refused_step`.
fn blocks_without_the_config(dir: &Path, found: &mut Vec<String>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            blocks_without_the_config(&path, found);
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            let text = std::fs::read_to_string(&path).unwrap();
            let lines: Vec<&str> = text.lines().collect();
            for (at, line) in lines.iter().enumerate() {
                let first = lines.get(at + 1).map_or("", |next| next.trim());
                let configured = first
                    .starts_with("#![proptest_config(crate::proptest_cases::config(")
                    || first == "#![proptest_config(crate::proptest_cases::refused_step())]";
                if line.trim_end().ends_with("proptest! {") && !configured {
                    found.push(format!("{}:{}", path.display(), at + 1));
                }
            }
        }
    }
}

#[test]
fn every_property_test_takes_its_case_count_from_the_config() {
    let mut found = Vec::new();
    blocks_without_the_config(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
        &mut found,
    );
    assert!(found.is_empty(), "{found:#?}");
}

#[test]
fn a_qualified_proptest_block_without_the_config_is_found() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("tests.rs"),
        "proptest::proptest! {\n    #![proptest_config(Config::with_cases(5))]\n}\n",
    )
    .unwrap();
    let mut found = Vec::new();
    blocks_without_the_config(dir.path(), &mut found);
    assert_eq!(found.len(), 1, "{found:#?}");
}
