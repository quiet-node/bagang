#!/usr/bin/env python3
"""Keep a skipped money check tied to an open money-loss ticket (ADR-0026 decision 29).

Usage:
  money_loss.py exemptions [ROOT...]
  money_loss.py open

`exemptions` with no ROOT reads every Rust file the build can compile: all of `src/`, `tests/`,
`benches/` and `examples/` (the folders that exist) and `build.rs`. It finds every call of `exempt_until_fixed(<issue>, ...)` in the Rust files
under each ROOT, and fails when the issue is not open with the label `money-loss`, when
it does not exist, is a pull request, or when the call has no integer literal as its first
argument. A call may wrap onto the next line, or name its path (`testing::exempt_until_fixed(`).
Only the helper's definition file `src/testing.rs` and its own test file `src/testing/tests.rs`
are left out: those tests cite numbers that name no ticket. Any other file, `src/testing/`
included, is checked. The name `include`, a `path` attribute, also inside `cfg_attr`, and an attribute
that starts with a macro variable or cannot be read fail, because they pull in a file the scan does not read by its name. With no ROOT,
`Cargo.toml` fails when a target names its own `path`, when `package.build` names a script other than `build.rs`, when a `project` table exists, or when a
workspace exists, and a missing `src` folder means the check cannot run. Comments (line, and block comments that nest) and the text
of string, raw string and character literals are not code and are not searched; a small
scanner blanks them. The name may appear without a call only in a `use` line, and never
renamed with `as`, so the helper cannot be called under another name.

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
import tomllib
from pathlib import Path

LABEL = "money-loss"
LEFT_OUT = frozenset({Path("src/testing.rs"), Path("src/testing/tests.rs")})
DEFAULT_FOLDERS = ("src", "tests", "benches", "examples")
DEFAULT_FILES = ("build.rs",)
INCLUDE = re.compile(r"\binclude\b")
ATTRIBUTE_START = re.compile(r"#\s*!?\s*(\[|\$)")
ATTRIBUTE_NAME = re.compile(r"\s*([A-Za-z_][A-Za-z0-9_]*(?:\s*::\s*[A-Za-z_][A-Za-z0-9_]*)*)")
PATH_WORD = re.compile(r"\bpath\b")
TARGET_TABLES = ("lib", "bin", "test", "bench", "example")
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


def attribute_failures(text):
    """Return (offset, cause) for each attribute that may pull in a file the scan does not read.

    An attribute is read by its brackets. It is allowed only when it starts with a plain name and
    that name is not `path`; `cfg_attr` may not mention `path` at all. An attribute that starts
    with a macro variable, or that never closes, cannot be read and is refused.
    """
    found = []
    for start in ATTRIBUTE_START.finditer(text):
        if start.group(1) == "$":
            found.append((start.start(), "an attribute built by a macro variable cannot be read"))
            continue
        depth = 1
        end = start.end()
        while end < len(text) and depth:
            depth += {"[": 1, "]": -1}.get(text[end], 0)
            end += 1
        if depth:
            found.append((start.start(), "an attribute that never closes cannot be read"))
            continue
        body = text[start.end() : end - 1]
        name = ATTRIBUTE_NAME.match(body)
        if not name:
            found.append((start.start(), "an attribute that does not start with a name cannot be read"))
        elif re.sub(r"\s", "", name.group(1)) == "path":
            found.append((start.start(), "#[path] pulls in a file the scan does not read by its name"))
        elif name.group(1) == "cfg_attr" and PATH_WORD.search(body):
            found.append((start.start(), "#[path] inside cfg_attr pulls in a file the scan does not read by its name"))
    return found


def cargo_failures():
    """Return a failure line for each Cargo.toml setting that places code outside the default targets."""
    manifest = Path("Cargo.toml")
    if not manifest.is_file():
        return []
    try:
        data = tomllib.loads(manifest.read_text(encoding="utf-8"))
    except (OSError, UnicodeDecodeError, tomllib.TOMLDecodeError) as error:
        raise CannotRun(f"cannot read Cargo.toml: {error}")
    failures = []
    for table in TARGET_TABLES:
        entries = data.get(table, [])
        for entry in entries if isinstance(entries, list) else [entries]:
            if isinstance(entry, dict) and "path" in entry:
                failures.append(f"Cargo.toml: [{table}] names its own path, so the scan may not read that file.")
    if "project" in data:
        failures.append("Cargo.toml: the older project table is refused; use package.")
    build = data.get("package", {}).get("build")
    if isinstance(build, str) and build != "build.rs":
        failures.append("Cargo.toml: package.build names a build script, so the scan may not read that file.")
    if "workspace" in data:
        failures.append("Cargo.toml: a workspace names more crates than the scan reads.")
    return failures


def rust_files(roots):
    """Return the Rust files to read: the files under each root, or the default targets that exist."""
    if not roots:
        if not Path("src").is_dir():
            raise CannotRun("src is not a folder, so there is no Rust code to check")
        found = [Path(name) for name in DEFAULT_FILES if Path(name).is_file()]
        for folder in DEFAULT_FOLDERS:
            if Path(folder).is_dir():
                found.extend(sorted(Path(folder).rglob("*.rs")))
        return found
    found = []
    for root in roots:
        if not Path(root).is_dir():
            raise CannotRun(f"{root} is not a folder")
        found.extend(sorted(Path(root).rglob("*.rs")))
    return found


def find_calls(roots):
    """Return ([(issue, path, line)], [failure line], call count) for the Rust files to read."""
    cited = []
    failures = []
    calls = 0
    if not roots:
        failures.extend(cargo_failures())
    for path in rust_files(roots):
        if path in LEFT_OUT:
            continue
        try:
            text = code_only(path.read_text(encoding="utf-8"))
        except (OSError, UnicodeDecodeError) as error:
            raise CannotRun(f"cannot read {path}: {error}")
        problems = [(found.start(), "`include` pulls in a file the scan does not read by its name") for found in INCLUDE.finditer(text)]
        for offset, cause in sorted(problems + attribute_failures(text)):
            failures.append(f"{path}:{text.count(chr(10), 0, offset) + 1}: {cause}.")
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
            raise CannotRun("usage: money_loss.py exemptions ROOT... | money_loss.py open")
    except CannotRun as error:
        print(f"::error::The money-loss check could not run: {error}")
        return 2
    for failure in failures:
        print(f"::error::{failure}")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
