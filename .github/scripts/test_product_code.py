#!/usr/bin/env python3
"""Run the step that picks the systems of the tests job, and the step of the `required` job, as ci.yml has them.

Usage: test_product_code.py

The first step runs with bash in throwaway repositories, one for each set of changed
paths, and the test compares the systems it picks. The second runs with the results the
needed jobs can have, and the test checks that only success in every job passes.
"""

import json
import os
import subprocess
import sys
import tempfile
from pathlib import Path

from test_mutants_job import git, step_script

PICK_STEP = "Pick the systems the tests run on"
REQUIRED_STEP = "Fail unless every needed job succeeded"
LINUX = ["ubuntu-latest"]
BOTH = ["ubuntu-latest", "macos-latest"]

# Each case: the paths a pull request changes, and the systems its tests run on.
PATH_CASES = [
    (["docs/decisions/0021-gates.md", "README.md", "CONTRIBUTING.md", "SECURITY.md", "CLAUDE.md"], LINUX),
    ([".github/workflows/ci.yml", ".github/required-tests.txt", "clippy.toml", "deny.toml"], LINUX),
    ([".claude/skills/rust-standards/SKILL.md", ".claude/settings.json", ".claude/keel.toml"], LINUX),
    (["docs/a.md", "src/money.rs"], BOTH),
    (["tests/engine/main.rs"], BOTH),
    (["Cargo.toml"], BOTH),
    (["Cargo.lock"], BOTH),
    (["rust-toolchain.toml"], BOTH),
    ([".cargo/config.toml"], BOTH),
    ([".claude/hooks/stop-checks.sh"], BOTH),
    (["install.sh"], BOTH),
    (["skills/bagang/SKILL.md"], BOTH),
    (["docs/build.rs"], BOTH),
    (["src/docs/a.md"], BOTH),
    (["src/README.md"], BOTH),
    (["docs/a.md\nsrc.md"], BOTH),
    (["a-new-file"], BOTH),
    ([], BOTH),
]


def pick(repo, event, base, head):
    """Run the pick step in repo and return its exit code and the systems it wrote, or None when it wrote none."""
    with tempfile.TemporaryDirectory() as tmp:
        output = Path(tmp) / "output"
        output.write_text("")
        result = subprocess.run(
            ["bash", "-e", "-c", step_script(PICK_STEP)], cwd=repo, capture_output=True, text=True,
            env={**os.environ, "EVENT": event, "PR_BASE": base, "PR_HEAD": head,
                 "RUNNER_TEMP": tmp, "GITHUB_OUTPUT": str(output)},
        )
        written = output.read_text()
    return result.returncode, json.loads(written.removeprefix("test-os=")) if written else None


def commit(repo, paths, text):
    """Write text to each path, commit, and return the commit's hash."""
    for path in paths:
        (repo / path).parent.mkdir(parents=True, exist_ok=True)
        (repo / path).write_text(text)
    git(repo, "add", "-A")
    git(repo, "commit", "-q", "--allow-empty", "-m", "change")
    return git(repo, "rev-parse", "HEAD").strip()


def pick_cases():
    """Yield (name, passed, detail) for the pick step."""
    for paths, want in PATH_CASES:
        with tempfile.TemporaryDirectory() as repo:
            repo = Path(repo)
            git(repo, "init", "-q", "-b", "main")
            base = commit(repo, ["src/old.rs"], "old")
            head = commit(repo, paths, "new")
            got = pick(repo, "pull_request", base, head)
            yield f"a change to {paths} runs on {want}", got == (0, want), got
    with tempfile.TemporaryDirectory() as repo:
        repo = Path(repo)
        git(repo, "init", "-q", "-b", "main")
        start = commit(repo, ["src/old.rs"], "old")
        main = commit(repo, ["src/other.rs"], "main moves on")
        git(repo, "checkout", "-q", "-b", "pr", start)
        docs = commit(repo, ["docs/a.md"], "text")
        got = pick(repo, "pull_request", main, docs)
        yield "product code that only main changed does not count", got == (0, LINUX), got
        git(repo, "mv", "src/old.rs", "docs/old.md")
        moved = commit(repo, [], "")
        got = pick(repo, "pull_request", start, moved)
        yield "a source file moved into docs counts as product code", got == (0, BOTH), got
        for event in ("push", "workflow_dispatch"):
            got = pick(repo, event, "", "")
            yield f"a {event} run uses both systems", got == (0, BOTH), got
        got = pick(repo, "pull_request", "0" * 40, docs)
        yield "a base that cannot be read fails the step", got[0] != 0 and got[1] is None, got


def required_cases():
    """Yield (name, passed, detail) for the step of the `required` job."""
    for result in ("success", "failure", "cancelled", "skipped"):
        run = subprocess.run(
            ["bash", "-e", "-c", step_script(REQUIRED_STEP)], capture_output=True, text=True,
            env={**os.environ, "RESULTS": json.dumps(["success", result, "success"])},
        )
        yield f"a needed job that ends as {result}", (run.returncode == 0) == (result == "success"), run.returncode


def main():
    """Run every case, print the ones that fail, and return the exit code."""
    failed = 0
    for name, passed, detail in (*pick_cases(), *required_cases()):
        print(f"{'ok' if passed else 'FAILED'}: {name}")
        if not passed:
            failed += 1
            print(f"  got {detail}")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
