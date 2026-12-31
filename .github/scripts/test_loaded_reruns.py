#!/usr/bin/env python3
"""Run loaded_reruns.py against a table of cases, each in a temporary git repository with a stand-in cargo.

Usage: test_loaded_reruns.py

Each case commits a base, applies a change on a branch, and runs the check with
a stand-in `cargo` that lists a fixed set of tests for each target and records
each process it is asked to start. The time limit cases run the check in this process with a stand-in clock. A case expects the check's exit code, the
processes it started, and text that the output must hold.
"""

import contextlib
import importlib
import io
import json
import os
import shutil
import stat
import subprocess
import sys
import tempfile
import types
from collections import Counter
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
CHECK = Path(__file__).resolve().with_name("loaded_reruns.py")

# The stand-in cargo builds nothing: it reports one stand-in test binary for each target in TESTS.
FAKE_CARGO = """#!/usr/bin/env python3
import json, os, sys
if "RUSTC_BOOTSTRAP" in os.environ or "BUILD_FAILS" in os.environ:
    sys.stderr.write("::error::forged\\n")
    sys.exit(101)
here = os.path.dirname(os.path.abspath(sys.argv[0]))
for label in json.loads(os.environ["TESTS"]):
    kind, name = label.split(":")
    message = {"reason": "compiler-artifact", "profile": {"test": True}, "target": {"kind": [kind], "name": name}}
    print(json.dumps({**message, "executable": os.path.join(here, label)}))
"""
# The stand-in test binary lists its tests of TESTS, appends each other run to `runs.log`, and fails on run number FAIL_AT of the process that holds the test FAIL_TEST.
FAKE_BINARY = """#!/usr/bin/env python3
import json, os, sys
label = os.path.basename(sys.argv[0])
args = sys.argv[1:]
if "--list" in args:
    if os.environ.get("RUSTC_BOOTSTRAP") != "1" or "LIST_FAILS" in os.environ:
        sys.stderr.write("::error::forged\\n")
        sys.exit(101)
    if "LIST_OUTPUT" in os.environ:
        print(os.environ["LIST_OUTPUT"])
        sys.exit(0)
    tests = json.loads(os.environ["TESTS"])[label]
    print(json.dumps({"type": "suite", "event": "discovery"}))
    for name, source, ignore in tests:
        print(json.dumps({"type": "test", "event": "discovered", "name": name, "ignore": ignore, "source_path": source}))
    print(json.dumps({"type": "suite", "event": "completed", "total": len(tests)}))
    sys.exit(0)
names = [a for a in args[args.index("--exact") + 1:args.index("--color")] if a != "--test-threads=8"]
entry = [label, names, "--test-threads=8" in args, os.environ.get("PROPTEST_CASES")]
with open("runs.log", "a") as log:
    log.write(json.dumps(entry) + "\\n")
sys.stdout.write(os.environ.get("PRINTS", ""))
count = sum(json.loads(line)[1] == names for line in open("runs.log"))
if os.environ.get("FAIL_TEST") in names and count == int(os.environ["FAIL_AT"]):
    print("test " + os.environ["FAIL_TEST"] + os.environ.get("SUFFIX", "") + " ... FAILED")
    sys.exit(101)
print("test result: ok. " + os.environ.get("RESULT", str(len(names)) + " passed; 0 failed; 0 ignored"))
"""

TIMED = """// A wait that the runtime's clock ends, long enough in text for git to follow a rename of its file.
#[tokio::test]
async fn waits() {
    tokio::time::sleep(std::time::Duration::from_millis(1)).await;
}
"""
PLAIN = """#[test]
fn adds() {
    assert_eq!(1 + 1, 2);
}
"""

BASE = {
    "src/lib.rs": "mod a;\nmod plain;\n",
    "src/a.rs": "mod tests;\n",
    "src/a/tests.rs": TIMED,
    "src/plain.rs": PLAIN,
    "tests/engine/main.rs": "mod flows;\n",
    "tests/engine/flows.rs": "use std::time::Instant;\n" + PLAIN,
    "tests/one.rs": "// reqwest\n" + PLAIN,
}

# The tests of each binary as [name, the file it is written in, whether it is ignored].
TESTS = {
    "lib:demo": [
        ["a::tests::waits", "src/a/tests.rs", False],
        ["a::other::more", "src/a/other.rs", False],
        ["ab::not_of_a", "src/ab.rs", False],
        ["b::t", "src/b.rs", False],
    ],
    "bin:demo": [["starts", "src/main.rs", False]],
    "test:engine": [["flows::adds", "tests/engine/flows.rs", False], ["start::adds", "tests/engine/start.rs", False]],
    "test:one": [["adds", "tests/one.rs", False]],
}
# One test of the file that the stand-in compiler makes ignored.
WITH_IGNORED = {**TESTS, "lib:demo": [["a::tests::waits", "src/a/tests.rs", False], ["a::tests::slow", "src/a/tests.rs", True]]}
ALL_IGNORED = {**TESTS, "lib:demo": [["a::tests::slow", "src/a/tests.rs", True]]}

A = ("lib:demo", ("a::tests::waits", "a::other::more"))
TESTS_OF_A = ("lib:demo", ("a::tests::waits",))
EVERY_SOURCE = {("lib:demo", ("a::tests::waits", "a::other::more", "ab::not_of_a", "b::t")): 20, ("bin:demo", ("starts",)): 20}
CHANGED = TIMED.replace("(1)", "(2)")
CHANGE = {"src/a/tests.rs": CHANGED}
NONE_WRITTEN = "::warning::No test is written in or under this file, so nothing is rerun for it: "


def listed(*tests):
    """Return the environment in which the library binary prints these lines as its test list."""
    return {"LIST_OUTPUT": "\n".join(json.dumps(line) for line in tests)}


COMPLETED = {"type": "suite", "event": "completed", "total": 1}
CHANGED_OUTPUT = "the compiler changed this experimental output"

# Each case: name, files of the change ({path: text, or None to delete}), environment, expected exit code, processes as {(binary, names): runs}, and text the output must hold.
CASES = [
    ("no change reruns nothing", {}, {}, 0, {}, "Nothing to rerun"),
    ("a changed test file reruns its tests", CHANGE, {}, 0, {TESTS_OF_A: 20}, "20 of 20 rounds"),
    ("a changed file reruns the tests of its module folder", {"src/a.rs": "// Instant\nmod tests;\n"}, {}, 0, {A: 20}, "Round 20: src/a.rs: 2 test(s) passed in "),
    ("a mod.rs stands for its directory", {"src/a/mod.rs": "// thread::sleep\n"}, {}, 0, {A: 20}, "passed"),
    ("the crate root reruns every test under src", {"src/lib.rs": "// Instant\n"}, {}, 0, EVERY_SOURCE, "passed"),
    ("a file under tests reruns its tests", {"tests/engine/flows.rs": "use std::time::Instant;\n" + PLAIN + "\n"}, {}, 0, {("test:engine", ("flows::adds",)): 20}, "passed"),
    ("the main file of a test binary reruns its folder", {"tests/engine/main.rs": "// TcpListener\n"}, {}, 0, {("test:engine", ("flows::adds", "start::adds")): 20}, "passed"),
    ("a single test file reruns its tests", {"tests/one.rs": "// reqwest!\n" + PLAIN}, {}, 0, {("test:one", ("adds",)): 20}, "passed"),
    ("a file that names no keyword is not selected", {"src/plain.rs": PLAIN + "\n// more\n"}, {}, 0, {}, "Nothing to rerun"),
    ("a removed keyword still selects", {"src/a/tests.rs": PLAIN}, {}, 0, {TESTS_OF_A: 20}, "passed"),
    ("a renamed file is read under its old name", {"src/a/tests.rs": None, "src/b.rs": TIMED.replace("tokio::time::sleep", "pause")}, {}, 0, {("lib:demo", ("b::t",)): 20}, "passed"),
    ("a deleted file is not selected", {"src/a/tests.rs": None}, {}, 0, {}, "Nothing to rerun"),
    ("a helper of tests passes with a warning", {"tests/common/mod.rs": "// Instant\n" + PLAIN}, {}, 0, {}, NONE_WRITTEN + "tests/common/mod.rs"),
    ("a helper does not stop the rerun of a timing file", {"tests/common/mod.rs": "// Instant\n", **CHANGE}, {}, 0, {TESTS_OF_A: 20}, NONE_WRITTEN + "tests/common/mod.rs"),
    ("a failure names the test and the round", CHANGE, {"FAIL_TEST": "a::tests::waits", "FAIL_AT": "7"}, 1, {TESTS_OF_A: 7}, "::error::a::tests::waits failed in round 7 of 20"),
    ("a failing should_panic test is named", CHANGE, {"FAIL_TEST": "a::tests::waits", "FAIL_AT": "1", "SUFFIX": " - should panic"}, 1, {TESTS_OF_A: 1}, "::error::a::tests::waits failed"),
    ("what a failing test prints starts no GitHub command", CHANGE, {"FAIL_TEST": "a::tests::waits", "FAIL_AT": "1", "PRINTS": "::error::forged\r::error::again\n"}, 1, {TESTS_OF_A: 1}, "| ::error::forged\n| ::error::again"),
    ("an ignored test is named as not rerun", CHANGE, {"TESTS": json.dumps(WITH_IGNORED)}, 0, {TESTS_OF_A: 20}, "::warning::src/a/tests.rs: 1 test(s) are ignored"),
    ("tests that are all ignored are not rerun", CHANGE, {"TESTS": json.dumps(ALL_IGNORED)}, 0, {}, "1 test(s) are ignored"),
    ("the round line counts the tests that passed", {"src/a.rs": "// Instant\nmod tests;\n"}, {"RESULT": "1 passed; 0 failed; 1 ignored"}, 0, {A: 20}, "Round 1: src/a.rs: 1 test(s) passed"),
    ("a process that ran no test is not rerun", CHANGE, {"RESULT": "0 passed; 0 failed; 1 ignored"}, 0, {TESTS_OF_A: 1}, "ran no test"),
    ("an added line that looks like a file header hides nothing", {"src/a/tests.rs": TIMED + "/*\n++ /dev/null\n*/\n"}, {}, 0, {TESTS_OF_A: 20}, "passed"),
    ("an attribute that turns diffs off hides nothing", {**CHANGE, ".gitattributes": "*.rs -diff\n"}, {}, 0, {TESTS_OF_A: 20}, "passed"),
    ("a failed build stops the check", CHANGE, {"BUILD_FAILS": "1"}, 2, {}, "| ::error::forged"),
    ("a failed test list stops the check", CHANGE, {"LIST_FAILS": "1"}, 2, {}, CHANGED_OUTPUT),
    ("a list that is no JSON stops the check", CHANGE, {"LIST_OUTPUT": "a::tests::waits: test"}, 2, {}, CHANGED_OUTPUT),
    ("a test without its file stops the check", CHANGE, listed({"type": "test", "event": "discovered", "name": "t", "ignore": False}, COMPLETED), 2, {}, CHANGED_OUTPUT),
    ("an absolute file path stops the check", CHANGE, listed({"type": "test", "event": "discovered", "name": "t", "ignore": False, "source_path": "/x/src/a.rs"}, COMPLETED), 2, {}, CHANGED_OUTPUT),
    ("a list with fewer tests than it counts stops the check", CHANGE, listed(COMPLETED), 2, {}, CHANGED_OUTPUT),
    ("a list that does not end stops the check", CHANGE, listed({"type": "suite", "event": "discovery"}), 2, {}, CHANGED_OUTPUT),
    ("a missing cargo program is no failed run", CHANGE, {"CARGO": "/nonexistent/cargo"}, 2, {}, "could not start"),
]


def git(folder, *args):
    subprocess.run(["git", "-c", "user.name=t", "-c", "user.email=t@example.invalid", *args], cwd=folder, check=True, capture_output=True)


def write(folder, files):
    for name, text in files.items():
        path = Path(folder, name)
        if text is None:
            path.unlink()
            continue
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8", newline="")


def run_case(files, environment, base="main", flags=(), path=None):
    """Return the exit code, standard output, standard error, and the processes started."""
    with tempfile.TemporaryDirectory() as folder:
        cargo = Path(folder, "cargo")
        cargo.write_text(FAKE_CARGO)
        cargo.chmod(cargo.stat().st_mode | stat.S_IXUSR)
        for label in TESTS:
            binary = Path(folder, label)
            binary.write_text(FAKE_BINARY)
            binary.chmod(binary.stat().st_mode | stat.S_IXUSR)
        repo = Path(folder, "repo")
        repo.mkdir()
        git(repo, "init", "--initial-branch=main")
        write(repo, BASE)
        git(repo, "add", "-A")
        git(repo, "commit", "-m", "base")
        git(repo, "checkout", "-b", "change")
        write(repo, files)
        git(repo, "add", "-A")
        git(repo, "commit", "--allow-empty", "-m", "change")
        # A stand-in program on the path is put there only for the check, not for the setup above.
        if path:
            environment = {**environment, "PATH": path + os.pathsep + os.environ["PATH"]}
        result = subprocess.run(
            [sys.executable, "-B", str(CHECK), *flags, base, "change"],
            cwd=repo, capture_output=True, text=True, encoding="utf-8",
            env={**os.environ, "CARGO": str(cargo), "TESTS": json.dumps(TESTS), **environment},
        )
        log = repo / "runs.log"
        entries = [json.loads(line) for line in log.read_text().splitlines()] if log.exists() else []
        return result.returncode, result.stdout, result.stderr, entries


def run_timed(seconds, failing=""):
    """Run the check on two files of one test each, every process of which takes this long on a stand-in clock."""
    clock = [0.0]
    started = []

    def run_once(binary, names):
        clock[0] += seconds
        started.append(names[0])
        result = f"test {names[0]} ... FAILED\n" if names[0] in failing else "test result: ok. 1 passed; 0 failed; 0 ignored\n"
        return names[0] not in failing, result

    check = importlib.import_module("loaded_reruns")
    check.selected_files = lambda base, head: ["src/a.rs", "src/b.rs"]
    check.tests_of = lambda selected: {("src/a.rs", "lib"): ["a::t"], ("src/b.rs", "lib"): ["b::t"]}
    check.start_load = lambda: []
    check.run_once = run_once
    check.time = types.SimpleNamespace(monotonic=lambda: clock[0])
    output = io.TextIOWrapper(io.BytesIO(), encoding="utf-8", write_through=True)
    with contextlib.redirect_stdout(output):
        code = check.main(["", "base", "head"])
    return code, output.buffer.getvalue().decode(), Counter(started)


def main():
    results = []

    def report(name, expected, got, output, passed):
        results.append(passed)
        if not passed:
            print(f"FAIL expected {expected}, got {got}: {name}\n{output}")

    for name, files, environment, expected, processes, text in CASES:
        code, out, err, entries = run_case(files, environment)
        runs = Counter((binary, tuple(names)) for binary, names, _, _ in entries)
        report(name, expected, code, out + err, code == expected and runs == processes and text in out + err)
        if entries:
            report(f"{name}: eight threads and few property cases", True, entries[0][2:], out, entries[0][2:] == [True, "8"])
    code, out, err, entries = run_case(CHANGE, {}, flags=("--select-only",))
    report("select-only prints the files and runs nothing", 0, code, out + err, code == 0 and out == "selected: src/a/tests.rs\n" and not entries)
    for flags in (("--select-only",), ()):
        code, out, err, _ = run_case({"::error::x.rs": "// Instant\n"}, {}, flags=flags)
        forged = [line for line in (out + err).splitlines() if line.startswith("::") and not line.startswith(NONE_WRITTEN)]
        report(f"a file name starts no GitHub command {flags}", 0, code, out + err, code == 0 and not forged and "x.rs" in out)
    name = "a\n::error::forged"
    forged_name = {**TESTS, "lib:demo": [[name, "src/a/tests.rs", False]]}
    code, out, err, _ = run_case(CHANGE, {"TESTS": json.dumps(forged_name), "FAIL_TEST": name, "FAIL_AT": "1"})
    lines = [line for line in (out + err).splitlines() if line.startswith("::error::forged")]
    report("a test name starts no GitHub command", 1, code, out + err, code == 1 and not lines)
    broken = '#!/bin/sh\nfor a in "$@"; do [ "$a" = merge-base ] && { echo fatal >&2; echo "::error::forged" >&2; exit 128; }; done\nexec {} "$@"\n'
    with tempfile.TemporaryDirectory() as folder:
        stand_in = Path(folder, "git")
        stand_in.write_text(broken.replace("{}", shutil.which("git")))
        stand_in.chmod(0o755)
        code, out, err, _ = run_case({}, {}, path=folder)
    report("git error text starts no GitHub command", 2, code, out + err, code == 2 and "| ::error::forged" in err)
    code, out, err, _ = run_case({}, {}, base="0" * 40)
    report("unknown base commit", 2, code, out + err, code == 2 and "could not read the change" in err)
    for name, seconds, failing, expected, rounds, text, mark in (
        ("ten rounds pass with a warning", 45, "", 0, (10, 10), "10 of 20 rounds", "::warning::"),
        ("nine rounds are too few", 50, "", 1, (9, 9), "split the change into smaller pull requests", "::error::"),
        ("one round runs however long it takes", 1000, "", 1, (1, 1), "Only 1 of 20 rounds", "::error::"),
        ("no round starts that would end after the time limit", 40, "", 0, (11, 11), "11 of 20 rounds", "::warning::"),
        ("all rounds in time warn of nothing", 1, "", 0, (20, 20), "20 of 20 rounds", None),
        ("a failed file does not stop the rounds of the others", 1, "a::t", 1, (1, 20), "::error::a::t failed", "::error::"),
        ("files that all failed are not also too few rounds", 1, "a::t b::t", 1, (1, 1), "::error::b::t failed", "::error::"),
    ):
        code, out, started = run_timed(seconds, failing)
        marks = {line[: line.index("::", 2) + 2] for line in out.splitlines() if line.startswith("::")}
        passed = code == expected and started == dict(zip(("a::t", "b::t"), rounds)) and text in out
        passed = passed and marks == ({mark} if mark else set()) and ("fewer than" not in out or not failing)
        report(name, expected, code, out, passed)
    print(f"{sum(results)} of {len(results)} cases passed.")
    return 0 if all(results) else 1


if __name__ == "__main__":
    sys.exit(main())
