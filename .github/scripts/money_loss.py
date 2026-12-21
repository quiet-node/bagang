#!/usr/bin/env python3
"""Keep a skipped money check tied to an open money-loss ticket (ADR-0026 decision 29).

Usage:
  money_loss.py exemptions [ROOT...]
  money_loss.py open

`exemptions` with no ROOT runs `cargo check` on every target of the workspace and reads every
file the compiler read, however it got there: `mod`, `#[path]`, `include!`, a macro, a path
dependency, or build script output. The compiler's own dep-info lists those files, so no pattern
has to guess at the routes. It also reads, as text, `build.rs` and every `.rs` file of `src/`,
`tests/`, `benches/` and `examples/`, because the compiler skips a module behind a `cfg` that is
off on this machine. With ROOT folders it reads only the `.rs` files under them as text, without
compiling (the tests use this). In every file it finds each call of `exempt_until_fixed(<issue>, ...)`
and fails when the issue is not open with the label `money-loss`, when it does not exist, is a pull
request, or when the call has no integer literal as its first argument. A call may wrap onto the
next line, or name its path (`testing::exempt_until_fixed(`). Only the helper's definition file
`src/testing.rs` and its own test file `src/testing/tests.rs` are left out: those tests cite
numbers that name no ticket. Comments (line, and block comments that nest) and the text of
string, raw string and character literals are not code and are not searched; a small scanner
blanks them. The name may appear without a call only in a `use` line, and never renamed with
`as`, so the helper cannot be called under another name. A file that is not UTF-8 text is not
code and is skipped.

`open` fails while any issue is open with the label `money-loss`, and names each one.
The release workflow runs it before anything is built (ADR-0026 decision 29).

The working directory is the repository root. Both ask GitHub through the `gh` program found on PATH, for the repository named by
`GH_REPO` and with the token in `GH_TOKEN`.

Exit codes: 0 when the check passes, 1 when it fails (each cause is named), 2 when the
check could not run: bad arguments, a `cargo check` that fails, an unreadable file, or an answer
from `gh` that is not an issue or a missing issue.
"""

import json
import os
import re
import subprocess
import sys
import tempfile
from pathlib import Path

LABEL = "money-loss"
LEFT_OUT = frozenset({Path("src/testing.rs"), Path("src/testing/tests.rs")})
DEFAULT_FOLDERS = ("src", "tests", "benches", "examples")
DEFAULT_FILES = ("build.rs",)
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


def code_only(text):
    """Return the text with comments and the insides of literals blanked, same length and line breaks.

    Knows `//` comments, nested `/* */` comments, strings with escapes, raw strings
    (`r"..."`, `r#"..."#`, also with a `b` or `c` prefix), and character literals, which it
    tells from lifetimes.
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
                out.append(text[i] + blank(text, i + 1, end))
                i = end
            else:
                out.append(c)
                i += 1
        elif c == '"':
            j = i + 1
            while j < n and text[j] != '"':
                j += 2 if text[j] == "\\" else 1
            end = min(j + 1, n)
            out.append('"' + blank(text, i + 1, end))
            i = end
        elif c == "'":
            if text.startswith("\\", i + 1):
                end = text.find("'", i + 3)
                end = n if end < 0 else end + 1
            elif text[i + 2 : i + 3] == "'":
                end = i + 3
            else:
                end = i + 1
            out.append("'" + blank(text, i + 1, end) if end > i + 1 else c)
            i = end
        else:
            out.append(c)
            i += 1
    return "".join(out)


def dep_info_files(text):
    """Return the files a dep-info (`.d`) file lists as read by the compiler.

    The file is a Makefile: each file the compiler read has its own empty rule `<file>:`, a space
    inside a name is written `\\ `.
    """
    names = []
    for line in text.splitlines():
        if line.endswith(":") and not line.startswith("#"):
            names.append(line[:-1].replace("\\ ", " "))
    return names


def compiled_files(root, target):
    """Return the files the compiler read for every target of the workspace, with its path dependencies.

    `cargo check` runs the build scripts and proc macros and writes a dep-info file per crate that
    lists every source file the compiler opened, however it was reached: `mod`, `#[path]`,
    `include!`, a macro, a path dependency, or build script output. Files outside the repository
    (the registry, the toolchain) are left out; generated files under `target` are kept.
    """
    command = ["cargo", "check", "--workspace", "--all-targets", "--all-features", "--quiet", "--target-dir", str(target)]
    if (root / "Cargo.lock").is_file():
        command.append("--locked")
    try:
        done = subprocess.run(command, cwd=root, capture_output=True, text=True)
    except OSError as error:
        raise CannotRun(f"cannot run cargo: {error}")
    if done.returncode != 0:
        raise CannotRun(f"cargo check failed: {done.stderr.strip()[-600:]}")
    found = set()
    for info in sorted(Path(target).rglob("*.d")):
        for name in dep_info_files(info.read_text(encoding="utf-8", errors="replace")):
            path = Path(name) if Path(name).is_absolute() else root / name
            path = Path(os.path.normpath(path))
            if path.is_file() and (root in path.parents or Path(target) in path.parents):
                found.add(path)
    if not found:
        raise CannotRun("cargo check listed no source file")
    return found


def text_files(root):
    """Return the Rust files of the default folders and `build.rs` that exist.

    The compiler reads only the files that its configuration compiles, so a module behind a `cfg`
    that is off here, such as `#[cfg(windows)]`, is invisible to dep-info. A text read of the
    folders that hold the project's own code covers it.
    """
    found = {root / name for name in DEFAULT_FILES if (root / name).is_file()}
    for folder in DEFAULT_FOLDERS:
        found.update((root / folder).rglob("*.rs"))
    return found


def rust_files(roots, target):
    """Return the files to read: the files under each root, or what the compiler read plus the default folders."""
    if roots:
        found = []
        for name in roots:
            if not Path(name).is_dir():
                raise CannotRun(f"{name} is not a folder")
            found.extend(sorted(Path(name).rglob("*.rs")))
        return found
    root = Path.cwd().resolve()
    return sorted(compiled_files(root, target) | text_files(root))


def shown(path):
    """Return the path as the report names it: relative to the repository when it is inside."""
    try:
        return Path(os.path.relpath(path, Path.cwd().resolve())).as_posix()
    except ValueError:
        return str(path)


def find_calls(roots):
    """Return ([(issue, path, line)], [failure line], call count) for the files to read."""
    with tempfile.TemporaryDirectory() as target:
        return read_calls(rust_files(roots, target))


def read_calls(files):
    """Return ([(issue, path, line)], [failure line], call count) for the given files."""
    cited = []
    failures = []
    calls = 0
    for path in files:
        if Path(shown(path)) in LEFT_OUT:
            continue
        try:
            text = code_only(path.read_text(encoding="utf-8"))
        except UnicodeDecodeError:
            continue
        except OSError as error:
            raise CannotRun(f"cannot read {path}: {error}")
        path = shown(path)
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


def check_exemptions(roots):
    """Return the failure lines for every exemption that does not cite an open money-loss ticket."""
    cited, failures, calls = find_calls(roots)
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
        if len(argv) >= 2 and argv[1] == "exemptions":
            failures = check_exemptions(argv[2:])
        elif len(argv) == 2 and argv[1] == "open":
            failures = check_open()
        else:
            raise CannotRun("usage: money_loss.py exemptions [ROOT...] | money_loss.py open")
    except CannotRun as error:
        print(f"::error::The money-loss check could not run: {error}")
        return 2
    for failure in failures:
        print(f"::error::{failure}")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
