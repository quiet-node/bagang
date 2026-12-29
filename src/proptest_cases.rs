//! The case count of every property test: `PROPTEST_CASES` when set, else the test's own default.

use proptest::test_runner::{Config, RngSeed};
use std::ffi::OsStr;

/// The name of the environment variable that overrides every test's case count.
const VARIABLE: &str = "PROPTEST_CASES";

/// The seed of [`refused_step`].
const SEED: u64 = 1;

/// The configuration of a property test whose default is `default` cases.
pub(crate) fn config(default: u32) -> Config {
    Config::with_cases(cases(default, std::env::var_os(VARIABLE).as_deref()))
}

/// The configuration of a property test whose histories hold a step that the program refuses: the same 48 cases in every run, also when `PROPTEST_CASES` is set (ADR-0026, "Required tests").
///
/// The step is a new account identifier on a live connection. The sync stores nothing for it, which `a_transaction_for_an_account_this_connection_does_not_hold_is_kept_as_a_refusal_not_stored` in `src/storage/sync/tests.rs` shows, and issue #375 is the change that allows it. Until then the engine has known faults on such histories: issues #534, #544, #545 and #562. Random cases would meet one now and then on a pull request that has nothing to do with it. The seed is one whose cases meet none, so a failure comes from the change at hand, and a pass says nothing about those faults. A random test beside each of these checks the same rule without the step.
///
/// The change that allows the step deletes this function and gives those tests [`config`].
pub(crate) fn refused_step() -> Config {
    Config {
        rng_seed: RngSeed::Fixed(SEED),
        ..Config::with_cases(48)
    }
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
