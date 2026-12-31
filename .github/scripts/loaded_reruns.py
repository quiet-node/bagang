#!/usr/bin/env python3
"""Rerun the tests of the timing-sensitive files that a pull request changes, under CPU load.

Usage: loaded_reruns.py [--select-only] BASE HEAD

A changed `.rs` file is timing sensitive when its text at HEAD, or at the merge
base of BASE and HEAD, names `tokio::time`, `thread::sleep`, `Instant`,
`reqwest`, or `TcpListener`, comments and strings included. No Rust is read: the
tests of a file are those that `cargo test -- --list` puts under the module path
of the file, so a `#[path]` attribute anywhere in `src` or `tests` is refused. A
file that no target holds by its path, such as a helper in a folder under `tests`
that has no `main.rs`, is named in a warning, and the tests that use it are not
rerun. A target that `Cargo.toml` declares by hand is not read.

When no such file changed, the script ends at once. Otherwise it builds the
tests, starts two busy loops for each CPU core, and runs rounds. One round runs
the tests of each file once, in one process per file with THREADS test threads,
pinned to the first two cores where `taskset` exists, so that it shares those
cores with the loops. Up to RUNS rounds run. No round starts when, as long as the
longest one so far, it would end more than TIME_LIMIT seconds after the first one
began. Fewer than RUNS rounds print a warning, and fewer than MIN_ROUNDS fail the
check: split such a change into smaller pull requests. Property tests run only PROPERTY_CASES cases each. A
failure names the test and the round, and leaves its file out of later rounds. With --select-only, the script prints the selected files and runs
nothing, so that a caller can skip the build when there are none.

Environment: CARGO names the cargo program, `cargo` by default.

Exit codes: 0 when every run passed or no file was selected, 1 when a run
failed or fewer than MIN_ROUNDS rounds fit, 2 when the check could not run.
"""

import os
import re
import shutil
import subprocess
import sys
import time

from fail_before_pass import CheckError, git, say

RUNS = 20
# E08 failed 12 of 70 loaded runs, so 10 rounds catch such a fault in 85 of 100 cases and 20 in 98.
MIN_ROUNDS = 10
THREADS = 8
# The job stops after 30 minutes, and a correct change must end before that.
TIME_LIMIT = 15 * 60
PROPERTY_CASES = "8"
KEYWORDS = re.compile(r"tokio::time|thread::sleep|\bInstant\b|\breqwest\b|\bTcpListener\b")
TEST_ATTRIBUTE = re.compile(r"#\s*\[\s*(?:\w+\s*::\s*)*test\s*[(\]]")
# A `path` attribute, also inside `cfg_attr`, with any blanks, line breaks, and comments between its parts.
GAP = r"(?:\s|//[^\n]*\n|/\*.*?\*/)*"
PATH_ATTRIBUTE = re.compile(rf"#{GAP}!?{GAP}\[{GAP}(?:cfg_attr\b[^\]]*?[(,]{GAP})?path{GAP}=", re.DOTALL)
TARGET = re.compile(r"[A-Za-z0-9_][A-Za-z0-9_-]*")
RESULT = re.compile(r"test result: \w+\. (\d+) passed; \d+ failed; (\d+) ignored")
MODULE = re.compile(r"[A-Za-z_][A-Za-z0-9_]*")
TEST_PATH = re.compile(r"(?:r#)?[A-Za-z_][A-Za-z0-9_]*(?:::(?:r#)?[A-Za-z_][A-Za-z0-9_]*)*")
CARGO = os.environ.get("CARGO", "cargo")


def target_of(path):
    """Return the cargo target that holds the file and the start of the names of its tests, or None."""
    parts = path[: -len(".rs")].split("/")
    if path == "src/lib.rs":
        target, modules = ("--lib",), []
    elif path == "src/main.rs":
        target, modules = ("--bins",), []
    elif parts[0] == "src":
        target, modules = ("--lib",), parts[1:]
    elif parts[0] == "tests" and TARGET.fullmatch(parts[1]):
        target, modules = ("--test", parts[1]), [] if parts[2:] == ["main"] else parts[2:]
    else:
        return None
    if modules[-1:] == ["mod"]:
        modules = modules[:-1]
    if not all(MODULE.fullmatch(module) for module in modules):
        return None
    return target, "".join(module + "::" for module in modules)


def changed_files(merge_base, head):
    """Yield (path at head, path at the merge base or None) for each `.rs` file that was added or changed."""
    fields = git(".", "diff", "--name-status", "-z", "--find-renames", f"{merge_base}..{head}").split("\0")
    index = 0
    while index < len(fields) - 1:
        status = fields[index][0]
        paths = fields[index + 1 : index + (3 if status in "RC" else 2)]
        index += 1 + len(paths)
        if status != "D" and paths[-1].endswith(".rs"):
            yield paths[-1], None if status == "A" else paths[0]


def refuse_path_attributes(head):
    """Raise CheckError for a `path` attribute in `src` or `tests`, which breaks the link between a file and its module."""
    found = subprocess.run(["git", "grep", "-lzw", "path", head, "--", "src", "tests"], capture_output=True, text=True, errors="replace")
    if found.returncode not in (0, 1):
        raise CheckError(f"git grep failed: {found.stderr}")
    for name in filter(None, found.stdout.split("\0")):
        if name.endswith(".rs") and PATH_ATTRIBUTE.search(git(".", "show", name)):
            raise CheckError(f"write no #[path] attribute, because the tests of a file are found by its path: {name}")


def selected_files(base, head):
    """Return {path: (whether it holds a test, its target)} for each changed timing-sensitive file."""
    merge_base = git(".", "merge-base", base, head).strip()
    selected = {}
    for path, old_path in changed_files(merge_base, head):
        source = git(".", "show", f"{head}:{path}")
        before = git(".", "show", f"{merge_base}:{old_path}") if old_path else ""
        if KEYWORDS.search(source) or KEYWORDS.search(before):
            target = target_of(path)
            if target is None and (path.startswith(("src/", "tests/")) or not path.isascii()):
                raise CheckError(f"the module path of this file is not plain ASCII: {path}")
            folder = path.rsplit("/", path.count("/") - 1)[0]
            if path.startswith("tests/") and path.count("/") > 1 and not git(".", "ls-tree", "--name-only", head, f"{folder}/main.rs"):
                target = None  # A helper that test targets share, such as tests/common/mod.rs.
            selected[path] = (bool(TEST_ATTRIBUTE.search(source)), target)
    if selected:
        refuse_path_attributes(head)
    return selected


def listed_tests(target):
    """Return the full path of every test that `cargo test -- --list` finds in the target."""
    result = subprocess.run(
        [CARGO, "test", "--locked", *target, "--", "--list"], capture_output=True, text=True, encoding="utf-8", errors="replace"
    )
    if result.returncode != 0:
        say("| ", result.stdout + result.stderr)
        raise RuntimeError("the tests could not be built or listed")
    return [line[: -len(": test")] for line in result.stdout.split("\n") if line.endswith(": test")]


def tests_of(selected):
    """Return {path: (target, names of its tests)}, and raise RuntimeError where a test could be missed."""
    lists = {}
    groups = {}
    for path, (holds_test, place) in selected.items():
        names = []
        if place:
            target, prefix = place
            if target not in lists:
                lists[target] = listed_tests(target)
            names = [name for name in lists[target] if name.startswith(prefix)]
        if not names and holds_test:
            raise RuntimeError(f"{path} holds a test, but the test list has none under its module path")
        # The list comes from the change's own test binaries, and a name is printed and passed on.
        if not all(TEST_PATH.fullmatch(name) for name in names):
            raise RuntimeError(f"cannot read this test path of {path}; write it plainly, in ASCII")
        if names:
            groups[path] = (target, names)
        else:
            say("Holds no test: " if place else "::warning::No test target holds this file, so the tests that use it are not rerun: ", path)
    return groups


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


def run_once(target, names):
    """Run the tests in one process and return (passed, output)."""
    command = [CARGO, "test", "--locked", *target, "--", "--exact", *names, f"--test-threads={THREADS}", "--color", "never"]
    result = subprocess.run(
        pinned(command), capture_output=True, text=True, encoding="utf-8", errors="replace",
        env={**os.environ, "PROPTEST_CASES": PROPERTY_CASES},
    )
    output = result.stdout + result.stderr
    return result.returncode == 0, output


def run_round(number, groups):
    """Run the tests of each file once. Return the files to leave out of later rounds, and whether all passed."""
    done, all_passed = [], True
    for path, (target, names) in groups.items():
        started = time.monotonic()
        passed, output = run_once(target, names)
        if not passed:
            say("| ", output)
            failed = [name for name in names if re.search(rf"^test {re.escape(name)}(?: - should panic)? \.\.\. FAILED", output, re.M)]
            print(f"::error::{', '.join(failed) or 'A test of ' + path} failed in round {number} of {RUNS} under CPU load.")
            done.append(path)
            all_passed = False
            continue
        result = RESULT.search(output)
        count, ignored = (int(result[1]), int(result[2])) if result else (0, 0)
        if ignored and number == 1:
            print(f"::warning::{path}: {ignored} test(s) are ignored, so they are not rerun.")
        if not count:
            print(f"::warning::{path}: ran no test, so it is not rerun.")
            done.append(path)
        else:
            print(f"Round {number}: {path}: {count} test(s) passed in {time.monotonic() - started:.0f} s.")
    return done, all_passed


def rerun(groups):
    """Run up to RUNS rounds within TIME_LIMIT and return whether enough rounds ran and every run passed."""
    left = dict(groups)
    rounds, longest, all_passed = 0, 0, True
    started = time.monotonic()
    while left and rounds < RUNS and (not rounds or time.monotonic() - started + longest <= TIME_LIMIT):
        rounds += 1
        before = time.monotonic()
        done, passed = run_round(rounds, left)
        longest = max(longest, time.monotonic() - before)
        all_passed = all_passed and passed
        for path in done:
            del left[path]
    minutes = TIME_LIMIT // 60
    if left and rounds < MIN_ROUNDS:
        print(f"::error::Only {rounds} of {RUNS} rounds fit in {minutes} minutes, fewer than {MIN_ROUNDS}: split the change into smaller pull requests.")
        return False
    if left and rounds < RUNS:
        print(f"::warning::{rounds} of {RUNS} rounds ran: no further round fits in {minutes} minutes.")
    elif left:
        print(f"{rounds} of {RUNS} rounds ran.")
    return all_passed


def main(argv):
    sys.stdout.reconfigure(line_buffering=True)
    select_only = argv[1:2] == ["--select-only"]
    args = argv[2:] if select_only else argv[1:]
    if len(args) != 2:
        print(__doc__)
        return 2
    try:
        return check(*args, select_only)
    except CheckError as error:
        say("::error::The loaded rerun could not read the change: ", str(error), sys.stderr)
    except RuntimeError as error:
        say("::error::The loaded rerun could not run: ", str(error))
    except OSError as error:
        say("::error::The loaded rerun could not start a program: ", str(error), sys.stderr)
    return 2


def check(base, head, select_only):
    """Select the files of the change and, unless select_only, rerun their tests. Return the exit code."""
    selected = selected_files(base, head)
    # Every path is checked by target_of or printed as inert text.
    if select_only:
        for path in selected:
            say("selected: ", path)
        return 0
    if not selected:
        print("The change touches no timing-sensitive file. Nothing to rerun.")
        return 0
    say("Timing-sensitive files the change touches: ", ", ".join(selected))
    groups = tests_of(selected)
    load = start_load()
    try:
        passed = rerun(groups)
    finally:
        for process in load:
            process.kill()
            process.wait()
    return 0 if passed else 1


if __name__ == "__main__":
    sys.exit(main(sys.argv))
