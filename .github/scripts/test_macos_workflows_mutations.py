#!/usr/bin/env python3
"""Check that test_macos_workflows.py fails on each way of breaking the macOS rules of ADR-0026 decision 22.

The cases are edits that a person could make to a workflow file. Each one copies the workflows and the check to a temporary folder, breaks one workflow, and requires the check to exit 1 without crashing; the unbroken copy must exit 0. The sweep then takes the part of each workflow that the check compares and, at every level, adds, removes and changes one thing at a time; the check must notice each.
"""
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

import test_macos_workflows as check

GITHUB = Path(__file__).resolve().parents[1]
CHECK = "test_macos_workflows.py"
WORKFLOWS = ("ci.yml", "nightly-macos.yml", "release.yml")


def run_check(edits):
    """Copy the check and the three workflows, apply `edits` as {file: (old, new)} or {file: [(old, new), ...]}, and return the check's exit code."""
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp) / ".github"
        (root / "scripts").mkdir(parents=True)
        (root / "workflows").mkdir()
        shutil.copy(GITHUB / "scripts" / CHECK, root / "scripts" / CHECK)
        for name in WORKFLOWS:
            text = (GITHUB / "workflows" / name).read_text()
            pairs = edits.get(name, [])
            for old, new in [pairs] if isinstance(pairs, tuple) else pairs:
                assert text.count(old) == 1, f"{name}: {old!r} must occur once"
                text = text.replace(old, new)
            (root / "workflows" / name).write_text(text)
        result = subprocess.run([sys.executable, str(root / "scripts" / CHECK)], capture_output=True)
        assert not result.stderr, f"the check crashed: {result.stderr.decode()}"
        return result.returncode


def variants(node):
    """Yield copies of the parsed YAML `node` with one difference each: a key or an item added or removed, or a value changed, at every level."""
    if isinstance(node, dict):
        yield {**node, "unknown": "x"}
        for key, value in node.items():
            yield {other: node[other] for other in node if other != key}
            for changed in variants(value):
                yield {**node, key: changed}
    elif isinstance(node, list):
        yield node + ["unknown"]
        for index, value in enumerate(node):
            yield node[:index] + node[index + 1:]
            for changed in variants(value):
                yield node[:index] + [changed] + node[index + 1:]
    else:
        yield node + "x"


TEST_STEP = "      - name: Run the tests and refuse a test ignored with no reason\n        shell: bash\n"
CARGO_LINE = '          cargo test --locked -- --color never > "$log" 2>&1 || rc=$?\n'
CARGO_FAILS = '          if [ "$rc" -ne 0 ]; then\n            exit "$rc"\n          fi\n'
GREP_LINE = "          grep -E '\\.\\.\\. ignored$' \"$log\" || found=$?\n"
REFUSAL_IF = '          if [ "$found" -eq 0 ]; then\n'
REFUSAL_EXIT = "            exit 1\n          elif"
HOOKS_LINE = "          bash .claude/hooks/test-hooks.sh\n"
RELEASE_TESTS = "    runs-on: macos-latest\n    timeout-minutes: 30\n    steps:\n"
RELEASE_BUILD = "    runs-on: ${{ matrix.os }}\n    timeout-minutes: 30\n"
RELEASE_BUILD_COMMAND = '        run: cargo build --release --locked --target "$TARGET"\n'
RELEASE_NEEDS = "needs: [guard, money-loss, macos-tests]"
NIGHTLY_JOB = "    timeout-minutes: 45\n"
CI_LIST = "        os: [ubuntu-latest, macos-latest]\n"
CI_RUNNER = "    runs-on: ${{ matrix.os }}\n    timeout-minutes: 20\n"
CI_TEST = CI_LIST + CI_RUNNER
CI_NEEDS = "needs: [fmt, clippy, test, "
CI_REQUIRED = "  required:\n    name: required\n    if: always()\n"
CI_VERDICT = "          echo \"$RESULTS\" | jq -e 'all(. == \"success\")'"
CI_VERDICT_STEP = "      - name: Fail unless every needed job succeeded\n"
CACHE_STEP = "      - uses: actions/cache@55cc8345863c7cc4c66a329aec7e433d2d1c52a9 # v6.1.0\n        with:\n          path: target/\n          key: test\n"
NODE_CACHE_STEP = "      - uses: actions/setup-node@v6\n        with:\n          cache: npm\n"


def ci(old, new):
    """Return an edit of ci.yml."""
    return {"ci.yml": (old, new)}


def nightly(old, new):
    """Return an edit of nightly-macos.yml."""
    return {"nightly-macos.yml": (old, new)}


def release(old, new):
    """Return an edit of release.yml."""
    return {"release.yml": (old, new)}


def extra_job(settings):
    """Return an edit of ci.yml that adds a job `extra` with `settings`, which `required` does not need."""
    return ci(CI_REQUIRED, "  extra:\n" + settings + "    steps:\n      - run: echo no\n\n" + CI_REQUIRED)


def extra_matrix(matrix):
    """Return an edit of ci.yml that adds a job `extra` whose runner is the `os` of `matrix`."""
    return extra_job("    strategy:\n      matrix:" + matrix + "\n    runs-on: ${{ matrix.os }}\n")


# Edits that must be noticed in each of the three workflows: (name, old, new).
SHARED = [
    ("test_step_skipped", TEST_STEP, TEST_STEP + "        if: false\n"),
    ("test_step_continues_on_error", TEST_STEP, TEST_STEP + "        continue-on-error: true\n"),
    ("test_step_only_printed_by_its_shell", TEST_STEP, TEST_STEP.replace("shell: bash", "shell: cat {0}")),
    ("tests_in_a_comment", CARGO_LINE, "          # cargo test --locked -- --color never\n"),
    ("tests_in_a_trailing_comment", CARGO_LINE, "          true;# cargo test --locked -- --color never\n"),
    ("tests_allowed_to_fail", CARGO_LINE, '          cargo test --locked -- --color never > "$log" 2>&1 || true\n'),
    ("tests_only_listed", CARGO_LINE, CARGO_LINE.replace("--color never", "--list")),
    ("tests_behind_a_shell_condition", CARGO_LINE, "          if false; then\n" + CARGO_LINE + "          fi\n"),
    ("tests_only_printed", CARGO_LINE, "          cat <<'END'\n" + CARGO_LINE + "          END\n"),
    ("exit_code_of_the_tests_swallowed", CARGO_FAILS, ""),
    ("ignored_tests_not_looked_for", GREP_LINE, ""),
    ("ignored_tests_looked_for_in_a_trailing_comment", GREP_LINE, "          found=1 # " + GREP_LINE.strip() + "\n"),
    ("ignored_tests_not_refused", REFUSAL_IF, '          if [ "$found" -eq 9 ]; then\n'),
    ("ignored_tests_refused_without_an_exit", REFUSAL_EXIT, "          elif"),
    ("hook_tests_removed", HOOKS_LINE, "          echo no\n"),
    ("hook_tests_allowed_to_fail", HOOKS_LINE, "          bash .claude/hooks/test-hooks.sh || true\n"),
    ("no_job", "jobs:\n", "jobs:\n_unused:\n"),
    ("shell_set_for_the_workflow", "jobs:\n", "defaults:\n  run:\n    shell: cat {0}\n\njobs:\n"),
]

# Each case: (name, edits). The check must exit 1 on every one.
CASES = [(f"{name}_{case}", {name: (old, new)}) for name in WORKFLOWS for case, old, new in SHARED] + [
    ("ci_filtered_by_path", ci("    types: [opened, synchronize, reopened, edited]\n", "    types: [opened, synchronize, reopened, edited]\n    paths: [src/**]\n")),
    ("ci_without_macos", ci(CI_LIST, "        os: [ubuntu-latest]\n")),
    ("ci_without_linux", ci(CI_LIST, "        os: [macos-latest]\n")),
    ("ci_macos_in_a_key_the_runner_does_not_use", ci(CI_LIST, "        os: [ubuntu-latest]\n        runner: [macos-latest]\n")),
    ("ci_runner_named_by_fromjson", ci(CI_LIST, "        os: ${{ fromJSON('[\"ubuntu-latest\", \"macos-latest\"]') }}\n")),
    ("ci_runner_with_an_exclude", ci(CI_LIST, CI_LIST + "        exclude:\n          - os: macos-latest\n")),
    ("ci_test_job_continues_on_error", ci(CI_TEST, CI_TEST + "    continue-on-error: true\n")),
    ("ci_test_job_skipped", ci(CI_TEST, CI_TEST + "    if: false\n")),
    ("ci_required_without_the_test_job", ci(CI_NEEDS, "needs: [fmt, clippy, ")),
    ("ci_required_skipped_after_a_failure", ci(CI_REQUIRED, "  required:\n    name: required\n")),
    ("ci_required_continues_on_error", ci(CI_REQUIRED, CI_REQUIRED + "    continue-on-error: true\n")),
    ("ci_verdict_that_does_not_fail", ci(CI_VERDICT, "          echo no")),
    ("ci_verdict_allowed_to_fail", ci(CI_VERDICT, CI_VERDICT + " || true")),
    ("ci_verdict_in_a_comment", ci(CI_VERDICT, CI_VERDICT.replace("echo", "# echo"))),
    ("ci_verdict_in_a_trailing_comment", ci(CI_VERDICT, "          true;# " + CI_VERDICT.strip())),
    ("ci_verdict_on_other_results", ci("RESULTS: ${{ toJSON(needs.*.result) }}", "RESULTS: '[\"success\"]'")),
    ("ci_verdict_only_printed_by_its_shell", ci(CI_VERDICT_STEP, CI_VERDICT_STEP + "        shell: cat {0}\n")),
    ("ci_other_job_on_macos", extra_job("    runs-on: macos-latest\n")),
    ("ci_other_job_on_macos_with_a_capital_letter", extra_job("    runs-on: macOS-latest\n")),
    ("ci_other_job_on_a_list_of_labels", extra_job("    runs-on: [macos-latest]\n")),
    ("ci_other_job_on_a_runner_named_by_a_variable", extra_job("    runs-on: ${{ vars.RUNNER }}\n")),
    ("ci_other_job_in_a_reusable_workflow", ci(CI_REQUIRED, "  extra:\n    uses: ./.github/workflows/nightly-macos.yml\n\n" + CI_REQUIRED)),
    ("ci_other_job_without_a_value", ci(CI_REQUIRED, "  extra:\n\n" + CI_REQUIRED)),
    ("ci_other_job_with_an_expression_in_its_list", extra_matrix("\n        os: [ubuntu-latest, \"${{ vars.RUNNER }}\"]")),
    ("ci_other_job_with_a_list_in_its_list", extra_matrix("\n        os: [ubuntu-latest, [macos-latest]]")),
    ("ci_other_job_with_an_included_macos_runner", extra_matrix("\n        os: [ubuntu-latest]\n        include:\n          - os: macos-latest")),
    ("ci_other_job_with_an_include_named_by_fromjson", extra_matrix("\n        os: [ubuntu-latest]\n        include: ${{ fromJSON(vars.EXTRA) }}")),
    ("ci_other_job_with_an_included_entry_named_by_fromjson", extra_matrix("\n        os: [ubuntu-latest]\n        include:\n          - ${{ fromJSON(vars.EXTRA) }}")),
    ("ci_other_job_with_an_expression_as_an_included_key", extra_matrix("\n        os: [ubuntu-latest]\n        include:\n          - ${{ 'os' }}: macos-latest")),
    ("ci_other_job_with_an_inserted_matrix", extra_matrix("\n        os: [ubuntu-latest]\n        ${{ insert }}: ${{ fromJSON(vars.EXTRA) }}")),
    ("ci_other_job_with_a_matrix_named_by_fromjson", extra_matrix(" ${{ fromJSON(vars.EXTRA) }}")),
    ("nightly_on_linux", nightly("    runs-on: macos-latest\n", "    runs-on: ubuntu-latest\n")),
    ("nightly_without_schedule", nightly('  schedule:\n    - cron: "41 4 * * *"\n', "  # schedule:\n")),
    ("nightly_without_dispatch", nightly("  workflow_dispatch:\n", "")),
    ("nightly_job_continues_on_error", nightly(NIGHTLY_JOB, NIGHTLY_JOB + "    continue-on-error: true\n")),
    ("nightly_job_skipped", nightly(NIGHTLY_JOB, NIGHTLY_JOB + "    if: false\n")),
    ("release_tests_on_linux", release(RELEASE_TESTS, RELEASE_TESTS.replace("macos", "ubuntu"))),
    ("release_tests_continue_on_error", release(RELEASE_TESTS, "    continue-on-error: true\n" + RELEASE_TESTS)),
    ("release_tests_skipped", release(RELEASE_TESTS, "    if: false\n" + RELEASE_TESTS)),
    ("release_tests_use_a_cache", release(RELEASE_TESTS, RELEASE_TESTS + CACHE_STEP)),
    ("release_tests_use_the_cache_of_another_action", release(RELEASE_TESTS, RELEASE_TESTS + NODE_CACHE_STEP)),
    ("release_build_without_the_need", release(RELEASE_NEEDS, "needs: [guard, money-loss]")),
    ("release_build_need_only_in_a_comment", release(RELEASE_NEEDS, "needs: [guard, money-loss] # macos-tests")),
    ("release_build_with_always", release(RELEASE_BUILD, RELEASE_BUILD + "    if: ${{ always() }}\n")),
    ("release_build_with_success_or_true", release(RELEASE_BUILD, RELEASE_BUILD + "    if: success() || true\n")),
    ("release_build_with_uppercase_always", release(RELEASE_BUILD, RELEASE_BUILD + "    if: ALWAYS()\n")),
    ("release_build_continues_on_error", release(RELEASE_BUILD, RELEASE_BUILD + "    continue-on-error: true\n")),
    ("release_build_runs_tests", release(RELEASE_BUILD_COMMAND, RELEASE_BUILD_COMMAND.replace("build --release", "test"))),
]


class MacosWorkflowChecks(unittest.TestCase):
    def test_unbroken_workflows_pass(self):
        self.assertEqual(run_check({}), 0)

    def test_another_job_on_plain_linux_passes(self):
        self.assertEqual(run_check(extra_job("    runs-on: ubuntu-latest\n")), 0)

    def test_every_broken_workflow_fails(self):
        for name, edits in CASES:
            with self.subTest(name):
                self.assertEqual(run_check(edits), 1)

    def test_every_single_difference_is_noticed(self):
        for name in WORKFLOWS:
            workflow = check.compared(name, check.parse((GITHUB / "workflows" / name).read_text()))
            for number, variant in enumerate(variants(workflow)):
                with self.subTest(name, number=number):
                    self.assertTrue(check.differences(name, variant))


if __name__ == "__main__":
    unittest.main()
