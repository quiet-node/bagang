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

RUNS = 20
KEYWORDS = re.compile(r"tokio::time|thread::sleep|\bInstant\b|\breqwest\b|\bTcpListener\b")
TEST_ATTRIBUTE = re.compile(r"^\s*#\[(?:[A-Za-z_]+::)*test(?:[(\]])")
HUNK = re.compile(r"^@@ -\d+(?:,\d+)? \+(\d+)(?:,(\d+))? @@")
CONTROL = re.compile(r"[\x00-\x1f\x7f-\x9f]")
IDENTIFIER = re.compile(r"[A-Za-z_][A-Za-z0-9_]*")
CARGO = os.environ.get("CARGO", "cargo")


def git(*args):
    """Run git and return its standard output, raising when git fails.

    It is read as bytes, so that a line ends only where git counts one, at a line feed.
    """
    return subprocess.run(["git", *args], capture_output=True, check=True).stdout.decode("utf-8", "replace")


def read_diff(*args):
    """Return `git diff -U0` with args, every changed line whole.

    The options undo the settings that would change the lines read here: colour, an external diff tool, a conversion
    or attribute that hides lines, another algorithm, merged hunks, copy detection, and a diff of one folder only.
    It is read as bytes, so that a carriage return ends no line.
    """
    command = [
        "git", "--literal-pathspecs", "diff", "-U0", "--text", "--no-color", "--no-ext-diff", "--no-textconv",
        "--find-renames", "--diff-algorithm=myers", "--indent-heuristic", "--inter-hunk-context=0", "--no-relative", *args,
    ]
    return subprocess.run(command, capture_output=True, check=True).stdout.decode("utf-8", "replace")


def inert(text):
    """Return text of the pull request so that it starts no command for GitHub.

    Each line after the first gets a prefix, every other control character is written as its code, and `##[`,
    which GitHub reads as a command anywhere in a line, is broken up.
    """
    lines = (CONTROL.sub(lambda char: f"\\x{ord(char[0]):02x}", line) for line in text.splitlines())
    return "\n| ".join(lines).replace("##[", "#\\#[")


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
    """Return {test name: (first line, last line)} of the timing-sensitive tests in source.

    Lines count from 1. The first line is the function's first attribute.
    """
    code = blank_comments_and_strings(source)
    lines = source.split("\n")
    starts = [0]
    for index, char in enumerate(code):
        if char == "\n":
            starts.append(index + 1)

    def line_of(offset):
        low, high = 0, len(starts) - 1
        while low < high:
            mid = (low + high + 1) // 2
            if starts[mid] <= offset:
                low = mid
            else:
                high = mid - 1
        return low + 1

    property_blocks = []
    for match in re.finditer(r"\bproptest!\s*\{", code):
        open_at = match.end() - 1
        property_blocks.append((open_at, matching_brace(code, open_at)))

    found = {}
    for match in re.finditer(r"\bfn\s+([A-Za-z_][A-Za-z0-9_]*)", code):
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
        first = line_of(match.start())
        while first > 1 and re.match(r"\s*(#\[|#!\[|//)", lines[first - 2]):
            first -= 1
        # A carriage return alone ends no line for git, but an attribute before one is still an attribute.
        attributes = re.split(r"[\r\n]", code[starts[first - 1] : match.start()])
        if not any(TEST_ATTRIBUTE.match(part) for part in attributes):
            continue
        if any(start < match.start() < stop for start, stop in property_blocks):
            continue
        if KEYWORDS.search(code[match.start() : end + 1]):
            found[name] = (first, line_of(end))
    return found


def changed_lines(base, head):
    """Return {path: set of changed line numbers in head} of the Rust files that differ from the merge base."""
    span = f"{base}...{head}"
    changed = {}
    # With -z each name is exact; in the lines of a diff git quotes some names, and ends others with a tab.
    listing = ["git", "diff", "--name-only", "-z", "--no-renames", "--diff-filter=d", span, "--", "*.rs"]
    for name in subprocess.run(listing, capture_output=True, check=True).stdout.split(b"\0")[:-1]:
        path = name.decode("utf-8", "backslashreplace")
        if CONTROL.search(path) or path.encode() != name:
            raise ValueError(f"a changed file name holds a control character or is not UTF-8: {path!r}")
        for line in read_diff("--no-renames", span, "--", path).split("\n"):
            hunk = HUNK.match(line)
            if hunk:
                start = int(hunk.group(1))
                count = 1 if hunk.group(2) is None else int(hunk.group(2))
                changed.setdefault(path, set()).update(range(start, start + max(count, 1)))
    return changed


def selected_tests(base, head):
    """Return the sorted names of the timing-sensitive tests that the change adds or alters."""
    names = set()
    for path, lines in changed_lines(base, head).items():
        tests = timing_sensitive_tests(git("show", f"{head}:{path}"))
        for name, (first, last) in tests.items():
            if any(first <= number <= last for number in lines):
                names.add(name)
    return sorted(names)


def listed_tests():
    """Return the full path of every test that `cargo test -- --list` finds."""
    result = subprocess.run(
        [CARGO, "test", "--locked", "--", "--list"], capture_output=True, text=True, encoding="utf-8", errors="replace"
    )
    if result.returncode != 0:
        print("| " + inert(result.stdout + result.stderr))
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
    except (subprocess.CalledProcessError, ValueError) as error:
        reason = getattr(error, "stderr", None) or str(error)
        if isinstance(reason, bytes):
            reason = reason.decode("utf-8", "replace")
        print(f"::error::The loaded rerun could not read the change: {inert(reason)}")
        return 2
    if select_only:
        print("\n".join(map(inert, names)))
        return 0
    if not names:
        print("The change adds or alters no timing-sensitive test. Nothing to rerun.")
        return 0
    print(f"Timing-sensitive tests the change adds or alters: {inert(', '.join(names))}")
    try:
        listed = listed_tests()
    except RuntimeError as error:
        print(f"::error::The loaded rerun could not run: {inert(str(error))}.")
        return 2
    paths = []
    for name in names:
        matches = [path for path in listed if path == name or path.endswith("::" + name)]
        if not matches:
            print(f"::warning::{inert(name)} is not in the test list of this platform, so it is not rerun.")
        paths.extend(matches)
    load = start_load()
    failed = []
    try:
        for path in paths:
            for run in range(1, RUNS + 1):
                passed, output, ran = run_once(path)
                if not passed:
                    print("| " + inert(output))
                    print(f"::error::{inert(path)} failed on run {run} of {RUNS} under CPU load.")
                    failed.append(path)
                    break
                if not ran:
                    print(f"::warning::{inert(path)} did not run (it may be ignored), so it is not rerun.")
                    break
            else:
                print(f"Test {inert(path)}: {RUNS} runs passed under CPU load.")
    finally:
        for process in load:
            process.kill()
            process.wait()
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
