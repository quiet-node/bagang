#!/usr/bin/env python3
"""Check that test_macos_workflows.py fails on each way of breaking the macOS rules of ADR-0026 decision 22.

Each rule has a case that breaks only it.

Each case copies the workflows and the check to a temporary folder, breaks one workflow, and requires the check to exit 1. The unbroken copy must exit 0.
"""
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

GITHUB = Path(__file__).resolve().parents[1]
CHECK = "test_macos_workflows.py"


def run_check(edits):
    """Copy the check and the three workflows, apply `edits` as {file: (old, new)} or {file: [(old, new), ...]}, and return the check's exit code."""
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp) / ".github"
        (root / "scripts").mkdir(parents=True)
        (root / "workflows").mkdir()
        shutil.copy(GITHUB / "scripts" / CHECK, root / "scripts" / CHECK)
        for name in ("ci.yml", "release.yml", "nightly-macos.yml"):
            text = (GITHUB / "workflows" / name).read_text()
            pairs = edits.get(name, [])
            for old, new in [pairs] if isinstance(pairs, tuple) else pairs:
                assert text.count(old) == 1, f"{name}: {old!r} must occur once"
                text = text.replace(old, new)
            (root / "workflows" / name).write_text(text)
        result = subprocess.run([sys.executable, str(root / "scripts" / CHECK)], capture_output=True)
        assert not result.stderr, f"the check crashed: {result.stderr.decode()}"
        return result.returncode


TEST_STEP = "      - name: Run the tests and refuse a test ignored with no reason\n        shell: bash\n"
CARGO_LINE = '          cargo test --locked -- --color never > "$log" 2>&1 || rc=$?\n'
HOOKS_LINE = "          bash .claude/hooks/test-hooks.sh\n"
GREP_LINE = "          grep -E '\\.\\.\\. ignored$' \"$log\" || found=$?\n"
RELEASE_TESTS = "    runs-on: macos-latest\n    timeout-minutes: 30\n    steps:\n"
RELEASE_BUILD = "    runs-on: ${{ matrix.os }}\n    timeout-minutes: 30\n"
CI_MATRIX = "        os: [ubuntu-latest]\n    runs-on: ${{ matrix.os }}\n    timeout-minutes: 20\n"
CI_MATRIX_OK = "        os: [ubuntu-latest, macos-latest]\n    runs-on: ${{ matrix.os }}\n    timeout-minutes: 20\n"
CACHE_STEP = "      - uses: actions/cache@55cc8345863c7cc4c66a329aec7e433d2d1c52a9 # v6.1.0\n        with:\n          path: target/\n          key: test\n"
NO_STEP = "      - run: echo no\n"
CI_NEEDS = "needs: [fmt, clippy, test, "
CI_REQUIRED = "  required:\n    name: required\n    if: always()\n"
CI_VERDICT = "          echo \"$RESULTS\" | jq -e 'all(. == \"success\")'"


def release(old, new):
    """Return an edit of release.yml."""
    return {"release.yml": (old, new)}


def nightly(old, new):
    """Return an edit of nightly-macos.yml."""
    return {"nightly-macos.yml": (old, new)}


def ci(old, new):
    """Return an edit of ci.yml."""
    return {"ci.yml": (old, new)}


def extra_job(settings):
    """Return the start of the job `required` with a job `extra` before it that has `settings`."""
    return "  extra:\n" + settings + "    steps:\n" + NO_STEP + "\n" + CI_REQUIRED


# Each case: (name, edits). The check must exit 1 on every one.
CASES = [
    ("ci_without_macos", ci(CI_MATRIX_OK, CI_MATRIX)),
    ("ci_without_linux", ci(CI_MATRIX_OK, "        os: [macos-latest]\n    runs-on: ${{ matrix.os }}\n    timeout-minutes: 20\n")),
    ("ci_macos_in_a_key_the_runner_does_not_use", ci(CI_MATRIX_OK, "        os: [ubuntu-latest]\n        runner: [macos-latest]\n    runs-on: ${{ matrix.os }}\n    timeout-minutes: 20\n")),
    ("ci_runner_named_by_fromjson", ci(CI_MATRIX_OK, "        os: ${{ fromJSON('[\"ubuntu-latest\", \"macos-latest\"]') }}\n    runs-on: ${{ matrix.os }}\n    timeout-minutes: 20\n")),
    ("ci_runner_with_an_exclude", ci(CI_MATRIX_OK, "        os: [ubuntu-latest, macos-latest]\n        exclude:\n          - os: macos-latest\n    runs-on: ${{ matrix.os }}\n    timeout-minutes: 20\n")),
    ("ci_test_job_continues_on_error", ci(CI_MATRIX_OK, CI_MATRIX_OK + "    continue-on-error: true\n")),
    ("ci_test_job_skipped", ci(CI_MATRIX_OK, CI_MATRIX_OK + "    if: false\n")),
    ("ci_required_without_the_test_job", ci(CI_NEEDS, "needs: [fmt, clippy, ")),
    ("ci_required_skipped_after_a_failure", ci(CI_REQUIRED, "  required:\n    name: required\n")),
    ("ci_required_continues_on_error", ci(CI_REQUIRED, CI_REQUIRED + "    continue-on-error: true\n")),
    ("ci_required_that_does_not_fail", ci(CI_VERDICT, "          echo no")),
    ("ci_required_verdict_in_a_comment", ci(CI_VERDICT, CI_VERDICT.replace("echo", "# echo"))),
    ("ci_other_macos_job_not_required", ci(CI_REQUIRED, extra_job("    runs-on: macos-latest\n"))),
    ("ci_other_macos_job_with_a_capital_letter_not_required", ci(CI_REQUIRED, extra_job("    runs-on: macOS-latest\n"))),
    ("ci_other_macos_job_continues_on_error", {"ci.yml": [(CI_REQUIRED, extra_job("    runs-on: macos-latest\n    continue-on-error: true\n")), (CI_NEEDS, CI_NEEDS + "extra, ")]}),
    ("ci_other_job_with_an_include_named_by_fromjson", {"ci.yml": [(CI_REQUIRED, extra_job("    strategy:\n      matrix:\n        os: [ubuntu-latest]\n        include: ${{ fromJSON('[{\"os\":\"macos-latest\"}]') }}\n    runs-on: ${{ matrix.os }}\n")), (CI_NEEDS, CI_NEEDS + "extra, ")]}),
    ("ci_other_job_with_a_matrix_named_by_fromjson", {"ci.yml": [(CI_REQUIRED, extra_job("    strategy:\n      matrix: ${{ fromJSON('{\"os\":[\"macos-latest\"]}') }}\n    runs-on: ${{ matrix.os }}\n")), (CI_NEEDS, CI_NEEDS + "extra, ")]}),
    ("ci_test_step_continues_on_error", ci(TEST_STEP, TEST_STEP + "        continue-on-error: true\n")),
    ("ci_test_step_skipped", ci(TEST_STEP, TEST_STEP + "        if: false\n")),
    ("ci_test_command_in_a_comment", ci(CARGO_LINE, "          # cargo test --locked -- --color never\n")),
    ("ci_test_command_in_a_trailing_comment", ci(CARGO_LINE, "          echo skip # cargo test --locked -- --color never\n")),
    ("ci_ignored_refusal_removed", ci(GREP_LINE, "")),
    ("ci_hook_tests_removed", ci(HOOKS_LINE, "          echo no\n")),
    ("nightly_on_linux", nightly("    runs-on: macos-latest\n", "    runs-on: ubuntu-latest\n")),
    ("nightly_without_schedule", nightly('  schedule:\n    - cron: "41 4 * * *"\n', "  # schedule:\n")),
    ("nightly_without_dispatch", nightly("  workflow_dispatch:\n", "")),
    ("nightly_without_a_job", nightly("jobs:\n  tests:", "jobs: {}\n_unused:")),
    ("nightly_job_continues_on_error", nightly("    timeout-minutes: 45\n", "    timeout-minutes: 45\n    continue-on-error: true\n")),
    ("nightly_job_skipped", nightly("    timeout-minutes: 45\n", "    timeout-minutes: 45\n    if: false\n")),
    ("nightly_test_step_continues_on_error", nightly(TEST_STEP, TEST_STEP + "        continue-on-error: true\n")),
    ("nightly_test_step_skipped", nightly(TEST_STEP, TEST_STEP + "        if: false\n")),
    ("nightly_test_command_in_a_comment", nightly(CARGO_LINE, "          # cargo test --locked -- --color never\n")),
    ("nightly_hook_tests_removed", nightly(HOOKS_LINE, "          echo no\n")),
    ("release_tests_on_linux", release(RELEASE_TESTS, "    runs-on: ubuntu-latest\n    timeout-minutes: 30\n    steps:\n")),
    ("release_tests_continue_on_error", release(RELEASE_TESTS, "    runs-on: macos-latest\n    continue-on-error: true\n    timeout-minutes: 30\n    steps:\n")),
    ("release_tests_skipped", release(RELEASE_TESTS, "    runs-on: macos-latest\n    if: false\n    timeout-minutes: 30\n    steps:\n")),
    ("release_tests_use_a_cache", release(RELEASE_TESTS, RELEASE_TESTS + CACHE_STEP)),
    ("release_test_step_skipped", release(TEST_STEP, TEST_STEP + "        if: false\n")),
    ("release_test_command_in_a_comment", release(CARGO_LINE, "          # cargo test --locked -- --color never\n")),
    ("release_hook_tests_removed", release(HOOKS_LINE, "          echo no\n")),
    ("release_build_without_the_need", release("needs: [guard, money-loss, macos-tests]", "needs: [guard, money-loss]")),
    ("release_build_need_only_in_a_comment", release("needs: [guard, money-loss, macos-tests]", "needs: [guard, money-loss] # macos-tests")),
    ("release_build_with_always", release(RELEASE_BUILD, "    runs-on: ${{ matrix.os }}\n    if: ${{ always() }}\n    timeout-minutes: 30\n")),
    ("release_build_with_success_or_true", release(RELEASE_BUILD, "    runs-on: ${{ matrix.os }}\n    if: success() || true\n    timeout-minutes: 30\n")),
    ("release_build_with_uppercase_always", release(RELEASE_BUILD, "    runs-on: ${{ matrix.os }}\n    if: ALWAYS()\n    timeout-minutes: 30\n")),
    ("release_build_runs_tests", release("        run: cargo build --release --locked --target \"$TARGET\"\n", "        run: cargo test --locked --target \"$TARGET\"\n")),
    ("release_build_continues_on_error", release(RELEASE_BUILD, "    runs-on: ${{ matrix.os }}\n    continue-on-error: true\n    timeout-minutes: 30\n")),
]


class MacosWorkflowChecks(unittest.TestCase):
    def test_unbroken_workflows_pass(self):
        self.assertEqual(run_check({}), 0)

    def test_success_condition_on_the_release_build_passes(self):
        self.assertEqual(run_check(release(RELEASE_BUILD, "    runs-on: ${{ matrix.os }}\n    if: ${{ success() }}\n    timeout-minutes: 30\n")), 0)

    def test_every_broken_workflow_fails(self):
        for name, edits in CASES:
            with self.subTest(name):
                self.assertEqual(run_check(edits), 1)


if __name__ == "__main__":
    unittest.main()
