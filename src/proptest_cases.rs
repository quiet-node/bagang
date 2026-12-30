//! The case count of every property test that uses [`config`]: `PROPTEST_CASES` when set, else the test's own default. [`check_refused_step`] has a fixed count.

use proptest::strategy::Strategy;
use proptest::test_runner::{Config, RngAlgorithm, RngSeed, TestCaseResult, TestRunner};
use std::ffi::OsStr;

/// The name of the environment variable that overrides the case count of each test that uses [`config`].
const VARIABLE: &str = "PROPTEST_CASES";

/// The seed of [`check_refused_step`].
const SEED: u64 = 1;

/// The configuration of a property test whose default is `default` cases.
pub(crate) fn config(default: u32) -> Config {
    Config::with_cases(cases(default, std::env::var_os(VARIABLE).as_deref()))
}

/// The permission to put a step into a history that the program refuses. Only [`check_refused_step`] gives it, so a random test with a step that asks for it does not compile. The random tests of files that need no exception play an import without it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct RefusedStep(());

/// Checks `rule` on 48 values of `histories`, to which it adds a step that the program refuses. Every run gets the same 48, also the nightly one, and no saved case changes them (ADR-0026, "Required tests"). A strategy gives the size of each collection itself: proptest reads `PROPTEST_MAX_DEFAULT_SIZE_RANGE` for a collection without one, and that would change the values.
///
/// Until the program allows the step, the engine has known faults on such histories. Random cases would meet one now and then on a pull request that has nothing to do with it. The seed is one whose cases meet none that the rule does not name, so a failure comes from the change at hand, and a pass says nothing about those faults. A random test beside each check of a rule of the engine checks the same rule without the step. The steps are:
///
/// - A new account identifier on a live connection, until issue #375. The sync stores no transaction for it and keeps a refusal, which `a_transaction_for_an_account_this_connection_does_not_hold_is_kept_as_a_refusal_not_stored` in `src/storage/sync/tests.rs` shows. The faults are issues #534, #544, #545 and #562.
/// - The import of a file, which `PLAID_ONLY` in `src/ops.rs` refuses since issue #324. The fault is issue #447, and the check of the way back in `src/storage/sync/tests/correct.rs` names it.
///
/// The change that allows a step puts its tests in a `proptest!` block with [`config`], and the change that allows the last one deletes this function. The macro `proptest!` is not used here because it reads the variables `PROPTEST_*` after the configuration that a test gives it.
pub(crate) fn check_refused_step<S: Strategy>(
    histories: &S,
    rule: impl Fn(S::Value, RefusedStep) -> TestCaseResult,
) {
    let config = Config {
        cases: 48,
        rng_seed: RngSeed::Fixed(SEED),
        rng_algorithm: RngAlgorithm::default(),
        failure_persistence: None,
        ..Config::default()
    };
    let rule = |history| rule(history, RefusedStep(()));
    if let Err(error) = TestRunner::new(config).run(histories, rule) {
        panic!("{error}");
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
