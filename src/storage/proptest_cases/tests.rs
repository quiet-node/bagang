use super::{cases, config};
use proptest::test_runner::{Config, TestRunner};
use std::cell::Cell;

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
    assert_eq!(cases(256, Some("3")), 3);
    assert_eq!(cases_run(Config::with_cases(cases(256, Some("3")))), 3);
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
            std::panic::catch_unwind(|| cases(48, Some(value))).is_err(),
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
}
