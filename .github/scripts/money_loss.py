#!/usr/bin/env python3
"""Keep a skipped money check tied to an open money-loss ticket (ADR-0026 decision 29).

Usage:
  money_loss.py exemptions ROOT...
  money_loss.py open

`exemptions` finds every call of `exempt_until_fixed(<issue>, ...)` in the Rust files
under each ROOT, and fails when the issue is not open with the label `money-loss`, when
it does not exist, or when the call has no integer literal as its first argument. A call
may wrap onto the next line, so the search runs over the whole file. The helper's own
file `src/testing.rs` and the folder `src/testing/` are left out: their tests cite
numbers that name no ticket. A `//` comment is not code and is not searched.

`open` fails while any issue is open with the label `money-loss`, and names each one.
The release workflow runs it before anything is built (ADR-0026 decision 29).

ROOT is a folder relative to the working directory, which is the repository root. Both ask GitHub through the `gh` program found on PATH, for the repository named by
`GH_REPO` and with the token in `GH_TOKEN`.

Exit codes: 0 when the check passes, 1 when it fails (each cause is named), 2 when the
check could not run: bad arguments, an unreadable file, or an answer from `gh` that is
not an issue or a missing issue.
"""

import json
import re
import subprocess
import sys
from pathlib import Path

LABEL = "money-loss"
HELPER_FILE = Path("src/testing.rs")
HELPER_DIR = Path("src/testing")
CALL = re.compile(r"\bexempt_until_fixed\s*\(\s*([0-9]+)?(\s*,)?")
MISSING = "Could not resolve to an issue"


class CannotRun(Exception):
    """The check could not run; the text says why."""


def is_helper_source(path):
    """Return True for the helper's own file and the files under its folder."""
    return path == HELPER_FILE or HELPER_DIR in path.parents


def strip_comments(text):
    """Blank each `//` comment, keeping the line breaks so line numbers stay right."""
    return re.sub(r"//[^\n]*", "", text)


def find_calls(roots):
    """Return ([(issue, path, line)], [(path, line)]): calls with an integer literal, and calls without one."""
    cited = []
    literal_missing = []
    for root in roots:
        base = Path(root)
        if not base.is_dir():
            raise CannotRun(f"{root} is not a folder")
        for path in sorted(base.rglob("*.rs")):
            if is_helper_source(path):
                continue
            try:
                text = strip_comments(path.read_text(encoding="utf-8"))
            except (OSError, UnicodeDecodeError) as error:
                raise CannotRun(f"cannot read {path}: {error}")
            for match in CALL.finditer(text):
                line = text.count("\n", 0, match.start()) + 1
                if match.group(1) and match.group(2):
                    cited.append((int(match.group(1)), path, line))
                else:
                    literal_missing.append((path, line))
    return cited, literal_missing


def gh(*args):
    """Run `gh` and return (exit code, standard output, standard error)."""
    try:
        done = subprocess.run(["gh", *args], capture_output=True, text=True)
    except OSError as error:
        raise CannotRun(f"cannot run gh: {error}")
    return done.returncode, done.stdout, done.stderr


def issue_problem(number):
    """Return why an issue cannot be cited, or None when it is open with the money-loss label."""
    code, out, err = gh("issue", "view", str(number), "--json", "state,labels")
    if code != 0:
        if MISSING in err:
            return "does not exist"
        raise CannotRun(f"gh issue view {number} failed: {err.strip()}")
    try:
        issue = json.loads(out)
        state = issue["state"]
        names = [label["name"] for label in issue["labels"]]
    except (ValueError, KeyError, TypeError):
        raise CannotRun(f"gh issue view {number} gave an answer that is not an issue: {out.strip()}")
    if state != "OPEN":
        return f"is not open (state {state})"
    if LABEL not in names:
        return f"does not carry the label {LABEL}"
    return None


def check_exemptions(roots):
    """Return the failure lines for every exemption that does not cite an open money-loss ticket."""
    cited, literal_missing = find_calls(roots)
    failures = [
        f"{path}:{line}: exempt_until_fixed has no integer literal as its first argument."
        for path, line in literal_missing
    ]
    problems = {}
    for number, path, line in cited:
        if number not in problems:
            problems[number] = issue_problem(number)
        if problems[number]:
            failures.append(f"{path}:{line}: exempt_until_fixed cites issue #{number}, which {problems[number]}.")
    print(f"Checked {len(cited) + len(literal_missing)} exemption(s).")
    return failures


def check_open():
    """Return the failure lines for every open money-loss issue."""
    code, out, err = gh("issue", "list", "--label", LABEL, "--state", "open", "--limit", "1000", "--json", "number")
    if code != 0:
        raise CannotRun(f"gh issue list failed: {err.strip()}")
    try:
        numbers = sorted(issue["number"] for issue in json.loads(out))
    except (ValueError, KeyError, TypeError):
        raise CannotRun(f"gh issue list gave an answer that is not a list of issues: {out.strip()}")
    if numbers:
        listed = ", ".join(f"#{number}" for number in numbers)
        return [f"No release while a money-loss issue is open: {listed}."]
    print(f"No issue with the label {LABEL} is open.")
    return []


def main(argv):
    try:
        if len(argv) >= 3 and argv[1] == "exemptions":
            failures = check_exemptions(argv[2:])
        elif len(argv) == 2 and argv[1] == "open":
            failures = check_open()
        else:
            raise CannotRun("usage: money_loss.py exemptions ROOT... | money_loss.py open")
    except CannotRun as error:
        print(f"::error::The money-loss check could not run: {error}")
        return 2
    for failure in failures:
        print(f"::error::{failure}")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
