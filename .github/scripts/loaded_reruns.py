#!/usr/bin/env python3
"""Rerun the timing-sensitive tests that a pull request adds or changes, under CPU load.

Usage: loaded_reruns.py [--select-only] BASE HEAD

A test is timing sensitive when its body, with comments and string literals
removed, names `tokio::time`, `thread::sleep`, `Instant`, `reqwest`, or
`TcpListener`. It counts as added or changed when a line of its function, its
attributes included, differs between the merge base of BASE and HEAD and HEAD.
A test inside a `proptest!` block is a property test and is not rerun here.

When the change holds no such test, the script ends at once. Otherwise it builds
the tests, starts two busy loops for each CPU core, and runs each selected test
RUNS times alone, pinned to the first two cores where `taskset` exists, so that
it shares those cores with the loops. A failure names the test and the run number. With
--select-only, the script prints the names of the selected tests and runs
nothing, so that a caller can skip the build when there are none.

Environment: CARGO names the cargo program, `cargo` by default.

Exit codes: 0 when every run passed or no test was selected, 1 when a run
failed, 2 when the check could not run.
"""

import os
import re
import shutil
import subprocess
import sys

from fail_before_pass import CheckError, git, say, split_lines

RUNS = 20
KEYWORDS = re.compile(r"tokio::time|thread::sleep|\bInstant\b|\breqwest\b|\bTcpListener\b")
TEST_ATTRIBUTE = re.compile(r"#\s*\[\s*(?:\w+\s*::\s*)*test\s*[(\]]")
HUNK = re.compile(r"^@@ -\d+(?:,\d+)? \+(\d+)(?:,(\d+))? @@")
IDENTIFIER = re.compile(r"[A-Za-z_][A-Za-z0-9_]*")
TEST_PATH = re.compile(r"(?:r#)?[A-Za-z_][A-Za-z0-9_]*(?:::(?:r#)?[A-Za-z_][A-Za-z0-9_]*)*")
CARGO = os.environ.get("CARGO", "cargo")


class UnreadableError(Exception):
    """Rust that this script cannot read for certain, so that a test could be missed."""


def blank_comments_and_strings(text):
    """Return text with every comment, string, and character literal blanked to spaces.

    Newlines stay, so line numbers and brace pairs are those of the source.
    """
    out = list(text)
    i = 0
    size = len(text)

    def blank(start, end):
        for k in range(start, end):
            if out[k] != "\n":
                out[k] = " "

    while i < size:
        two = text[i : i + 2]
        if two == "//":
            end = text.find("\n", i)
            end = size if end < 0 else end
            blank(i, end)
            i = end
        elif two == "/*":
            depth = 1
            j = i + 2
            while j < size and depth:
                if text.startswith("/*", j):
                    depth += 1
                    j += 2
                elif text.startswith("*/", j):
                    depth -= 1
                    j += 2
                else:
                    j += 1
            blank(i, j)
            i = j
        elif text[i] == "r" and re.match(r'r#*"', text[i:]) and (i == 0 or not (text[i - 1].isalnum() or text[i - 1] == "_")):
            hashes = len(re.match(r"r(#*)", text[i:]).group(1))
            close = '"' + "#" * hashes
            end = text.find(close, i + 2 + hashes)
            end = size if end < 0 else end + len(close)
            blank(i, end)
            i = end
        elif text[i] == '"':
            j = i + 1
            while j < size and text[j] != '"':
                j += 2 if text[j] == "\\" else 1
            j = min(j + 1, size)
            blank(i, j)
            i = j
        elif text[i] == "'":
            match = re.match(r"'(?:\\.[^']*|[^\\'])'", text[i:])
            if match:
                blank(i, i + match.end())
                i += match.end()
            else:
                i += 1
        else:
            i += 1
    return "".join(out)


def matching_brace(code, open_at):
    """Return the index of the brace that closes the one at open_at, or -1."""
    depth = 0
    for k in range(open_at, len(code)):
        if code[k] == "{":
            depth += 1
        elif code[k] == "}":
            depth -= 1
            if depth == 0:
                return k
    return -1


def timing_sensitive_tests(source):
    """Return {test name: (first line, last line, header)} of the timing-sensitive tests in source.

    Lines are those of git, counted from 1. The header is all that stands between the item before
    the test and its `fn`: attributes and comments. The reading suits code as `cargo fmt` leaves
    it, and UnreadableError is raised where it could miss a test: a test attribute that belongs to
    no function read here, a test name that is found twice, or a name that is not ASCII.
    """
    code = blank_comments_and_strings(source)

    def line_of(offset):
        return len(split_lines(source[:offset]))

    property_blocks = []
    for match in re.finditer(r"\bproptest!\s*\{", code):
        open_at = match.end() - 1
        property_blocks.append((open_at, matching_brace(code, open_at)))

    found = {}
    names = set()
    read = set()
    for match in re.finditer(r"\bfn\s+(?:r#)?(\w+)", code):
        name = match.group(1)
        # The body opens at the first brace outside parentheses; a declaration with no body ends at a semicolon first.
        brace = -1
        depth = 0
        for k in range(match.end(), len(code)):
            if code[k] == "(":
                depth += 1
            elif code[k] == ")":
                depth -= 1
            elif depth == 0 and code[k] == ";":
                break
            elif depth == 0 and code[k] == "{":
                brace = k
                break
        if brace < 0:
            continue
        end = matching_brace(code, brace)
        if end < 0:
            continue
        start = max(code.rfind(mark, 0, match.start()) for mark in "{};") + 1
        attributes = [start + found_at.start() for found_at in TEST_ATTRIBUTE.finditer(code[start : match.start()])]
        if not attributes:
            continue
        if name in names or not name.isascii():
            raise UnreadableError(line_of(match.start()))
        names.add(name)
        read.update(attributes)
        if any(first < match.start() < stop for first, stop in property_blocks):
            continue
        if KEYWORDS.search(code[match.start() : end + 1]):
            header = source[start : match.start()]
            first_line = line_of(match.start() - len(header.lstrip()))
            found[name] = (first_line, line_of(end), " ".join(header.split()))
    for attribute in TEST_ATTRIBUTE.finditer(code):
        if attribute.start() not in read:
            raise UnreadableError(line_of(attribute.start()))
    return found


def changed_lines(base, head):
    """Return {path: set of changed line numbers in head} of the Rust files that differ from the merge base."""
    # --text: an attribute of the pull request, or a NUL byte, would otherwise make git print no lines.
    diff = git(".", "diff", "-U0", "--text", "--no-renames", f"{base}...{head}", "--", "*.rs")
    changed = {}
    path = None
    in_file_header = False
    for line in split_lines(diff):
        if line.startswith("diff --git "):
            in_file_header = True
        elif line.startswith("@@"):
            in_file_header = False
        if in_file_header and line.startswith("+++ "):
            path = None if line == "+++ /dev/null" else line[6:]
            if path is not None:
                changed[path] = set()
        elif path is not None:
            hunk = HUNK.match(line)
            if hunk:
                start = int(hunk.group(1))
                count = 1 if hunk.group(2) is None else int(hunk.group(2))
                changed[path].update(range(start, start + max(count, 1)))
    return changed


def selected_tests(base, head):
    """Return the sorted names of the timing-sensitive tests that the change adds or alters.

    A test is altered when a changed line lies in it, or when its header differs from the one at
    the merge base, which also covers a removed attribute. UnreadableError names the file and line
    that timing_sensitive_tests cannot read.
    """
    names = set()
    merge_base = git(".", "merge-base", base, head).strip()
    for path, lines in changed_lines(base, head).items():
        try:
            tests = timing_sensitive_tests(git(".", "show", f"{head}:{path}"))
        except UnreadableError as error:
            raise UnreadableError(f"{path}:{error}") from None
        try:
            before = timing_sensitive_tests(git(".", "show", f"{merge_base}:{path}"))
        except (CheckError, UnreadableError):
            before = None  # The file is new, or cannot be read at the merge base: nothing to compare with.
        for name, (first, last, header) in tests.items():
            altered = before is not None and name in before and before[name][2] != header
            if altered or any(first <= number <= last for number in lines):
                names.add(name)
    return sorted(names)


def listed_tests():
    """Return the full path of every test that `cargo test -- --list` finds."""
    result = subprocess.run(
        [CARGO, "test", "--locked", "--", "--list"], capture_output=True, text=True, encoding="utf-8", errors="replace"
    )
    if result.returncode != 0:
        say("| ", result.stdout + result.stderr)
        raise RuntimeError("the tests could not be built or listed")
    return [line[: -len(": test")] for line in result.stdout.split("\n") if line.endswith(": test")]


def start_load():
    """Start two busy loops for each CPU core, at the usual priority, and return the processes."""
    spin = "while True:\n    pass\n"
    return [subprocess.Popen([sys.executable, "-c", spin]) for _ in range(2 * (os.cpu_count() or 1))]


def pinned(command):
    """Return the command run on the first two cores, or unchanged where `taskset` does not exist."""
    taskset = shutil.which("taskset")
    if taskset and (os.cpu_count() or 1) >= 2:
        return [taskset, "-c", "0,1", *command]
    return command


def run_once(path):
    """Run one test alone and return (passed, output, ran)."""
    result = subprocess.run(
        pinned([CARGO, "test", "--locked", "--", "--exact", path, "--color", "never"]),
        capture_output=True, text=True, encoding="utf-8", errors="replace",
    )
    output = result.stdout + result.stderr
    return result.returncode == 0, output, "1 passed" in output


def main(argv):
    sys.stdout.reconfigure(line_buffering=True)
    select_only = argv[1:2] == ["--select-only"]
    args = argv[2:] if select_only else argv[1:]
    if len(args) != 2:
        print(__doc__)
        return 2
    base, head = args
    try:
        names = selected_tests(base, head)
    except UnreadableError as error:
        say("::error::The loaded rerun cannot tell which tests this file holds; write it plainly: ", str(error), sys.stderr)
        return 2
    except CheckError as error:
        say("::error::The loaded rerun could not read the change: ", str(error), sys.stderr)
        return 2
    if select_only:
        print("\n".join(names))
        return 0
    if not names:
        print("The change adds or alters no timing-sensitive test. Nothing to rerun.")
        return 0
    print(f"Timing-sensitive tests the change adds or alters: {', '.join(names)}")
    try:
        listed = listed_tests()
    except RuntimeError as error:
        print(f"::error::The loaded rerun could not run: {error}.")
        return 2
    paths = []
    for name in names:
        matches = [path for path in listed if path == name or path.endswith("::" + name)]
        if not matches:
            print(f"::warning::{name} is not in the test list of this platform, so it is not rerun.")
        # The list comes from the change's own test binaries, and a path is printed below.
        for path in matches:
            if not TEST_PATH.fullmatch(path):
                say("::error::The loaded rerun cannot read this test path; write it plainly, in ASCII: ", path)
                return 2
        paths.extend(matches)
    load = start_load()
    failed = []
    try:
        for path in paths:
            for run in range(1, RUNS + 1):
                passed, output, ran = run_once(path)
                if not passed:
                    say("| ", output)
                    print(f"::error::{path} failed on run {run} of {RUNS} under CPU load.")
                    failed.append(path)
                    break
                if not ran:
                    print(f"::warning::{path} did not run (it may be ignored), so it is not rerun.")
                    break
            else:
                print(f"{path}: {RUNS} runs passed under CPU load.")
    finally:
        for process in load:
            process.kill()
            process.wait()
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
