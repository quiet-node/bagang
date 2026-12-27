#!/usr/bin/env python3
"""Run loaded_reruns.py against a table of cases, each in a temporary git repository with a stand-in cargo.

Usage: test_loaded_reruns.py

Each case commits a base, applies a change on a branch, and runs the check with
a stand-in `cargo` that lists a fixed set of tests and records each test it is
asked to run. A case expects the check's exit code, the number of runs of each
test, and text that the output must hold.
"""

import os
import stat
import subprocess
import sys
import tempfile
from pathlib import Path

CHECK = Path(__file__).resolve().with_name("loaded_reruns.py")

# The stand-in cargo lists LISTED, appends each test it is asked to run to `runs.log`, and fails on run number FAIL_AT of the test FAIL_TEST.
FAKE_CARGO = """#!/usr/bin/env python3
import os, sys
args = sys.argv[1:]
if "--list" in args:
    if "LIST_FAILS" in os.environ:
        print(os.environ["LIST_FAILS"])
        sys.exit(101)
    print("\\n".join(path + ": test" for path in os.environ["LISTED"].split(",")))
    sys.exit(0)
path = args[args.index("--exact") + 1]
with open("runs.log", "a") as log:
    log.write(path + "\\n")
count = open("runs.log").read().split().count(path)
if os.environ.get("FAIL_TEST") == path and count == int(os.environ["FAIL_AT"]):
    if "FIRST_LINE" in os.environ:
        print(os.environ["FIRST_LINE"])
    print("test " + path + " ... FAILED\\r::error::forged")
    sys.exit(101)
print("test result: ok. 1 passed; 0 failed")
"""

BASE_SOURCE = """use std::time::Instant;

#[tokio::test]
async fn waits_for_the_server() {
    let started = Instant::now();
    run().await;
    assert!(started.elapsed().as_secs() < 5);
}

#[test]
fn adds_two_numbers() {
    assert_eq!(1 + 1, 2);
}

fn helper() {
    std::thread::sleep(std::time::Duration::from_millis(1));
}
"""

LISTED = "mod_a::tests::waits_for_the_server,mod_a::tests::adds_two_numbers,mod_a::tests::new_test,mod_a::tests::slow_property"


def with_added(text):
    """Return the base source with text appended."""
    return BASE_SOURCE + "\n" + text


NEW_TIMED = """#[tokio::test]
async fn new_test() {
    tokio::time::sleep(std::time::Duration::from_millis(1)).await;
}
"""

# Each case: name, new source of src/lib.rs (None leaves the base), environment, expected exit code, runs of each test as {name: count}, and text the output must hold.
CASES = [
    ("no change reruns nothing", None, {}, 0, {}, "Nothing to rerun"),
    ("an added test that waits on tokio time", with_added(NEW_TIMED), {}, 0, {"mod_a::tests::new_test": 20}, "20 runs passed"),
    (
        "an added test that uses neither time nor sockets",
        with_added("#[test]\nfn new_test() {\n    assert_eq!(2 + 2, 4);\n}\n"),
        {}, 0, {}, "Nothing to rerun",
    ),
    (
        "a changed line in a sleeping test selects it and not the unchanged one",
        BASE_SOURCE.replace("< 5", "< 6"), {}, 0, {"mod_a::tests::waits_for_the_server": 20}, "20 runs passed",
    ),
    (
        "a deleted line inside a sleeping test selects it",
        BASE_SOURCE.replace("    run().await;\n", ""), {}, 0, {"mod_a::tests::waits_for_the_server": 20}, "20 runs passed",
    ),
    (
        "a changed helper that is not a test is not rerun",
        BASE_SOURCE.replace("from_millis(1)", "from_millis(2)"), {}, 0, {}, "Nothing to rerun",
    ),
    (
        "a keyword in a comment or a string is not a use",
        with_added('#[test]\nfn new_test() {\n    // An Instant is not used here.\n    let text = "reqwest and TcpListener";\n    assert!(!text.is_empty());\n}\n'),
        {}, 0, {}, "Nothing to rerun",
    ),
    (
        "a property test is not rerun",
        with_added("proptest! {\n    #[test]\n    fn new_test(count in 0..9) {\n        let started = Instant::now();\n        prop_assert!(count < 10);\n    }\n}\n"),
        {}, 0, {}, "Nothing to rerun",
    ),
    (
        "a std thread sleep selects a plain test",
        with_added("#[test]\nfn new_test() {\n    std::thread::sleep(std::time::Duration::from_millis(1));\n}\n"),
        {}, 0, {"mod_a::tests::new_test": 20}, "20 runs passed",
    ),
    (
        "a failure names the test and the run",
        with_added(NEW_TIMED), {"FAIL_TEST": "mod_a::tests::new_test", "FAIL_AT": "7"}, 1,
        {"mod_a::tests::new_test": 7}, "mod_a::tests::new_test failed on run 7 of 20",
    ),
    (
        "what a failing test prints starts no command for GitHub",
        with_added(NEW_TIMED), {"FAIL_TEST": "mod_a::tests::new_test", "FAIL_AT": "1"}, 1,
        {"mod_a::tests::new_test": 1}, "\n| ::error::forged",
    ),
    (
        "the first line a failing test prints is marked as its output",
        with_added(NEW_TIMED), {"FAIL_TEST": "mod_a::tests::new_test", "FAIL_AT": "1", "FIRST_LINE": "::error::first"}, 1,
        {"mod_a::tests::new_test": 1}, "\n| ::error::first\n",
    ),
    (
        "a listed test whose path looks like a command starts none",
        with_added(NEW_TIMED), {"LISTED": "::error::x::new_test"}, 0,
        {"::error::x::new_test": 20}, "\nTest ::error::x::new_test: 20 runs passed",
    ),
    (
        "what a failing test listing prints is marked as its output",
        with_added(NEW_TIMED), {"LIST_FAILS": "::error::forged"}, 2, {}, "\n| ::error::forged",
    ),
    (
        "a setting that colours diffs hides no changed line",
        with_added(NEW_TIMED), {"GIT_CONFIG_COUNT": "1", "GIT_CONFIG_KEY_0": "color.diff", "GIT_CONFIG_VALUE_0": "always"}, 0, {"mod_a::tests::new_test": 20}, "20 runs passed",
    ),
    (
        "a carriage return in an added line forges no changed line",
        BASE_SOURCE + "// x\r@@ -1 +3,6 @@\n", {}, 0, {}, "Nothing to rerun",
    ),
    (
        "carriage returns above a changed test do not shift its lines",
        BASE_SOURCE + "// a\r b\r c\r d\r e\r f\r g\n" + NEW_TIMED, {}, 0, {"mod_a::tests::new_test": 20}, "20 runs passed",
    ),
    (
        "a test missing from the list is skipped with a warning",
        with_added(NEW_TIMED.replace("new_test", "unlisted_test")), {}, 0, {}, "unlisted_test is not in the test list",
    ),
]


def git(repo, *args):
    """Run git in repo and return its standard output."""
    return subprocess.run(
        ["git", "-C", str(repo), *args], capture_output=True, text=True, check=True,
        env={**os.environ, "GIT_AUTHOR_NAME": "t", "GIT_AUTHOR_EMAIL": "t@t", "GIT_COMMITTER_NAME": "t", "GIT_COMMITTER_EMAIL": "t@t"},
    ).stdout


def run_case(source, environment, base="main", flags=(), path="src/lib.rs", attributes=None):
    """Build the case in a fresh repository and return the check's exit code, output, and runs of each test."""
    with tempfile.TemporaryDirectory() as tmp:
        repo = Path(tmp) / "repo"
        (repo / "src").mkdir(parents=True)
        git(repo, "init", "-q", "-b", "main")
        (repo / "src/lib.rs").write_text(BASE_SOURCE)
        git(repo, "add", "-A")
        git(repo, "commit", "-q", "-m", "base")
        git(repo, "checkout", "-q", "-b", "change")
        if source is not None:
            (repo / path).write_text(source)
        if attributes:
            (repo / ".gitattributes").write_text(attributes)
        git(repo, "add", "-A")
        git(repo, "commit", "-q", "--allow-empty", "-m", "change")
        fake = Path(tmp) / "cargo"
        fake.write_text(FAKE_CARGO)
        fake.chmod(fake.stat().st_mode | stat.S_IEXEC)
        result = subprocess.run(
            [sys.executable, str(CHECK), *flags, base, "change"], cwd=repo, capture_output=True, text=True,
            env={**os.environ, "CARGO": str(fake), "LISTED": LISTED, **environment},
        )
        log = repo / "runs.log"
        runs = {}
        for path in log.read_text().split() if log.exists() else []:
            runs[path] = runs.get(path, 0) + 1
        return result.returncode, result.stdout + result.stderr, runs


def main():
    failures = 0
    total = 0

    def report(name, expected, code, output, ok):
        nonlocal failures, total
        total += 1
        print(f"{'ok' if ok else 'FAIL':4} expected {expected}, got {code}: {name}")
        if not ok:
            failures += 1
            print(output)

    for name, source, environment, expected, runs_expected, text in CASES:
        code, output, runs = run_case(source, environment)
        report(name, expected, code, output, code == expected and runs == runs_expected and text in output)
    # Names that git quotes, or ends with a tab, in the lines of a diff, names that reading text would change, and
    # files that git would show without their lines.
    new_files = [(f"a new file {path!r}", NEW_TIMED, {"path": path}) for path in
                 ("src/café.rs", "src/two words.rs", 'src/a"b.rs', "src/a\\b.rs")]
    new_files += [
        ("a file that the attributes hide from a diff", NEW_TIMED, {"path": "src/a.rs", "attributes": "*.rs -diff\n"}),
        ("a file that holds a NUL byte", "// \0\n" + NEW_TIMED, {"path": "src/a.rs"}),
        ("a file where a carriage return alone follows the attribute", NEW_TIMED.replace("]\n", "]\r", 1), {"path": "src/a.rs"}),
    ]
    for name, source, options in new_files:
        code, output, runs = run_case(source, {}, **options)
        report(f"a timed test in {name} is rerun", 0, code, output, code == 0 and runs == {"mod_a::tests::new_test": 20})
    code, output, runs = run_case(with_added(NEW_TIMED), {}, flags=("--select-only",))
    report("selecting only runs nothing", 0, code, output, code == 0 and runs == {} and output.strip() == "new_test")
    code, output, _ = run_case(None, {}, base="0" * 40)
    report("unknown base commit", 2, code, output, code == 2 and "could not read the change: fatal:" in output)
    for what, path, shown in [("a control character", "src/a\rb.rs", "'src/a\\rb.rs'"), ("a byte that is not UTF-8", "src/a\udcffb.rs", "'src/a\\\\xffb.rs'")]:
        code, output, _ = run_case(NEW_TIMED, {}, path=path)
        report(f"a changed file name with {what} stops the rerun", 2, code, output,
               code == 2 and f"holds a control character or is not UTF-8: {shown}" in output)
    print(f"{total - failures} of {total} cases passed.")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
