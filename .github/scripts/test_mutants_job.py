#!/usr/bin/env python3
"""Run the steps of the `mutants` job in ci.yml against throwaway repositories and a stub cargo-mutants.

Usage: test_mutants_job.py

The test reads the `run:` text of two steps of `.github/workflows/ci.yml`, "List what
the pull request changes in money and matching files" and "Mutate the changed lines and
list the survivors", and runs it with bash, as the job does. The diff step runs in a
repository whose head is a merge commit, as the checkout of a `pull_request` event is,
and the test checks that the diff it writes matches the checked-out files line by line,
the way cargo-mutants reads it. The mutate step runs with a stub `cargo` that exits with
a chosen code, and the test checks the summary for each code.
"""

import os
import re
import stat
import subprocess
import sys
import tempfile
from pathlib import Path

CI = Path(__file__).resolve().parents[1] / "workflows" / "ci.yml"
DIFF_STEP = "List what the pull request changes in money and matching files"
MUTATE_STEP = "Mutate the changed lines and list the survivors"
INDENT = 10


def step_script(name):
    """Return the `run:` text of the step called name, with its indentation removed."""
    lines = CI.read_text().split("\n")
    start = next(i for i, line in enumerate(lines) if line.strip() == f"- name: {name}")
    run = next(i for i in range(start, len(lines)) if lines[i].strip() == "run: |")
    body = []
    for line in lines[run + 1 :]:
        if line.strip() and len(line) - len(line.lstrip()) < INDENT:
            break
        body.append(line[INDENT:])
    return "\n".join(body) + "\n"


def git(repo, *args):
    """Run git in repo with a fixed identity and return its standard output."""
    return subprocess.run(
        ["git", "-C", str(repo), "-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false", *args],
        capture_output=True, text=True, check=True,
    ).stdout


def numbered(count, label):
    """Return a file of count lines, each named by label and its number."""
    return "".join(f"// {label} line {n}\n" for n in range(1, count + 1))


def merge_commit_repo(tmp, path, base_text, main_text, pr_text):
    """Build base, a pull request branch, a base branch that moved on, and a merge commit of the two.

    The repository is left checked out on the merge commit, as the job's checkout is.
    Return the base and head hashes that the event names.
    """
    repo = Path(tmp) / "repo"
    (repo / path).parent.mkdir(parents=True)
    git(repo.parent, "init", "-q", "-b", "main", str(repo))
    for text, branch in ((base_text, None), (pr_text, "pr")):
        if branch:
            git(repo, "checkout", "-q", "-b", branch, "main")
        (repo / path).write_text(text)
        git(repo, "add", "-A")
        git(repo, "commit", "-q", "-m", "change")
    git(repo, "checkout", "-q", "main")
    (repo / path).write_text(main_text)
    git(repo, "add", "-A")
    git(repo, "commit", "-q", "-m", "main moves on")
    base = git(repo, "rev-parse", "main").strip()
    head = git(repo, "rev-parse", "pr").strip()
    git(repo, "checkout", "-q", "-b", "merge", "main")
    git(repo, "merge", "-q", "--no-ff", "-m", "merge", "pr")
    return repo, base, head


def run_diff_step(repo, base, head, tmp):
    """Run the diff step and return its output file text, the diff it wrote, and its printed output."""
    runner_temp = Path(tmp) / "runner"
    runner_temp.mkdir()
    output = Path(tmp) / "github-output"
    output.write_text("")
    result = subprocess.run(
        ["bash", "-e", "-c", step_script(DIFF_STEP)], cwd=repo, capture_output=True, text=True,
        env={**os.environ, "PR_BASE": base, "PR_HEAD": head, "RUNNER_TEMP": str(runner_temp), "GITHUB_OUTPUT": str(output)},
    )
    diff = runner_temp / "mutants.diff"
    return output.read_text(), diff.read_text() if diff.exists() else "", result.stdout + result.stderr


def mismatched_hunks(repo, diff):
    """Return the hunks of diff whose new-side lines are not the lines of the file at that position."""
    bad, path, lines = [], None, []
    hunks = re.split(r"(?m)^(?=@@ )", diff)
    for chunk in hunks:
        header = re.match(r"@@ -\d+(?:,\d+)? \+(\d+)(?:,\d+)? @@", chunk)
        if not header:
            found = re.search(r"(?m)^\+\+\+ b/(.+)$", chunk)
            if found:
                path = found.group(1)
                lines = (repo / path).read_text().split("\n")
            continue
        start = int(header.group(1))
        new_side = [l[1:] for l in chunk.split("\n")[1:] if l.startswith((" ", "+"))]
        if lines[start - 1 : start - 1 + len(new_side)] != new_side:
            bad.append(f"{path} at line {start}")
    return bad


def run_mutate_step(rc, missed, tmp, timeouts="", ran=True, shard="1"):
    """Run the mutate step with a stub cargo that exits with rc, and return the step's exit code, its summary, and the commands it ran.

    `ulimit` is a stub too, because macOS refuses to set the limit that Linux sets.
    """
    work = Path(tmp) / "work"
    stubs = Path(tmp) / "stubs"
    work.mkdir()
    stubs.mkdir()
    (stubs / "timeout").write_text('#!/bin/sh\nshift\nexec "$@"\n')
    commands = Path(tmp) / "commands"
    writes = f"echo \"cargo $*\" >> '{commands}'\n"
    if ran:
        writes += "mkdir -p mutants.out\necho '{}' > mutants.out/outcomes.json\n"
    if missed:
        writes += f"mkdir -p mutants.out\nprintf '%s\\n' '{missed}' > mutants.out/missed.txt\n"
    if timeouts:
        writes += f"mkdir -p mutants.out\nprintf '%s\\n' '{timeouts}' > mutants.out/timeout.txt\n"
    (stubs / "cargo").write_text(f"#!/bin/sh\n{writes}exit {rc}\n")
    for name in ("timeout", "cargo"):
        (stubs / name).chmod(stubs.joinpath(name).stat().st_mode | stat.S_IXUSR)
    summary = Path(tmp) / "summary"
    summary.write_text("")
    runner_temp = Path(tmp) / "runner"
    runner_temp.mkdir()
    (runner_temp / "mutants.diff").write_text("")
    result = subprocess.run(
        ["bash", "-e", "-c", f"ulimit() {{ echo \"ulimit $*\" >> '{commands}'; }}\n{step_script(MUTATE_STEP)}"], cwd=work, capture_output=True, text=True,
        env={**os.environ, "PATH": f"{stubs}:{os.environ['PATH']}", "RUNNER_TEMP": str(runner_temp),
             "GITHUB_STEP_SUMMARY": str(summary), "SHARD": shard},
    )
    return result.returncode, summary.read_text(), commands.read_text().splitlines()


# One file and one file under the directory for every path of the diff step's pathspec.
MUTATED_PATHS = (
    "src/money.rs", "src/money/cents.rs",
    "src/bank_text.rs", "src/bank_text/clean.rs",
    "src/import/csv.rs",
    "src/plaid/transactions.rs", "src/plaid/transactions/map.rs",
    "src/storage/imports.rs", "src/storage/imports/run.rs",
    "src/storage/duplicates.rs", "src/storage/duplicates/key.rs",
    "src/storage/overview.rs", "src/storage/overview/total.rs",
    "src/storage/sync.rs", "src/storage/sync/helpers.rs",
)


def diff_cases():
    """Yield (name, passed, detail) for the diff step."""
    base = numbered(12, "base")
    main = numbered(2, "main") + base
    lines = base.split("\n")
    pr = "\n".join(lines[:9] + ["pub fn is_large() {}", ""] + lines[9:])
    with tempfile.TemporaryDirectory() as tmp:
        repo, b, h = merge_commit_repo(tmp, "src/money.rs", base, main, pr)
        out, diff, printed = run_diff_step(repo, b, h, tmp)
        yield ("a money file changed on the pull request and above it on main: any=true", "any=true" in out, printed)
        bad = mismatched_hunks(repo, diff)
        yield ("the diff matches the merge commit's files line by line", bool(diff) and not bad, f"{bad}\n{diff}")
    for path in MUTATED_PATHS:
        with tempfile.TemporaryDirectory() as tmp:
            repo, b, h = merge_commit_repo(tmp, path, base, main, pr)
            out, _, printed = run_diff_step(repo, b, h, tmp)
            yield (f"a change to {path} is mutated", "any=true" in out, printed)
    for path in ("src/storage/sync/tests.rs", "src/server/mod.rs", "README.md"):
        with tempfile.TemporaryDirectory() as tmp:
            repo, b, h = merge_commit_repo(tmp, path, base, main, pr)
            out, _, printed = run_diff_step(repo, b, h, tmp)
            yield (f"a change to {path} is not mutated", "any=true" not in out, printed)


# Each case: stub exit code, survivors the stub writes, text the summary must hold, text it must not hold, timeouts the stub writes, whether the stub ran any mutant (cargo-mutants writes mutants.out/outcomes.json only then).
MUTATE_CASES = [
    (0, "", ["exit code: 0", "No survivor."], []),
    (2, "src/money.rs:63:9: replace Cents::is_large -> bool with true", ["exit code: 2", "src/money.rs:63:9"], ["No survivor."]),
    (3, "", ["exit code: 3", "No survivor."], ["did not finish", "No verdict"], "src/money.rs:70:5: replace Cents::negate -> Cents with Default::default()"),
    (3, "", ["Timeouts:", "src/money.rs:70:5"], [], "src/money.rs:70:5: replace Cents::negate -> Cents with Default::default()"),
    (0, "", ["exit code: 0", "No mutant was generated for this part of the changed lines."], ["No survivor."], "", False),
    (1, "", ["exit code: 1"], ["No survivor."]),
    (4, "", ["exit code: 4"], ["No survivor."]),
    (5, "", ["exit code: 5", "does not match the source"], ["No survivor."]),
    (6, "", ["exit code: 6", "could not be parsed"], ["No survivor."]),
    (70, "", ["exit code: 70", "internal error"], ["No survivor."]),
    (124, "", ["exit code: 124"], ["No survivor."]),
]


def mutate_cases():
    """Yield (name, passed, detail) for the mutate step."""
    for rc, missed, holds, lacks, *timeouts in MUTATE_CASES:
        with tempfile.TemporaryDirectory() as tmp:
            code, summary, _ = run_mutate_step(rc, missed, tmp, *timeouts)
        ok = code == 0 and all(t in summary for t in holds) and not any(t in summary for t in lacks)
        yield (f"cargo-mutants exit code {rc}: the step ends 0 and the summary says what happened", ok, f"exit {code}\n{summary}")
    for shard in ("1", "2", "3"):
        with tempfile.TemporaryDirectory() as tmp:
            _, summary, commands = run_mutate_step(0, "", tmp, shard=shard)
        ok = (
            len(commands) == 2 and commands[0].startswith("ulimit -v ")
            and f"--shard {int(shard) - 1}/3 " in commands[1] and "--timeout-multiplier 2" in commands[1]
            and f"{shard} of 3" in summary
        )
        yield (f"runner {shard} of 3 caps the memory first, then tests its own share of the planted bugs", ok, f"{commands}\n{summary}")


def main():
    failures = total = 0
    for name, ok, detail in [*diff_cases(), *mutate_cases()]:
        total += 1
        print(f"{'ok' if ok else 'FAIL':4} {name}")
        if not ok:
            failures += 1
            print(detail)
    print(f"{total - failures} of {total} cases passed.")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
