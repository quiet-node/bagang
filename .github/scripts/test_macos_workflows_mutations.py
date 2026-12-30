#!/usr/bin/env python3
"""Check that test_macos_workflows.py fails on each way of breaking the macOS rules of ADR-0026 decision 22 or the required checks of ADR-0021 decision 7.

The cases are edits that a person could make to a workflow file. Each one copies the workflows and the check to a temporary folder, breaks one workflow, and requires the check to exit 1 without crashing; the unbroken copy must exit 0. The sweep then takes the part of each workflow that the check compares and, at every level, adds, removes and changes one thing at a time; the check must notice each, except a new key in a job on plain Linux, of which it compares only the name, the runner and the keys that its expected value names.
"""
import json
import os
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace

import test_macos_workflows as check

GITHUB = Path(__file__).resolve().parents[1]
CHECK = "test_macos_workflows.py"
# The workflows that run the macOS tests; EXPECTED also holds the workflow of the check `fail before pass`.
WORKFLOWS = ("ci.yml", "nightly-macos.yml", "release.yml")


def run_check(edits, seconds=check.SECONDS):
    """Copy the check and every workflow, apply `edits`, and return the finished check with its output. An edit of a file is (old, new) for a replacement, bytes for its whole content, or None to remove it. The copied check spends at most `seconds` on a file."""
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp) / ".github"
        (root / "scripts").mkdir(parents=True)
        shutil.copytree(GITHUB / "workflows", root / "workflows")
        script = (GITHUB / "scripts" / CHECK).read_text()
        limit = f"\nSECONDS = {check.SECONDS}\n"
        assert script.count(limit) == 1, "the check must set its limit once"
        (root / "scripts" / CHECK).write_text(script.replace(limit, f"\nSECONDS = {seconds}\n"))
        for name, edit in edits.items():
            path = root / "workflows" / name
            if edit is None:
                path.unlink()
            elif isinstance(edit, bytes):
                path.write_bytes(edit)
            else:
                text = path.read_text()
                assert text.count(edit[0]) == 1, f"{name}: {edit[0]!r} must occur once"
                path.write_text(text.replace(*edit))
        result = subprocess.run([sys.executable, str(root / "scripts" / CHECK)], capture_output=True, text=True)
        assert not result.stderr, f"the check crashed: {result.stderr}"
        return result


class Text(str):
    """Text that `==` and `!=` compare without case, as GitHub's expressions do."""

    __hash__ = str.__hash__

    def __eq__(self, other):
        return self.casefold() == other.casefold()

    def __ne__(self, other):
        return not self == other


def value(expression, event, base, ref):
    """Return what GitHub's `expression` gives in a run for `event` on `ref`, with `base` as the base branch of its pull request. It may use only `github.event_name`, `github.base_ref`, `github.ref`, `github.ref_name`, `format` and `fromJSON`. Python's `and` and `or` return an operand, as GitHub's `&&` and `||` do."""
    github = SimpleNamespace(event_name=Text(event), base_ref=Text(base), ref=Text(ref), ref_name=Text(ref.split("/", 2)[2]))
    code = expression.replace("&&", " and ").replace("||", " or ").strip()
    return eval(code, {"github": github, "format": str.format, "fromJSON": json.loads})


def shown(name, *run):
    """Return the name that GitHub shows for a job named `name` in the `run` that `value` describes."""
    return check.EXPRESSION.sub(lambda expression: str(value(expression.group()[3:-2], *run)), name)


def refused(job, *run):
    """Return whether a step of `job` that needs only the names of the branches fails in the `run` that `value` describes."""
    for step in job["steps"]:
        if step.get("name") == check.EXACT:
            env = {key: shown(text, *run) for key, text in step["env"].items()}
            return bool(value(step["if"], *run)) and subprocess.run(["bash", "-e", "-c", step["run"]], env=env, capture_output=True).returncode != 0
    return False


def variants(node):
    """Yield copies of the parsed YAML `node` with one difference each: a key or an item added or removed, or a value changed, at every level."""
    if isinstance(node, dict):
        yield {**node, "unknown": {}}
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
CI_EVENT = "github.event_name == 'pull_request'"
CI_LIST = "        os: ${{ fromJSON(" + CI_EVENT + " && '[\"ubuntu-latest\"]' || '[\"ubuntu-latest\", \"macos-latest\"]') }}\n"
CI_RUNNER = "    runs-on: ${{ matrix.os }}\n    timeout-minutes: 30\n"
CI_TEST = CI_LIST + CI_RUNNER
CI_NEEDS = "needs: [fmt, clippy, test, "
CI_TYPES = "    types: [opened, synchronize, reopened]\n"
CI_NAME = "    name: ${{ (github.base_ref == 'main' || github.ref == 'refs/heads/main') && 'required' || format('required for {0}', github.base_ref || github.ref_name) }}\n"
CI_REQUIRED = "  required:\n" + CI_NAME + "    if: always()\n"
CI_VERDICT = "          echo \"$RESULTS\" | jq -e 'all(. == \"success\")'"
CI_VERDICT_STEP = "      - name: Fail unless every needed job succeeded\n"
CI_LINUX_NAME = "    name: formatting\n"
CI_COVERAGE = "    name: coverage\n    runs-on: ubuntu-latest\n    timeout-minutes: 30\n"
DESCRIPTION_TYPES = "    types: [opened, synchronize, reopened, edited]\n"
DESCRIPTION_NAME = "    name: ${{ (github.base_ref == 'main' || github.ref == 'refs/heads/main') && 'fail before pass' || format('fail before pass for {0}', github.base_ref || github.ref_name) }}\n"
EXACT_IF = "        if: github.base_ref == 'main' || github.ref == 'refs/heads/main'\n"
EXACT_RUN = "        run: '[ \"$BASE\" = main ] || [ \"$REF\" = refs/heads/main ]'\n"
DESCRIPTION_READ = '          gh pr view "$PR_NUMBER" --repo "$GITHUB_REPOSITORY" --json body -q .body > "$RUNNER_TEMP/pr-body"\n'
DESCRIPTION_VERDICT = "      - name: Check that each new test fails on the old code and passes on the new\n"
OTHER_NAME = "    name: advisories\n"
MANY = "${{ matrix.a }}" * 60
MANY_SPACED = "${{ matrix.a }} " * 60
CACHE_STEP = "      - uses: actions/cache@55cc8345863c7cc4c66a329aec7e433d2d1c52a9 # v6.1.0\n        with:\n          path: target/\n          key: test\n"
NODE_CACHE_STEP = "      - uses: actions/setup-node@v6\n        with:\n          cache: npm\n"


def ci(old, new):
    """Return an edit of ci.yml."""
    return {"ci.yml": (old, new)}


def description(old, new):
    """Return an edit of fail-before-pass.yml."""
    return {"fail-before-pass.yml": (old, new)}


def nightly(old, new):
    """Return an edit of nightly-macos.yml."""
    return {"nightly-macos.yml": (old, new)}


def release(old, new):
    """Return an edit of release.yml."""
    return {"release.yml": (old, new)}


def other(old, new):
    """Return an edit of advisories.yml, a workflow that has no expected value."""
    return {"advisories.yml": (old, new)}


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
    ("extra_linux_job", "jobs:\n", "jobs:\n  extra:\n    runs-on: ubuntu-latest\n    steps:\n      - run: echo no\n\n"),
    ("extra_linux_job_named_required", "jobs:\n", "jobs:\n  extra:\n    name: required\n    runs-on: ubuntu-latest\n    steps:\n      - run: echo no\n\n"),
    ("key_twice_in_the_workflow", "permissions:\n  contents: read\n", "permissions: write-all\npermissions:\n  contents: read\n"),
    ("key_twice_in_a_step", TEST_STEP, TEST_STEP.replace("        shell: bash\n", "        shell: cat {0}\n        shell: bash\n")),
]

# Each case: (name, edits). The check must exit 1 on every one.
CASES = [(f"{name}_{case}", {name: (old, new)}) for name in WORKFLOWS for case, old, new in SHARED] + [(f"{name}_removed", {name: None}) for name in check.EXPECTED] + [
    ("ci_filtered_by_path", ci(CI_TYPES, CI_TYPES + "    paths: [src/**]\n")),
    ("ci_run_for_an_edit", ci(CI_TYPES, DESCRIPTION_TYPES)),
    ("ci_coverage_limit_lowered", ci(CI_COVERAGE, CI_COVERAGE.replace("30", "20"))),
    ("ci_not_run_for_a_push_to_a_pull_request", ci(CI_TYPES, "    types: [opened, reopened]\n")),
    ("ci_required_named_alike_for_every_base", ci(CI_NAME, "    name: required\n")),
    ("ci_required_for_a_branch_named_main_in_another_case", ci(EXACT_RUN, "        run: 'true'\n")),
    ("ci_required_with_the_branch_not_compared", ci(EXACT_IF, "        if: false\n")),
    ("ci_required_renamed", ci("&& 'required' ||", "&& 'all tests' ||")),
    ("ci_without_macos", ci(CI_LIST, "        os: [ubuntu-latest]\n")),
    ("ci_without_linux", ci(CI_LIST, "        os: [macos-latest]\n")),
    ("ci_macos_in_a_key_the_runner_does_not_use", ci(CI_LIST, "        os: [ubuntu-latest]\n        runner: [macos-latest]\n")),
    ("ci_runner_named_by_fromjson", ci(CI_LIST, "        os: ${{ fromJSON('[\"ubuntu-latest\", \"macos-latest\"]') }}\n")),
    ("ci_runner_with_an_exclude", ci(CI_LIST, CI_LIST + "        exclude:\n          - os: macos-latest\n")),
    ("ci_without_macos_on_a_push_either", ci(CI_LIST, CI_LIST.replace(CI_EVENT, "github.event_name != 'workflow_dispatch'"))),
    ("ci_without_macos_on_a_run_by_hand_either", ci(CI_LIST, CI_LIST.replace(CI_EVENT, "github.event_name != 'push'"))),
    ("ci_test_job_continues_on_error", ci(CI_TEST, CI_TEST + "    continue-on-error: true\n")),
    ("ci_test_job_skipped", ci(CI_TEST, CI_TEST + "    if: false\n")),
    ("ci_required_without_the_test_job", ci(CI_NEEDS, "needs: [fmt, clippy, ")),
    ("ci_required_skipped_after_a_failure", ci(CI_REQUIRED, "  required:\n" + CI_NAME)),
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
    ("ci_linux_job_renamed_required", ci(CI_LINUX_NAME, "    name: required\n")),
    ("ci_linux_job_named_by_an_expression", ci(CI_LINUX_NAME, "    name: ${{ vars.NAME }}\n")),
    ("ci_linux_job_moved_to_macos_with_the_old_runner_after_it", ci(CI_LINUX_NAME, "    runs-on: macos-latest\n" + CI_LINUX_NAME)),
    ("ci_key_twice_with_a_capital_letter", ci(CI_LINUX_NAME, "    Runs-On: macos-latest\n" + CI_LINUX_NAME)),
    ("ci_key_twice_in_the_test_job", ci(CI_TEST, CI_LIST + "    runs-on: ubuntu-latest\n" + CI_RUNNER)),
    ("nightly_key_twice_in_the_job", nightly("    runs-on: macos-latest\n", "    runs-on: ubuntu-latest\n    runs-on: macos-latest\n")),
    ("release_key_twice_in_the_test_job", release(RELEASE_TESTS, "    runs-on: ubuntu-latest\n" + RELEASE_TESTS)),
    ("description_not_checked_after_an_edit", description(DESCRIPTION_TYPES, CI_TYPES)),
    ("description_not_read_when_the_job_runs", description(DESCRIPTION_READ, "")),
    ("description_check_skipped", description(DESCRIPTION_NAME, DESCRIPTION_NAME + "    if: false\n")),
    ("description_check_continues_on_error", description(DESCRIPTION_NAME, DESCRIPTION_NAME + "    continue-on-error: true\n")),
    ("description_check_without_its_verdict", description(DESCRIPTION_VERDICT, DESCRIPTION_VERDICT + "        continue-on-error: true\n")),
    ("description_check_renamed", description(DESCRIPTION_NAME, "    name: description\n")),
    ("description_check_named_alike_for_every_base", description(DESCRIPTION_NAME, "    name: fail before pass\n")),
    ("description_check_for_a_branch_named_main_in_another_case", description(EXACT_RUN, "        run: 'true'\n")),
    ("description_check_with_the_branch_not_compared", description(EXACT_IF, "        if: false\n")),
    ("description_check_named_required", description(DESCRIPTION_NAME, "    name: required\n")),
    ("description_workflow_with_a_test_job", description("jobs:\n", "jobs:\n  test:\n    runs-on: ubuntu-latest\n    steps:\n      - run: cargo test --locked\n\n")),
    ("description_workflow_with_a_job_named_required", description("jobs:\n", "jobs:\n  extra:\n    name: required\n    runs-on: ubuntu-latest\n    steps:\n      - run: echo no\n\n")),
    ("other_key_twice", other(OTHER_NAME, OTHER_NAME + OTHER_NAME)),
    ("other_job_named_fail_before_pass", other(OTHER_NAME, "    name: fail before pass\n")),
    ("other_job_named_fail_before_pass_with_spaces", other(OTHER_NAME, '    name: " Fail  before pass "\n')),
    ("other_job_named_fail_before_pass_partly_by_an_expression", other(OTHER_NAME, "    name: fail ${{ vars.NAME }} pass\n")),
    ("other_job_named_required", other(OTHER_NAME, "    name: required\n")),
    ("other_job_named_required_with_spaces", other(OTHER_NAME, '    name: " Required "\n')),
    ("other_job_named_by_an_expression", other(OTHER_NAME, "    name: ${{ vars.NAME }}\n")),
    ("other_job_named_partly_by_an_expression", other(OTHER_NAME, "    name: requi${{ vars.NAME }}\n")),
    ("other_job_named_around_an_expression", other(OTHER_NAME, "    name: req${{ 'x' }}ired\n")),
    ("other_job_named_around_two_expressions", other(OTHER_NAME, "    name: r${{ vars.A }}quir${{ vars.B }}d\n")),
    ("other_job_named_between_two_expressions", other(OTHER_NAME, "    name: ${{ vars.A }} required ${{ vars.B }}\n")),
    ("other_job_named_required_and_an_empty_expression", other(OTHER_NAME, "    name: required ${{ vars.NAME }}\n")),
    ("other_job_named_by_an_expression_that_holds_braces", other(OTHER_NAME, "    name: ${{ vars.NAME || '}}' }}\n")),
    ("other_job_named_around_an_expression_that_holds_braces", other(OTHER_NAME, "    name: requ${{ 'it''s }}' }}red\n")),
    ("other_job_named_by_many_expressions", other(OTHER_NAME, "    name: " + MANY + "d\n")),
    ("other_job_named_by_many_expressions_with_spaces", other(OTHER_NAME, "    name: " + MANY_SPACED + "d\n")),
    ("other_job_with_the_id_required", other("  advisories:\n" + OTHER_NAME, "  required:\n")),
    ("other_job_with_the_id_required_and_an_empty_name", other("  advisories:\n" + OTHER_NAME, "  required:\n    name:\n")),
    ("other_job_with_the_id_required_and_the_name_tilde", other("  advisories:\n" + OTHER_NAME, "  required:\n    name: ~\n")),
    ("other_job_with_the_id_required_and_the_name_null", other("  advisories:\n" + OTHER_NAME, "  required:\n    name: null\n")),
    ("other_job_with_the_id_required_and_another_name", other("  advisories:\n" + OTHER_NAME, "  Required:\n" + OTHER_NAME)),
    ("other_job_named_by_a_list", other(OTHER_NAME, "    name: [x]\n")),
    ("other_file_without_jobs", {"extra.yml": b"on: push\n"}),
    ("other_file_with_the_long_extension", {"extra.yaml": b"on: push\njobs:\n  required:\n    runs-on: ubuntu-latest\n"}),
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

# The whole content of a file that is no workflow, by what is wrong with it.
UNREADABLE = {
    "empty": b"",
    "a_list": b"- a\n",
    "not_yaml": b"jobs: [\n",
    "not_utf_8": b"# \xff\n",
    "jobs_without_content": b"on: push\njobs:\n",
    "jobs_as_a_list": b"on: push\njobs:\n  - a\n",
    "job_without_content": b"on: push\njobs:\n  a:\n",
}


class MacosWorkflowChecks(unittest.TestCase):
    def test_unbroken_workflows_pass(self):
        self.assertEqual(run_check({}).returncode, 0)

    def test_a_yaml_comment_passes(self):
        self.assertEqual(run_check(ci("jobs:\n", "jobs:\n  # a comment\n")).returncode, 0)

    def test_another_command_in_a_linux_job_passes(self):
        self.assertEqual(run_check(ci("cargo fmt --check", "cargo fmt --all --check")).returncode, 0)

    def test_only_a_run_for_the_default_branch_passes_as_a_required_check(self):
        for name, workflow in check.REQUIRED.items():
            job = check.parse((GITHUB / "workflows" / workflow).read_text())["jobs"][name.replace(" ", "-")]
            for run, expected in (
                (("push", "", "refs/heads/main"), name),
                (("workflow_dispatch", "", "refs/heads/main"), name),
                (("pull_request", "main", "refs/pull/1/merge"), name),
                (("workflow_dispatch", "", "refs/heads/feat/1-other"), f"{name} for feat/1-other"),
                (("workflow_dispatch", "", "refs/tags/main"), f"{name} for main"),
                (("pull_request", "feat/1-other", "refs/pull/1/merge"), f"{name} for feat/1-other"),
                (("pull_request", "refs/heads/main", "refs/pull/1/merge"), f"{name} for refs/heads/main"),
                (("pull_request", name.replace(" ", "-"), "refs/pull/1/merge"), f"{name} for {name.replace(' ', '-')}"),
            ):
                with self.subTest(check=name, run=run):
                    self.assertEqual((shown(job["name"], *run), refused(job, *run)), (expected, False))
            for branch in ("Main", "MAIN", "maiN"):
                for run in (("pull_request", branch, "refs/pull/1/merge"), ("workflow_dispatch", "", f"refs/heads/{branch}")):
                    with self.subTest(check=name, run=run):
                        self.assertEqual((shown(job["name"], *run), refused(job, *run)), (name, True))

    def test_only_a_pull_request_runs_no_macos_test(self):
        job = check.parse((GITHUB / "workflows" / "ci.yml").read_text())["jobs"]["test"]
        for event, systems in (
            ("pull_request", ["ubuntu-latest"]),
            ("push", ["ubuntu-latest", "macos-latest"]),
            ("workflow_dispatch", ["ubuntu-latest", "macos-latest"]),
        ):
            with self.subTest(event):
                self.assertEqual(value(job["strategy"]["matrix"]["os"][3:-2], event, "main", "refs/heads/main"), systems)

    def test_the_required_job_passes_only_when_every_needed_job_succeeded(self):
        step = check.parse((GITHUB / "workflows" / "ci.yml").read_text())["jobs"]["required"]["steps"][-1]
        for result in ("success", "failure", "cancelled", "skipped"):
            with self.subTest(result):
                env = {**os.environ, "RESULTS": json.dumps(["success", result])}
                run = subprocess.run(["bash", "-e", "-c", step["run"]], env=env, capture_output=True)
                self.assertEqual(run.returncode == 0, result == "success")

    def test_each_required_check_is_posted_by_its_workflow_alone(self):
        posted = {name: [] for name in check.REQUIRED}
        for path in sorted((GITHUB / "workflows").glob("*.y*ml")):
            for job_id, job in check.parse(path.read_text())["jobs"].items():
                name = job.get("name", job_id)
                if "matrix." not in name:
                    posted.setdefault(shown(name, "pull_request", "main", "refs/pull/1/merge"), []).append(path.name)
        self.assertEqual({name: posted[name] for name in check.REQUIRED}, {name: [workflow] for name, workflow in check.REQUIRED.items()})

    def test_names_that_cannot_read_required_pass(self):
        for name in ("${{ matrix.a }} tests ${{ matrix.b }}", "required (${{ matrix.part }})", "${{ '}}' }} tests ${{ '}}' }}", MANY + "x", MANY_SPACED + "x"):
            with self.subTest(name):
                self.assertEqual(run_check(other(OTHER_NAME, f"    name: {name}\n")).returncode, 0)

    def test_expected_value_refuses_a_key_written_twice(self):
        with self.assertRaises(check.yaml.YAMLError):
            check.parse("ci.yml: {jobs: {a: 1, a: 2}}")

    def test_every_broken_workflow_fails(self):
        for name, edits in CASES:
            with self.subTest(name):
                result = run_check(edits)
                self.assertEqual(result.returncode, 1)
                self.assertIn(*edits, result.stdout)

    def test_a_file_that_is_no_workflow_is_reported_in_one_line(self):
        for name in (*check.EXPECTED, "extra.yml"):
            for case, content in UNREADABLE.items():
                with self.subTest(f"{name}_{case}"):
                    result = run_check({name: content})
                    self.assertEqual(result.returncode, 1)
                    self.assertRegex(result.stdout, rf"\A{name}: .+\n\Z")

    def test_a_file_that_takes_too_long_is_reported_and_the_next_one_is_judged(self):
        slow = "on: push\njobs:\n  a:\n    name: " + "${{ " * 20000 + "\n"
        result = run_check({"extra1.yml": slow.encode(), "extra2.yml": b"on: push\njobs:\n  required:\n    name: a\n"}, seconds=1)
        self.assertEqual(result.returncode, 1)
        self.assertRegex(result.stdout, r"\Aextra1.yml: .+ longer than 1 seconds\nextra2.yml: the job required .+\n\Z")

    def test_every_single_difference_is_noticed_but_a_new_key_in_a_linux_job(self):
        for name in check.EXPECTED:
            workflow = check.compared(name, check.parse((GITHUB / "workflows" / name).read_text()))
            jobs = workflow["jobs"]
            allowed = [{**workflow, "jobs": {**jobs, job_id: {**job, "unknown": {}}}} for job_id, job in jobs.items() if "steps" not in job and job.get("runs-on") == "ubuntu-latest"]
            with self.subTest(name):
                self.assertEqual([variant for variant in variants(workflow) if not check.differences(name, variant)], allowed)


if __name__ == "__main__":
    unittest.main()
