#!/usr/bin/env python3
"""Keep a skipped money check tied to an open money-loss ticket (ADR-0026 decision 29).

Usage:
  money_loss.py exemptions
  money_loss.py open

`exemptions` reads every file of the repository that git lists (tracked, or new and not ignored),
whatever its kind, its folder or the `cfg` it sits behind, so a file that `mod`, `#[path]` or
`include!` reaches is read however it is reached. It runs nothing from the repository: no cargo,
no build script, no proc macro, so the code under check cannot change what the check sees. In a
`.rs` file it finds each call of `exempt_until_fixed(<issue>, ...)` and fails when the issue is
not open with the label `money-loss`, when it does not exist, is a pull request, or when the
call has no integer literal as its first argument. A call may wrap onto the next line, or name
its path (`testing::exempt_until_fixed(`). Comments (line, and block comments that nest) are
not code; a small scanner tells them from string, raw string and character literals. The name
may appear without a call only in a `use` line, never inside a literal, where generated code
would carry it, and never renamed with `as`, so the helper cannot be called under another name.
The helper's file `src/testing.rs` and its own tests in `src/testing/tests.rs` are left out:
those tests cite numbers that name no ticket. Any other file that names the helper fails,
unless it is one of the harness files in `PROSE`, which describe the check: `include!` accepts
a file of any name, and a pull request that changes a harness file changes nothing else
(ADR-0021 decision 15). The check fails closed: a `.rs` file
that is not UTF-8, a file that cannot be read, or a git failure stops it. A symbolic link is not
followed: a link to a file of the repository reaches a file that is read on its own, and a link
out of the repository reaches nothing the pull request holds. An identifier pasted together at
build time, by a proc macro or by build script output, is out of reach of a read-only scan;
review covers it, as it covers a test that is removed outright.

`open` fails while any issue is open with the label `money-loss`, and names each one.
The release workflow runs it before anything is built (ADR-0026 decision 29).

The working directory is the repository root. Both ask GitHub through the `gh` program found
on PATH, for the repository named by `GH_REPO` and with the token in `GH_TOKEN`; `exemptions`
lists the files with the `git` found on PATH, run without the GitHub variables.

Exit codes: 0 when the check passes, 1 when it fails (each cause is named), 2 when the
check could not run: bad arguments, a git failure, an unreadable file, or an answer from `gh`
that is not an issue or a missing issue.
"""

import json
import os
import re
import subprocess
import sys
from pathlib import Path

LABEL = "money-loss"
LEFT_OUT = frozenset({"src/testing.rs", "src/testing/tests.rs"})
PROSE = frozenset({
    ".github/scripts/money_loss.py",
    ".github/scripts/test_money_loss.py",
    ".github/workflows/ci.yml",
    "docs/decisions/0026-test-strategy-and-engineering-standards.md",
})
NAME_BYTES = b"exempt_until_fixed"
NAME = re.compile(r"\bexempt_until_fixed\b")
CALL = re.compile(r"\bexempt_until_fixed\s*\(\s*([0-9]+)?(\s*,)?")
RENAME = re.compile(r"\bexempt_until_fixed\s+as\b")
USE_LINE = re.compile(r"(?:^|[^A-Za-z0-9_])use\s[^;]*$")
IDENT = re.compile(r"[A-Za-z0-9_]")
MISSING = "Could not resolve to an issue"


class CannotRun(Exception):
    """The check could not run; the text says why."""


def blank(text, start, end):
    """Return text with every character in [start, end) replaced by a space, line breaks kept."""
    return re.sub(r"[^\n]", " ", text[start:end])


def code_only(text, literals=False):
    """Return the text with comments and the insides of literals blanked, same length and line breaks.

    Knows `//` comments, nested `/* */` comments, strings with escapes, raw strings
    (`r"..."`, `r#"..."#`, also with a `b` or `c` prefix), and character literals, which it
    tells from lifetimes. With `literals`, the insides of literals are kept and only comments
    are blanked.
    """
    out = []
    i = 0
    n = len(text)
    while i < n:
        c = text[i]
        if text.startswith("//", i):
            end = text.find("\n", i)
            end = n if end < 0 else end
            out.append(blank(text, i, end))
            i = end
        elif text.startswith("/*", i):
            depth = 0
            j = i
            while j < n:
                if text.startswith("/*", j):
                    depth += 1
                    j += 2
                elif text.startswith("*/", j):
                    depth -= 1
                    j += 2
                    if depth == 0:
                        break
                else:
                    j += 1
            out.append(blank(text, i, j))
            i = j
        elif c == "r" and (i == 0 or not IDENT.match(text[i - 1]) or (text[i - 1] in "bc" and (i == 1 or not IDENT.match(text[i - 2])))):
            j = i + 1
            while j < n and text[j] == "#":
                j += 1
            if j < n and text[j] == '"':
                closing = '"' + "#" * (j - i - 1)
                end = text.find(closing, j + 1)
                end = n if end < 0 else end + len(closing)
                out.append(text[i:end] if literals else text[i] + blank(text, i + 1, end))
                i = end
            else:
                out.append(c)
                i += 1
        elif c == '"':
            j = i + 1
            while j < n and text[j] != '"':
                j += 2 if text[j] == "\\" else 1
            end = min(j + 1, n)
            out.append(text[i:end] if literals else '"' + blank(text, i + 1, end))
            i = end
        elif c == "'":
            if text.startswith("\\", i + 1):
                end = text.find("'", i + 3)
                end = n if end < 0 else end + 1
            elif text[i + 2 : i + 3] == "'":
                end = i + 3
            else:
                end = i + 1
            out.append(text[i:end] if literals or end == i + 1 else "'" + blank(text, i + 1, end))
            i = end
        else:
            out.append(c)
            i += 1
    return "".join(out)


def listed_files():
    """Return the paths git lists for the repository: tracked files, and new files that are not ignored.

    A tracked file inside an ignored folder is listed too. git runs without the GitHub variables
    and without a file system monitor, so nothing it starts sees the token.
    """
    env = {name: value for name, value in os.environ.items() if not name.startswith("GH_")}
    command = ["git", "-c", "core.fsmonitor=false", "ls-files", "-z", "--cached", "--others", "--exclude-standard", "--deduplicate"]
    try:
        done = subprocess.run(command, capture_output=True, env=env)
    except OSError as error:
        raise CannotRun(f"cannot run git: {error}")
    if done.returncode != 0:
        raise CannotRun(f"git ls-files failed: {done.stderr.decode(errors='replace').strip()}")
    return sorted(name.decode("utf-8", errors="surrogateescape") for name in done.stdout.split(b"\0") if name)


def read_bytes(path):
    """Return the bytes of a listed file, or None for a symbolic link, which is not followed."""
    if os.path.islink(path):
        return None
    try:
        with open(path, "rb") as handle:
            return handle.read()
    except OSError as error:
        raise CannotRun(f"cannot read {path}: {error}")


def find_calls():
    """Return ([(issue, path, line)], [failure line], call count) for every file git lists."""
    cited = []
    failures = []
    calls = 0
    for path in listed_files():
        data = read_bytes(path)
        if data is None or path in LEFT_OUT:
            continue
        if not path.endswith(".rs"):
            if NAME_BYTES in data and path not in PROSE:
                failures.append(f"{path}: names exempt_until_fixed but is not Rust, so a call in it would not be checked.")
            continue
        try:
            source = data.decode("utf-8")
        except UnicodeDecodeError as error:
            raise CannotRun(f"cannot read {path}: it is not UTF-8 text ({error})")
        if "exempt_until_fixed" not in source:
            continue
        text = code_only(source)
        for name in NAME.finditer(code_only(source, literals=True)):
            if text[name.start() : name.end()] != name.group():
                line = text.count("\n", 0, name.start()) + 1
                failures.append(f"{path}:{line}: exempt_until_fixed is named inside a string or character literal, so a call built from it would not be checked.")
        for name in NAME.finditer(text):
            line = text.count("\n", 0, name.start()) + 1
            where = f"{path}:{line}"
            call = CALL.match(text, name.start())
            if RENAME.match(text, name.start()):
                failures.append(f"{where}: exempt_until_fixed is renamed with `as`, so its calls would not be checked.")
            elif call:
                calls += 1
                if call.group(1) and call.group(2):
                    cited.append((int(call.group(1)), path, line))
                else:
                    failures.append(f"{where}: exempt_until_fixed has no integer literal as its first argument.")
            elif not USE_LINE.search(text[text.rfind(";", 0, name.start()) + 1 : name.start()]):
                failures.append(f"{where}: exempt_until_fixed is named but not called, so its calls would not be checked.")
    return cited, failures, calls


def gh(*args):
    """Run `gh` and return (exit code, standard output, standard error)."""
    try:
        done = subprocess.run(["gh", *args], capture_output=True, text=True)
    except OSError as error:
        raise CannotRun(f"cannot run gh: {error}")
    return done.returncode, done.stdout, done.stderr


def issue_problem(number):
    """Return why an issue cannot be cited, or None when it is open with the money-loss label."""
    code, out, err = gh("issue", "view", str(number), "--json", "state,labels,url")
    if code != 0:
        if MISSING in err:
            return "does not exist"
        raise CannotRun(f"gh issue view {number} failed: {err.strip()}")
    try:
        issue = json.loads(out)
        state = issue["state"]
        url = issue["url"]
        names = [label["name"] for label in issue["labels"]]
    except (ValueError, KeyError, TypeError):
        raise CannotRun(f"gh issue view {number} gave an answer that is not an issue: {out.strip()}")
    if "/pull/" in url:
        return "is a pull request, not an issue"
    if state != "OPEN":
        return f"is not open (state {state})"
    if LABEL not in names:
        return f"does not carry the label {LABEL}"
    return None


def check_exemptions():
    """Return the failure lines for every exemption that does not cite an open money-loss ticket."""
    cited, failures, calls = find_calls()
    problems = {}
    for number, path, line in cited:
        if number not in problems:
            problems[number] = issue_problem(number)
        if problems[number]:
            failures.append(f"{path}:{line}: exempt_until_fixed cites issue #{number}, which {problems[number]}.")
    print(f"Checked {calls} exemption(s).")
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
        if len(argv) == 2 and argv[1] == "exemptions":
            failures = check_exemptions()
        elif len(argv) == 2 and argv[1] == "open":
            failures = check_open()
        else:
            raise CannotRun("usage: money_loss.py exemptions | money_loss.py open")
    except CannotRun as error:
        print(f"::error::The money-loss check could not run: {error}")
        return 2
    for failure in failures:
        print(f"::error::{failure}")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
