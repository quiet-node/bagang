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

# The stand-in cargo lists the tests of the target from LISTED, appends each other run to `runs.log`, and fails on run number FAIL_AT of the process that holds the test FAIL_TEST.
FAKE_CARGO = """#!/usr/bin/env python3
import json, os, sys
args = sys.argv[1:]
split = args.index("--")
target = " ".join(args[2:split])
tail = args[split + 1:]
if "--list" in tail:
    if "LIST_FAILS" in os.environ:
        print(os.environ["LIST_FAILS"])
        sys.exit(1)
    print("\\n".join(path + ": test" for path in json.loads(os.environ["LISTED"]).get(target, [])))
    sys.exit(0)
names = [a for a in tail[tail.index("--exact") + 1:tail.index("--color")] if a != "--test-threads=8"]
entry = [target, names, "--test-threads=8" in tail, os.environ.get("PROPTEST_CASES")]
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

LISTED = {
    "--lib": ["a::tests::waits", "a::other::tests::more", "ab::tests::not_of_a", "plain::adds", "b::t", "c::t"],
    "--test engine": ["flows::adds", "start::adds"],
    "--test one": ["adds"],
    "--bins": ["starts"],
}

A = ("--lib", ("a::tests::waits", "a::other::tests::more"))
TESTS_OF_A = ("--lib", ("a::tests::waits",))
FLOWS = ("--test engine", ("flows::adds",))
CHANGED = TIMED.replace("(1)", "(2)")

# Each case: name, files of the change ({path: text, or None to delete}), environment, expected exit code, processes as {(target, names): runs}, and text the output must hold.
CASES = [
    ("no change reruns nothing", {}, {}, 0, {}, "Nothing to rerun"),
    ("a changed test file reruns its module", {"src/a/tests.rs": CHANGED}, {}, 0, {TESTS_OF_A: 20}, "20 of 20 rounds"),
    ("a changed file reruns everything under its module", {"src/a.rs": "// Instant\nmod tests;\n"}, {}, 0, {A: 20}, "Round 20: src/a.rs: 2 test(s) passed in "),
    ("a mod.rs stands for its directory", {"src/a/mod.rs": "// thread::sleep\n"}, {}, 0, {A: 20}, "passed"),
    ("a file under tests picks its binary and module", {"tests/engine/flows.rs": "use std::time::Instant;\n" + PLAIN + "\n"}, {}, 0, {FLOWS: 20}, "passed"),
    ("the main file of a test binary picks the whole binary", {"tests/engine/main.rs": "// TcpListener\n"}, {}, 0, {("--test engine", tuple(LISTED["--test engine"])): 20}, "passed"),
    ("a single test file picks its binary", {"tests/one.rs": "// reqwest!\n" + PLAIN}, {}, 0, {("--test one", ("adds",)): 20}, "passed"),
    ("the crate root picks the whole library", {"src/lib.rs": "// Instant\n"}, {}, 0, {("--lib", tuple(LISTED["--lib"])): 20}, "passed"),
    ("a file that names no keyword is not selected", {"src/plain.rs": PLAIN + "\n// more\n"}, {}, 0, {}, "Nothing to rerun"),
    ("a removed keyword still selects", {"src/a/tests.rs": PLAIN}, {}, 0, {TESTS_OF_A: 20}, "passed"),
    ("a renamed file is read under its old name", {"src/a/tests.rs": None, "src/b.rs": TIMED.replace("tokio::time::sleep", "pause")}, {}, 0, {("--lib", ("b::t",)): 20}, "passed"),
    ("a deleted file is not selected", {"src/a/tests.rs": None}, {}, 0, {}, "Nothing to rerun"),
    ("a selected file without a test says so", {"src/c/helpers.rs": "// Instant\n"}, {}, 0, {}, "Holds no test: src/c/helpers.rs"),
    ("a file whose tests are not listed is refused", {"src/d.rs": "// Instant\n" + PLAIN}, {}, 2, {}, "src/d.rs holds a test"),
    ("a file that lost its tests to no list is fine", {"src/plain.rs": None, "src/e.rs": "// Instant\n"}, {}, 0, {}, "Holds no test: src/e.rs"),
    ("a test outside src and tests is refused", {"build.rs": "// Instant\n" + PLAIN}, {}, 2, {}, "build.rs holds a test"),
    ("a path attribute is refused", {"src/a/tests.rs": CHANGED, "src/f.rs": '#[path = "g.rs"]\nmod f;\n'}, {}, 2, {}, "#[path]"),
    ("a path attribute inside cfg_attr is refused", {"src/a/tests.rs": CHANGED, "src/f.rs": '#[cfg_attr(unix, path = "g.rs")]\nmod f;\n'}, {}, 2, {}, "#[path]"),
    ("a module name that is not ASCII is refused", {"src/n\u00e9.rs": "// Instant\n"}, {}, 2, {}, "not plain ASCII"),
    ("a listed line that is no test path is refused", {"src/a/tests.rs": CHANGED}, {"LISTED": json.dumps({"--lib": ["a::tests::::error::forged"]})}, 2, {}, "cannot read this test path"),
    ("a failed test list stops the check", {"src/a/tests.rs": CHANGED}, {"LIST_FAILS": "::error::forged"}, 2, {}, "| ::error::forged"),
    ("a failure names the test and the run", {"src/a/tests.rs": CHANGED}, {"FAIL_TEST": "a::tests::waits", "FAIL_AT": "7"}, 1, {TESTS_OF_A: 7}, "a::tests::waits failed in round 7 of 20"),
    ("what a failing test prints starts no GitHub command", {"src/a/tests.rs": CHANGED}, {"FAIL_TEST": "a::tests::waits", "FAIL_AT": "1", "PRINTS": "::error::forged\r::error::again\n"}, 1, {TESTS_OF_A: 1}, "| ::error::forged\n| ::error::again"),
    ("the binary's main file picks the binaries", {"src/main.rs": "// Instant\n"}, {}, 0, {("--bins", ("starts",)): 20}, "passed"),
    ("a failing should_panic test is named", {"src/a/tests.rs": CHANGED}, {"FAIL_TEST": "a::tests::waits", "FAIL_AT": "1", "SUFFIX": " - should panic"}, 1, {TESTS_OF_A: 1}, "::error::a::tests::waits failed"),
    ("an ignored test is named as not rerun", {"src/a.rs": "// Instant\nmod tests;\n"}, {"RESULT": "1 passed; 0 failed; 1 ignored"}, 0, {A: 20}, "::warning::src/a.rs: 1 test(s) are ignored"),
    ("a helper of tests alone passes with a warning", {"tests/common/mod.rs": "// Instant\n"}, {}, 0, {}, "::warning::No test target holds this file, so the tests that use it are not rerun: tests/common/mod.rs"),
    ("a helper does not stop the rerun of a timing file", {"tests/common/mod.rs": "// Instant\n", "src/a/tests.rs": CHANGED}, {}, 0, {TESTS_OF_A: 20}, "are not rerun: tests/common/mod.rs"),
    ("a file under src/bin has no target", {"src/bin/tool.rs": "// Instant\n"}, {}, 0, {}, "Holds no test: src/bin/tool.rs"),
    ("a path attribute under tests is refused", {"src/a/tests.rs": CHANGED, "tests/engine/g.rs": '#[path = "h.rs"]\nmod g;\n'}, {}, 2, {}, "#[path]"),
    ("an inner path attribute is refused", {"src/a/tests.rs": CHANGED, "src/f.rs": '#![path = "g.rs"]\n'}, {}, 2, {}, "#[path]"),
    ("a path attribute over several lines is refused", {"src/a/tests.rs": CHANGED, "src/f.rs": '#[\n    path\n    = "g.rs"\n]\nmod f;\n'}, {}, 2, {}, "#[path]"),
    ("a path attribute with comments is refused", {"src/a/tests.rs": CHANGED, "src/f.rs": '#/* a */[ // b\n path /* c */ = "g.rs"]\nmod f;\n'}, {}, 2, {}, "#[path]"),
    ("a plain variable called path is no attribute", {"src/a/tests.rs": CHANGED, "src/f.rs": 'fn f() {\n    let path = "g.rs";\n}\n'}, {}, 0, {TESTS_OF_A: 20}, "passed"),
    ("a module name with a dash is refused", {"src/a-b.rs": "// Instant\n"}, {}, 2, {}, "not plain ASCII"),
    ("a name that is not ASCII outside src and tests is refused", {"n\u00e9.rs": "// Instant\n"}, {}, 2, {}, "not plain ASCII"),
    ("an added line that looks like a file header hides nothing", {"src/a/tests.rs": TIMED + "/*\n++ /dev/null\n*/\n"}, {}, 0, {TESTS_OF_A: 20}, "passed"),
    ("an attribute that turns diffs off hides nothing", {"src/a/tests.rs": CHANGED, ".gitattributes": "*.rs -diff\n"}, {}, 0, {TESTS_OF_A: 20}, "passed"),
    ("tests that are all ignored are not rerun", {"src/a/tests.rs": CHANGED}, {"RESULT": "0 passed; 0 failed; 1 ignored"}, 0, {TESTS_OF_A: 1}, "ran no test"),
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
            env={**os.environ, "CARGO": str(cargo), "LISTED": json.dumps(LISTED), **environment},
        )
        log = repo / "runs.log"
        entries = [json.loads(line) for line in log.read_text().splitlines()] if log.exists() else []
        return result.returncode, result.stdout, result.stderr, entries


def run_timed(seconds, failing=""):
    """Run the check on two files of one test each, every process of which takes this long on a stand-in clock."""
    clock = [0.0]
    started = []

    def run_once(target, names):
        clock[0] += seconds
        started.append(names[0])
        result = f"test {names[0]} ... FAILED\n" if names[0] in failing else "test result: ok. 1 passed; 0 failed; 0 ignored\n"
        return names[0] not in failing, result

    check = importlib.import_module("loaded_reruns")
    check.selected_files = lambda base, head: {"src/a.rs": None, "src/b.rs": None}
    check.tests_of = lambda selected: {"src/a.rs": (("--lib",), ["a::t"]), "src/b.rs": (("--lib",), ["b::t"])}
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
        runs = Counter((target, tuple(names)) for target, names, _, _ in entries)
        report(name, expected, code, out + err, code == expected and runs == processes and text in out + err)
        if entries:
            report(f"{name}: eight threads and few property cases", True, entries[0][2:], out, entries[0][2:] == [True, "8"])
    code, out, err, entries = run_case({"src/a/tests.rs": CHANGED}, {}, flags=("--select-only",))
    report("select-only prints the files and runs nothing", 0, code, out + err, code == 0 and out == "selected: src/a/tests.rs\n" and not entries)
    code, out, err, _ = run_case({"src/n\u00e9.rs": "// Instant\n"}, {}, flags=("--select-only",))
    report("a refused selection says why on standard error", 2, code, out + err, code == 2 and "not plain ASCII" in err)
    for flags in (("--select-only",), ()):
        code, out, err, _ = run_case({"::error::x.rs": "// Instant\n"}, {}, flags=flags)
        forged = [line for line in (out + err).splitlines() if line.startswith("::") and not line.startswith("::warning::No test target")]
        report(f"a file name starts no GitHub command {flags}", 0, code, out + err, code == 0 and not forged and "x.rs" in out)
    for folder in ("::error::forged", "-x", "a*"):
        for flags in (("--select-only",), ()):
            code, out, err, entries = run_case({f"tests/{folder}/main.rs": "// Instant\n"}, {}, flags=flags)
            forged = [line for line in (out + err).splitlines() if line.startswith("::") and not line.startswith("::error::The loaded rerun")]
            report(f"a folder under tests named {folder} is refused {flags}", 2, code, out + err, code == 2 and not forged and not entries)
    code, out, err, _ = run_case({"src/a/tests.rs": CHANGED}, {"CARGO": "/nonexistent/cargo"})
    report("a missing cargo program is no failed run", 2, code, out + err, code == 2 and "could not start" in out + err and "failed in round" not in out + err)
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
