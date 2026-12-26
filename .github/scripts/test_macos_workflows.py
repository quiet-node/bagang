#!/usr/bin/env python3
"""Check that the macOS tests run where ADR-0026 decision 22 puts them.

The `test` job of ci.yml runs on Linux and on macOS for every pull request; it has no `if` and does not continue on error. The `required` job needs it, runs with `always()`, does not continue on error, and fails unless every needed job succeeded. Any other ci.yml job on macOS is also in the needs of `required` and does not continue on error. A runner that the check cannot read, such as one named by `fromJSON` in the runner or anywhere in its matrix, is a problem, so no macOS job hides behind it. The nightly workflow runs on macOS on a schedule and by hand, in at least one job. The release workflow runs the tests and the tests of the local hooks in a macOS job of its own that uses no cache. Its build job needs that job, runs no tests, and has no `if` other than `success()`, so it never runs when that job fails. Everywhere, a command that a rule asks for counts only when it is a command of a step that is not skipped and does not continue on error; a command in a shell comment does not count. The workflows are read as YAML, so a YAML comment or a display name cannot satisfy a check.
"""
import re
import sys
from pathlib import Path

import yaml

WORKFLOWS = Path(__file__).resolve().parents[1] / "workflows"
LINUX = "ubuntu-latest"
MACOS = "macos-latest"
# One pattern per command, matched against a line of a `run` block after its comments are removed.
TEST_COMMANDS = {
    "cargo test --locked": re.compile(r"^\s*cargo test --locked -- "),
    "the refusal of a test ignored with no reason": re.compile(r"grep -E '.*ignored\$'"),
    "test-hooks.sh": re.compile(r"^\s*bash \.claude/hooks/test-hooks\.sh\s*$"),
}
VERDICT = re.compile(r"\bjq -e 'all\(\. == \"success\"\)'")
MATRIX_RUNNER = re.compile(r"\$\{\{\s*matrix\.(\w+)\s*\}\}")


def load(name):
    """Return the parsed workflow `name`; PyYAML reads the key `on` as True, so map it back."""
    data = yaml.safe_load((WORKFLOWS / name).read_text())
    if True in data:
        data["on"] = data.pop(True)
    return data


def code_lines(step):
    """Return the lines of the `run` block of `step` that are commands: no comment line, no trailing comment."""
    lines = []
    for line in str(step.get("run", "")).splitlines():
        line = re.sub(r"\s#.*$", "", line)
        if line.strip() and not line.strip().startswith("#"):
            lines.append(line)
    return lines


def runs_command(job, pattern):
    """Return True when a step of `job` that is not skipped and does not continue on error has a command matching `pattern`."""
    for step in job.get("steps", []):
        if "if" in step or step.get("continue-on-error"):
            continue
        if any(pattern.search(line) for line in code_lines(step)):
            return True
    return False


def condition(job, default):
    """Return the `if` of `job` without its `${{ }}`, or `default` when it has none."""
    return re.sub(r"^\$\{\{(.*)\}\}$", r"\1", str(job.get("if", default)).strip()).strip()


def runners(job):
    """Return the list of runners of `job`, or None when it cannot be read.

    `runs-on` is a literal, or `${{ matrix.<key> }}` with a list at `<key>` and `include` entries; an `exclude`, an expression such as `fromJSON` for the runner, the matrix, the list or `include`, or a value that is not text cannot be read.
    """
    runs_on = job.get("runs-on")
    if not isinstance(runs_on, str):
        return None
    found = MATRIX_RUNNER.fullmatch(runs_on.strip())
    if not found:
        return None if "${{" in runs_on else [runs_on]
    matrix = job.get("strategy", {}).get("matrix", {})
    if not isinstance(matrix, dict) or "exclude" in matrix:
        return None
    key = found.group(1)
    values = matrix.get(key)
    include = matrix.get("include", [])
    if not isinstance(values, list) or not isinstance(include, list):
        return None
    for entry in include:
        if key in entry:
            values = values + [entry[key]]
    if not all(isinstance(value, str) and "${{" not in value for value in values):
        return None
    return values


def needs_of(job):
    """Return the names of the jobs that `job` needs."""
    needs = job.get("needs", [])
    return [needs] if isinstance(needs, str) else list(needs)


def check_tests(where, job, found):
    """Add a message to `found` for each test command that `job` of the workflow `where` does not run."""
    for label, pattern in TEST_COMMANDS.items():
        if not runs_command(job, pattern):
            found.append(f"{where} does not run {label}")


def check_ci(found):
    """Check the jobs of ci.yml."""
    jobs = load("ci.yml")["jobs"]
    test = jobs.get("test", {})
    required = jobs.get("required", {})
    on_test = runners(test)
    if on_test is None:
        found.append("ci.yml job test has a runner that the check cannot read")
    else:
        for runner in (LINUX, MACOS):
            if runner not in on_test:
                found.append(f"ci.yml job test does not run on {runner}")
    if "if" in test or test.get("continue-on-error"):
        found.append("ci.yml job test can be skipped or continues on error")
    check_tests("ci.yml job test", test, found)
    if "test" not in needs_of(required):
        found.append("ci.yml job required does not need test")
    if condition(required, "") != "always()" or required.get("continue-on-error"):
        found.append("ci.yml job required does not always run or continues on error")
    if not runs_command(required, VERDICT):
        found.append("ci.yml job required does not fail unless every needed job succeeded")
    for name, job in jobs.items():
        if name == "test":
            continue
        on = runners(job)
        if on is None:
            found.append(f"ci.yml job {name} has a runner that the check cannot read")
        elif any("macos" in runner.lower() for runner in on):
            if name not in needs_of(required):
                found.append(f"ci.yml job {name} runs on macOS and is not needed by required")
            if job.get("continue-on-error"):
                found.append(f"ci.yml job {name} runs on macOS and continues on error")


def check_nightly(found):
    """Check nightly-macos.yml."""
    nightly = load("nightly-macos.yml")
    triggers = nightly.get("on", {})
    if not triggers.get("schedule") or "workflow_dispatch" not in triggers:
        found.append("nightly-macos.yml does not run on a schedule and by hand")
    if not nightly.get("jobs"):
        found.append("nightly-macos.yml has no job")
    for name, job in nightly.get("jobs", {}).items():
        if runners(job) != [MACOS]:
            found.append(f"nightly-macos.yml job {name} does not run on {MACOS}")
        if job.get("continue-on-error") or "if" in job:
            found.append(f"nightly-macos.yml job {name} continues on error or can be skipped")
        check_tests(f"nightly-macos.yml job {name}", job, found)


def check_release(found):
    """Check release.yml."""
    release = load("release.yml")["jobs"]
    tests = release.get("macos-tests", {})
    build = release.get("build", {})
    if runners(tests) != [MACOS]:
        found.append(f"release.yml macos-tests does not run on {MACOS}")
    if tests.get("continue-on-error") or "if" in tests:
        found.append("release.yml macos-tests continues on error or can be skipped")
    if any("cache" in str(step.get("uses", "")).lower() for step in tests.get("steps", [])):
        found.append("release.yml macos-tests uses a cache")
    check_tests("release.yml macos-tests", tests, found)
    if "macos-tests" not in needs_of(build):
        found.append("release.yml build does not need macos-tests")
    if condition(build, "success()") != "success()":
        found.append("release.yml build has an if other than success(), so it can run when macos-tests fails")
    if build.get("continue-on-error"):
        found.append("release.yml build continues on error")
    if "cargo test" in "\n".join(step.get("run", "") for step in build.get("steps", [])):
        found.append("release.yml build runs tests")


def problems():
    """Return one message for each rule the workflows break."""
    found = []
    check_ci(found)
    check_nightly(found)
    check_release(found)
    return found


if __name__ == "__main__":
    failures = problems()
    print("\n".join(failures) if failures else "ok")
    sys.exit(1 if failures else 0)
