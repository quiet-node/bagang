//! The case count of every property test: `PROPTEST_CASES` when set, else the test's own default.

use proptest::test_runner::Config;
use std::ffi::OsStr;

/// The name of the environment variable that overrides every test's case count.
const VARIABLE: &str = "PROPTEST_CASES";

/// The configuration of a property test whose default is `default` cases.
pub(crate) fn config(default: u32) -> Config {
    Config::with_cases(cases(default, std::env::var_os(VARIABLE).as_deref()))
}

/// `value` as a case count, or `default` when `value` is unset. A set value that is not a positive
/// whole number stops the run, so a typo never quietly runs the default.
fn cases(default: u32, value: Option<&OsStr>) -> u32 {
    let Some(value) = value else {
        return default;
    };
    match value.to_str().map(str::parse::<u32>) {
        Some(Ok(count)) if count > 0 => count,
        _ => panic!("{VARIABLE} must be a positive whole number, got {value:?}"),
    }
}

#[cfg(test)]
mod tests;
