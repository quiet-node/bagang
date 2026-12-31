#!/usr/bin/env python3
"""Rerun the tests of the timing-sensitive files that a pull request changes, under CPU load.

Usage: loaded_reruns.py [--select-only] BASE HEAD

A changed `.rs` file is timing sensitive when its text at HEAD, or at the merge
base of BASE and HEAD, names `tokio::time`, `thread::sleep`, `Instant`,
`reqwest`, or `TcpListener`, comments and strings included. No Rust is read: the
tests of a file are those that the built test binaries report as written in it or
in its module folder. A selected file with none is named in a warning. This check
finds unstable tests; it is no defense against somebody who hides one on purpose.

The listing with the file of each test is an experimental output of the test
harness, allowed by RUSTC_BOOTSTRAP for that call alone. The compiler is pinned,
and an upgrade that changes the output stops this check with exit code 2.

When no such file changed, the script ends at once. Otherwise it builds the
tests, starts two busy loops for each CPU core, and runs rounds. One round runs
the tests of each file once, in one process per file and binary with THREADS
test threads, pinned to the first two cores where `taskset` exists, so that it
shares those cores with the loops. Up to RUNS rounds run. No round starts when,
as long as the longest one so far, it would end more than TIME_LIMIT seconds
after the first one began. Fewer than RUNS rounds print a warning, and fewer
than MIN_ROUNDS fail the check: split such a change into smaller pull requests.
Property tests run only PROPERTY_CASES cases each. A failure names the test and
the round, and leaves its file out of later rounds. With --select-only, the
script prints the selected files and runs nothing, so that a caller can skip the
build when there are none.

Environment: CARGO names the cargo program, `cargo` by default.

Exit codes: 0 when every run passed or no file was selected, 1 when a run
failed or fewer than MIN_ROUNDS rounds fit, 2 when the check could not run.
"""

import json
import os
import re
import shutil
import subprocess
import sys
import time

from fail_before_pass import BuildError, CheckError, build, git, say

RUNS = 20
# E08 failed 12 of 70 loaded runs, so 10 rounds catch such a fault in 85 of 100 cases and 20 in 98.
MIN_ROUNDS = 10
THREADS = 8
# The job stops after 30 minutes, and a correct change must end before that.
TIME_LIMIT = 15 * 60
PROPERTY_CASES = "8"
KEYWORDS = re.compile(r"tokio::time|thread::sleep|\bInstant\b|\breqwest\b|\bTcpListener\b")
RESULT = re.compile(r"test result: \w+\. (\d+) passed")
CHANGED_OUTPUT = "the compiler changed this experimental output"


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


def selected_files(base, head):
    """Return each changed timing-sensitive file."""
    merge_base = git(".", "merge-base", base, head).strip()
    selected = []
    for path, old_path in changed_files(merge_base, head):
        source = git(".", "show", f"{head}:{path}")
        before = git(".", "show", f"{merge_base}:{old_path}") if old_path else ""
        if KEYWORDS.search(source) or KEYWORDS.search(before):
            selected.append(path)
    return selected


def listed_tests(binary):
    """Return (name, file it is written in, whether it is ignored) for each test of the built binary."""
    result = subprocess.run(
        [binary, "--list", "--format", "json", "-Z", "unstable-options"],
        capture_output=True, text=True, encoding="utf-8", errors="replace", env={**os.environ, "RUSTC_BOOTSTRAP": "1"},
    )
    tests, total = [], None
    try:
        if result.returncode != 0:
            raise ValueError
        for line in filter(None, result.stdout.split("\n")):
            message = json.loads(line)
            if message["type"] == "test":
                name, source, ignored = message["name"], message["source_path"], message["ignore"]
                if source.startswith("/"):
                    raise ValueError
                tests.append((name, source, ignored))
            elif message["event"] == "completed":
                total = message["total"]
        if total != len(tests):
            raise ValueError
    except (ValueError, KeyError, TypeError, AttributeError):
        say("| ", result.stdout[-2000:] + result.stderr[-2000:])
        raise RuntimeError(f"the tests could not be listed: {CHANGED_OUTPUT}") from None
    return tests


def tests_of(selected):
    """Build the tests and return {(path, binary): names of the tests written in the file or its module folder}."""
    binaries = build(".", None)
    listed = {binary: listed_tests(binary) for _, binary in sorted(binaries.items())}
    groups = {}
    for path in selected:
        parent, _, name = path.rpartition("/")
        folder = (parent if name in ("lib.rs", "main.rs", "mod.rs") else path[: -len(".rs")]) + "/"
        found = ignored = 0
        for binary, tests in listed.items():
            written = [(name, skip) for name, source, skip in tests if source == path or source.startswith(folder)]
            found += len(written)
            names = [name for name, skip in written if not skip]
            ignored += len(written) - len(names)
            if names:
                groups[path, binary] = names
        if ignored:
            say(f"::warning::{path}: {ignored} test(s) are ignored, so they are not rerun.")
        if not found:
            say("::warning::No test is written in or under this file, so nothing is rerun for it: ", path)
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


def run_once(binary, names):
    """Run the tests in one process and return (passed, output)."""
    command = [binary, "--exact", *names, f"--test-threads={THREADS}", "--color", "never"]
    result = subprocess.run(
        pinned(command), capture_output=True, text=True, encoding="utf-8", errors="replace",
        env={**os.environ, "PROPTEST_CASES": PROPERTY_CASES},
    )
    output = result.stdout + result.stderr
    return result.returncode == 0, output


def run_round(number, groups):
    """Run the tests of each file once. Return the files to leave out of later rounds, and whether all passed."""
    done, all_passed = [], True
    for (path, binary), names in groups.items():
        started = time.monotonic()
        passed, output = run_once(binary, names)
        if not passed:
            say("| ", output)
            failed = [name for name in names if re.search(rf"^test {re.escape(name)}(?: - should panic)? \.\.\. FAILED", output, re.M)]
            say("::error::", f"{', '.join(failed) or 'A test of ' + path} failed in round {number} of {RUNS} under CPU load.")
            done.append((path, binary))
            all_passed = False
            continue
        result = RESULT.search(output)
        if result and int(result[1]):
            say(f"Round {number}: ", f"{path}: {result[1]} test(s) passed in {time.monotonic() - started:.0f} s.")
        else:
            say("::warning::", f"{path}: ran no test, so it is not rerun.")
            done.append((path, binary))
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
        for key in done:
            del left[key]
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
    except BuildError as error:
        say("| ", str(error))
        print("::error::The loaded rerun could not build the tests.")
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
