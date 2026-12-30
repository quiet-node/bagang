#!/usr/bin/env python3
"""Keep a skipped money check tied to an open money-loss ticket (ADR-0026 decision 29).

Usage:
  money_loss.py exemptions
  money_loss.py open

`exemptions` reads every file of the repository that git lists (tracked, or new and not ignored),
whatever its kind, its folder or the `cfg` it sits behind, so a file that `mod`, `#[path]` or
`include!` reaches is read however it is reached. It runs no cargo, no build script and no proc
macro, so the code under check cannot change what the check sees; the check script itself comes
from the pull request and runs with a token that can only read the repository and its issues. In a
`.rs` file it finds each call of `exempt_until_fixed(<issue>, ...)` and fails when the issue is
not open with the label `money-loss`, when it does not exist, is a pull request, or when the
call has no integer literal as its first argument. A call may wrap onto the next line, or name
its path (`testing::exempt_until_fixed(`). Comments (line, and block comments that nest) are
not code; a small scanner tells them from string, raw string and character literals. The name
may appear without a call only in a statement that starts with `use` and sits inside no macro
call and no macro definition, and in the helper's
definition in `src/testing.rs`; never inside a literal, where generated code would carry it, and
never renamed with `as`, so the helper cannot be called under another name. The helper's own
tests in `src/testing/tests.rs` cite numbers that name no ticket, so that file is left out only
while its bytes match `HELPER_TESTS_SHA256`: a change to it fails until the check is revisited,
and the file, reached by any route, holds only those tests. Any other file that names the helper fails,
unless it is one of the harness files in `PROSE`, which describe the check: `include!` accepts
a file of any name, and a pull request that changes a harness file changes nothing else
(ADR-0021 decision 15). The check fails closed: a `.rs` file
that is not UTF-8, a file that cannot be read, or a git failure stops it. A symbolic link is not
followed: a link to a file of the repository reaches a file that is read on its own, and a link
out of the repository reaches nothing the pull request holds. An identifier pasted together at
build time is out of reach of a read-only scan, so a build script (`build.rs` in any letter case,
or one a `[package]` or `[project]` table names), a proc macro crate, or a dependency on a crate
in `PASTING_CRATES` anywhere in the repository fails the check until it is revisited.

The check catches a skip made by mistake. It does not stop a skip hidden on purpose: a macro
that builds the call, a proc macro of a dependency, or a build script declared in a way the
check does not know. Review covers those, and a test that is removed outright; cargo-deny
keeps every dependency to crates.io, with a known license and no open advisory.

`open` fails while any issue is open with the label `money-loss`, and names each one, except
the issues in `ACCEPTED_FOR_RELEASE`: it prints the open ones of those and lets them pass.
The release workflow runs it before anything is built (ADR-0026 decision 29).

The working directory is the repository root. Both ask GitHub through the `gh` program found
on PATH, for the repository named by `GH_REPO` and with the token in `GH_TOKEN`; `exemptions`
lists the files with the `git` found on PATH, run without the GitHub variables.

Exit codes: 0 when the check passes, 1 when it fails (each cause is named), 2 when the
check could not run: bad arguments, a git failure, an unreadable file, or an answer from `gh`
that is not an issue or a missing issue.
"""

import hashlib
import json
import os
import re
import subprocess
import sys
import tomllib

LABEL = "money-loss"
# These open tickets do not stop a release (ADR-0026 decision 29), by four decisions of the owner in chat.
# 2026-12-25: the work on removing a bank and connecting it again comes after the first real bank (#311, #432, #436).
# 2026-12-26: so does a counting bug that the first bank cannot reach. #454 and #462 need an imported file, and version
# 0.0.3 refuses file imports (#324). #477 needs a new provider identifier for an account whose bank stays connected, and
# in version 0.0.3 only a new sign-in writes one, always under a new connection.
# 2026-12-29: the next version may ship while #544 and #545 are open, and this covers these two only. Both need one
# account to hold reports under two provider identifiers of a connection that stays connected. Nothing does that today:
# an identifier the engine does not know is refused (`unknown_account`), and a correction of a bank account moves a known
# identifier with all its reports. #375 adds the case, and both are repaired before it.
# 2026-12-30: version 0.0.4 is released while #534, #562 and #573 are open, and they are repaired after it. This covers
# that version and these three only. #534 and #562 need two names of one purchase from one connection on one transaction,
# which nothing brings about for the same reasons as above, and a correction also refuses a second account of one
# connection in one stored account. #573 needs a bank that was removed and connected again. Version 0.0.3 has it too, and
# the README tells the owner not to do that. A bank that was never removed does not have it.
# Only a ticket about one diagnosed bug belongs here, never the issue that the nightly run extends: a new bug would land
# in that issue and pass too.
ACCEPTED_FOR_RELEASE = frozenset({311, 432, 436, 454, 462, 477, 534, 544, 545, 562, 573})
HELPER = "src/testing.rs"
HELPER_TESTS = "src/testing/tests.rs"
HELPER_TESTS_SHA256 = "234f4d77f5557455a42711dcdc652dfd0d481e7e9da687c7b76741ebfac447d2"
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
USE_STATEMENT = re.compile(r"\s*(?:#!?\s*\[[^\[\]]*\]\s*)*(?:pub(?:\s*\([^()]*\))?\s+)?use(?!\w)[\w\s:{},]*")
USE_TREE_BRACE = re.compile(r"(?:::|(?<![\w#])use)\s*$")
MACRO_BODY = re.compile(r"(?:\w\s*!|\bmacro_rules\s*!\s*(?:r#)?\w+)\s*$")
DEPENDENCY_TABLES = frozenset({"dependencies", "dev-dependencies", "dev_dependencies", "build-dependencies", "build_dependencies"})
PASTING_CRATES = frozenset({"paste", "pastey", "concat-idents"})
DEFINITION = re.compile(r"(?:^|[^A-Za-z0-9_])fn\s+$")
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


def opens_use_tree(text, brace):
    """Whether the brace at `brace` opens a use tree: it follows `::` or the keyword `use`."""
    return bool(USE_TREE_BRACE.search(text, 0, brace))


def statement_before(text, end):
    """Return the statement that runs up to `end`: from the `;` or block brace before it.

    A brace group that opens a use tree does not end the statement.
    """
    i = end
    while i > 0:
        c = text[i - 1]
        if c == ";" or (c == "{" and not opens_use_tree(text, i - 1)):
            break
        if c == "}":
            depth = 0
            j = i - 1
            while j >= 0:
                depth += {"}": 1, "{": -1}.get(text[j], 0)
                if depth == 0:
                    break
                j -= 1
            if j < 0 or not opens_use_tree(text, j):
                break
            i = j
            continue
        i -= 1
    return text[i:end]


def enclosing_bracket(text, end):
    """Return the index of the innermost bracket left open before `end`, or -1 at the top level."""
    depth = 0
    for i in range(end - 1, -1, -1):
        if text[i] in ")]}":
            depth += 1
        elif text[i] in "([{":
            if depth == 0:
                return i
            depth -= 1
    return -1


def outside_macros(text, end):
    """Whether every bracket around `end` is a brace that opens no macro call and no macro definition."""
    bracket = enclosing_bracket(text, end)
    while bracket >= 0:
        if text[bracket] != "{" or MACRO_BODY.search(text, 0, bracket):
            return False
        bracket = enclosing_bracket(text, bracket)
    return True


def is_use_item(text, end):
    """Whether the name that starts at `end` sits in a `use` item outside every macro."""
    statement = statement_before(text, end)
    return bool(USE_STATEMENT.fullmatch(statement)) and outside_macros(text, end - len(statement))


def pasting_dependency(value):
    """Return why a manifest value, at any depth, depends on a crate that pastes identifiers, or None."""
    if not isinstance(value, dict):
        return None
    for key, item in value.items():
        if key in DEPENDENCY_TABLES and isinstance(item, dict):
            for name, spec in item.items():
                crate = spec.get("package", name) if isinstance(spec, dict) else name
                crate = crate.lower().replace("_", "-") if isinstance(crate, str) else None
                if crate in PASTING_CRATES:
                    return f"depends on {crate}, which pastes identifiers together where this scan cannot read them; revisit the money-loss check before adding it"
        problem = pasting_dependency(item)
        if problem:
            return problem
    return None


def generator_problem(path, data):
    """Return why a file adds code generated at build time, or None. A manifest that cannot be read stops the check.

    Names are compared in any letter case: a file system that ignores case finds `Build.rs` as the build script.
    """
    name = path.rsplit("/", 1)[-1].lower()
    if name not in ("build.rs", "cargo.toml"):
        return None
    if os.path.islink(path):
        return "is a symbolic link, so the check cannot tell whether it adds a build script or a proc macro crate"
    if name == "build.rs":
        return "is a build script, which can generate code that this scan cannot read; revisit the money-loss check before adding one"
    try:
        manifest = tomllib.loads(data.decode("utf-8"))
    except (UnicodeDecodeError, tomllib.TOMLDecodeError) as error:
        raise CannotRun(f"cannot read {path}: {error}")
    for table in ("package", "project"):
        package = manifest.get(table, {})
        if not isinstance(package, dict):
            raise CannotRun(f"cannot read {path}: [{table}] is not a table")
        if package.get("build", False) is not False:
            return "names a build script, which can generate code that this scan cannot read; revisit the money-loss check before adding one"
    library = manifest.get("lib", {})
    if not isinstance(library, dict):
        raise CannotRun(f"cannot read {path}: [lib] is not a table")
    kinds = library.get("crate-type", library.get("crate_type", []))
    if library.get("proc-macro", library.get("proc_macro", False)) is not False or "proc-macro" in (kinds if isinstance(kinds, list) else [kinds]):
        return "is a proc macro crate, which can generate code that this scan cannot read; revisit the money-loss check before adding one"
    return pasting_dependency(manifest)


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
        problem = generator_problem(path, data)
        if problem:
            failures.append(f"{path}: {problem}.")
        if data is None:
            continue
        if path == HELPER_TESTS:
            if hashlib.sha256(data).hexdigest() != HELPER_TESTS_SHA256:
                failures.append(f"{path}: differs from the helper's own tests that the check leaves out; revisit the money-loss check to change them.")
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
            if DEFINITION.search(text, max(0, name.start() - 64), name.start()):
                if path != HELPER:
                    failures.append(f"{where}: exempt_until_fixed is defined outside {HELPER}.")
            elif RENAME.match(text, name.start()):
                failures.append(f"{where}: exempt_until_fixed is renamed with `as`, so its calls would not be checked.")
            elif call:
                calls += 1
                if call.group(1) and call.group(2):
                    cited.append((int(call.group(1)), path, line))
                else:
                    failures.append(f"{where}: exempt_until_fixed has no integer literal as its first argument.")
            elif not is_use_item(text, name.start()):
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
    """Return the failure lines for every open money-loss issue that is not accepted for a release."""
    code, out, err = gh("issue", "list", "--label", LABEL, "--state", "open", "--limit", "1000", "--json", "number")
    if code != 0:
        raise CannotRun(f"gh issue list failed: {err.strip()}")
    try:
        numbers = sorted(issue["number"] for issue in json.loads(out))
    except (ValueError, KeyError, TypeError):
        raise CannotRun(f"gh issue list gave an answer that is not a list of issues: {out.strip()}")
    if not numbers:
        print(f"No issue with the label {LABEL} is open.")
    accepted = ", ".join(f"#{number}" for number in numbers if number in ACCEPTED_FOR_RELEASE)
    refused = ", ".join(f"#{number}" for number in numbers if number not in ACCEPTED_FOR_RELEASE)
    if accepted:
        print(f"Accepted for a release (ADR-0026 decision 29): {accepted}.")
    if refused:
        return [f"No release while a money-loss issue is open: {refused}."]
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
