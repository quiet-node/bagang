#!/usr/bin/env python3
"""Check that the macOS tests run where ADR-0026 decision 22 puts them.

No job of ci.yml runs on macOS for a pull request. The nightly workflow runs on macOS on a schedule and by hand, with the same test commands as the old macOS pull request job. The release workflow runs the tests and the tests of the local hooks in a macOS job of its own, and its build job needs that job, runs no tests, and runs whatever the outcome of that job. The workflows are read as YAML, so a comment or a display name cannot satisfy a check.
"""
import sys
from pathlib import Path

import yaml

WORKFLOWS = Path(__file__).resolve().parents[1] / "workflows"
TEST_COMMANDS = ("cargo test --locked", "ignored with no reason", "test-hooks.sh")


def load(name):
    """Return the parsed workflow `name`; PyYAML reads the key `on` as True, so map it back."""
    data = yaml.safe_load((WORKFLOWS / name).read_text())
    if True in data:
        data["on"] = data.pop(True)
    return data


def runs(job):
    """Return the text of every `run` step of `job`."""
    return "\n".join(step.get("run", "") for step in job.get("steps", []))


def runner_values(job):
    """Return every runner the job can use: its `runs-on` and every `os` of its matrix."""
    values = [str(job.get("runs-on", ""))]
    matrix = job.get("strategy", {}).get("matrix", {})
    for key, value in matrix.items():
        if key == "include":
            for entry in value:
                values.append(str(entry.get("os", "")))
        elif key == "os":
            values.extend(str(item) for item in value)
    return values


def problems():
    """Return one message for each rule the workflows break."""
    ci = load("ci.yml")["jobs"]
    release = load("release.yml")["jobs"]
    nightly = load("nightly-macos.yml")
    found = []
    for name, job in ci.items():
        if any("macos" in value for value in runner_values(job)):
            found.append(f"ci.yml job {name} runs on macOS")
    triggers = nightly.get("on", {})
    if not triggers.get("schedule") or "workflow_dispatch" not in triggers:
        found.append("nightly-macos.yml does not run on a schedule and by hand")
    for name, job in nightly.get("jobs", {}).items():
        if runner_values(job) != ["macos-latest"]:
            found.append(f"nightly-macos.yml job {name} does not run on macos-latest")
        if job.get("continue-on-error"):
            found.append(f"nightly-macos.yml job {name} continues on error")
        for command in TEST_COMMANDS:
            if command not in runs(job):
                found.append(f"nightly-macos.yml job {name} does not run {command}")
    tests = release.get("macos-tests", {})
    build = release.get("build", {})
    if runner_values(tests) != ["macos-latest"]:
        found.append("release.yml macos-tests does not run on macos-latest")
    if tests.get("continue-on-error"):
        found.append("release.yml macos-tests continues on error")
    for command in TEST_COMMANDS:
        if command not in runs(tests):
            found.append(f"release.yml macos-tests does not run {command}")
    needs = build.get("needs", [])
    if "macos-tests" not in ([needs] if isinstance(needs, str) else needs):
        found.append("release.yml build does not need macos-tests")
    if any(word in str(build.get("if", "")) for word in ("always()", "failure()", "cancelled()")):
        found.append("release.yml build runs whatever the outcome of its needs")
    if build.get("continue-on-error"):
        found.append("release.yml build continues on error")
    if "cargo test" in runs(build):
        found.append("release.yml build runs tests")
    return found


if __name__ == "__main__":
    failures = problems()
    print("\n".join(failures) if failures else "ok")
    sys.exit(1 if failures else 0)
