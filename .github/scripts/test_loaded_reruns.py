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
if "--list" in args and "LIST_FAILS" in os.environ:
    print(os.environ["LIST_FAILS"])
    sys.exit(1)
if "--list" in args:
    print("\\n".join(path + ": test" for path in os.environ["LISTED"].split(",")))
    sys.exit(0)
path = args[args.index("--exact") + 1]
with open("runs.log", "a") as log:
    log.write(path + "\\n")
sys.stdout.write(os.environ.get("PRINTS", ""))
count = open("runs.log").read().split().count(path)
if os.environ.get("FAIL_TEST") == path and count == int(os.environ["FAIL_AT"]):
    print("test " + path + " ... FAILED")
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
        "what a failing test prints starts no GitHub command",
        with_added(NEW_TIMED), {"FAIL_TEST": "mod_a::tests::new_test", "FAIL_AT": "1", "PRINTS": "::error::forged\r::error::again"}, 1,
        {"mod_a::tests::new_test": 1}, "| ::error::forged\n| ::error::again",
    ),
    (
        "GIT_DIFF_OPTS does not widen the changed lines",
        BASE_SOURCE.replace("from_millis(1)", "from_millis(2)"), {"GIT_DIFF_OPTS": "--unified=20"}, 0, {}, "Nothing to rerun",
    ),
    (
        "lone carriage returns do not shift the lines of a test",
        "//" + " a\r" * 40 + "\n" + BASE_SOURCE.replace("< 5", "< 6"), {}, 0, {"mod_a::tests::waits_for_the_server": 20}, "20 runs passed",
    ),
    (
        "a test attribute after code and a lone carriage return is read",
        with_added("fn other() {}\r" + NEW_TIMED), {}, 0, {"mod_a::tests::new_test": 20}, "20 runs passed",
    ),
    (
        "an added line that looks like a file header does not drop the lines after it",
        "/*\n++ /dev/null\n*/\n" + BASE_SOURCE.replace("< 5", "< 6"), {}, 0, {"mod_a::tests::waits_for_the_server": 20}, "20 runs passed",
    ),
    (
        "a test missing from the list is skipped with a warning",
        with_added(NEW_TIMED.replace("new_test", "unlisted_test")), {}, 0, {}, "unlisted_test is not in the test list",
    ),
]


IGNORED_SOURCE = BASE_SOURCE.replace("#[tokio::test]", "#[ignore]\n\n#[tokio::test]", 1)


# Git settings that each change what a plain `git diff` prints.
HOSTILE_SETTINGS = {
    "color.ui": "always", "diff.noprefix": "true", "diff.external": "true", "diff.interHunkContext": "50",
    "diff.algorithm": "patience", "diff.context": "0",
}


def git(repo, *args):
    """Run git in repo and return its standard output."""
    return subprocess.run(
        ["git", "-C", str(repo), *args], capture_output=True, text=True, check=True,
        env={**os.environ, "GIT_AUTHOR_NAME": "t", "GIT_AUTHOR_EMAIL": "t@t", "GIT_COMMITTER_NAME": "t", "GIT_COMMITTER_EMAIL": "t@t"},
    ).stdout


def run_case(source, environment, base="main", flags=(), attributes=None, base_source=BASE_SOURCE, settings=None, output=lambda result: result.stdout + result.stderr):
    """Build the case in a fresh repository and return the check's exit code, output, and runs of each test."""
    with tempfile.TemporaryDirectory() as tmp:
        repo = Path(tmp) / "repo"
        (repo / "src").mkdir(parents=True)
        git(repo, "init", "-q", "-b", "main")
        (repo / "src/lib.rs").write_text(base_source)
        git(repo, "add", "-A")
        git(repo, "commit", "-q", "-m", "base")
        git(repo, "checkout", "-q", "-b", "change")
        if source is not None:
            (repo / "src/lib.rs").write_text(source)
        if attributes is not None:
            (repo / ".gitattributes").write_text(attributes)
        git(repo, "add", "-A")
        git(repo, "commit", "-q", "--allow-empty", "-m", "change")
        for name, value in (settings or {}).items():
            git(repo, "config", name, value)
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
        return result.returncode, output(result), runs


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
    code, output, runs = run_case(with_added(NEW_TIMED), {}, flags=("--select-only",))
    report("selecting only runs nothing", 0, code, output, code == 0 and runs == {} and output.strip() == "new_test")
    code, output, runs = run_case(with_added(NEW_TIMED), {}, flags=("--select-only",), attributes="*.rs -diff\n")
    report("an attribute that turns diffs off hides no test", 0, code, output, code == 0 and output.strip() == "new_test")
    waits = {"mod_a::tests::waits_for_the_server": 20}
    code, output, runs = run_case(BASE_SOURCE, {}, base_source=IGNORED_SOURCE)
    report("a removed attribute selects the test below it", 0, code, output, code == 0 and runs == waits)
    removed = BASE_SOURCE[: BASE_SOURCE.index("#[tokio::test]")] + BASE_SOURCE[BASE_SOURCE.index("#[test]") :]
    code, output, runs = run_case(removed, {})
    report("a removed test selects no other test", 0, code, output, code == 0 and runs == {})
    variables = {"GIT_DIFF_OPTS": "--unified=20", "GIT_EXTERNAL_DIFF": "true"}
    code, output, runs = run_case(BASE_SOURCE.replace("< 5", "< 6"), variables, settings=HOSTILE_SETTINGS)
    report("hostile git settings change no selection", 0, code, output, code == 0 and runs == waits)
    for name, comment in (("opens a block comment", "// a\r/*\n"), ("opens a string", "// a\r\"\n")):
        code, output, runs = run_case(with_added(comment + NEW_TIMED), {})
        report(f"a comment that {name} after a carriage return hides no test", 0, code, output, code == 0 and runs == {"mod_a::tests::new_test": 20})
    code, output, runs = run_case(with_added(NEW_TIMED.replace("\nasync", "\n// a\rb\nasync")), {})
    report("a comment with a carriage return below the attribute hides no test", 0, code, output, code == 0 and runs == {"mod_a::tests::new_test": 20})
    code, output, runs = run_case(with_added(NEW_TIMED), {"LISTED": "::error::forged::new_test,mod_a::tests::new_test"})
    forged = any(line.startswith("::error::forged") for line in output.split("\n"))
    report("a listed line that is no test path stops the rerun", 2, code, output, code == 2 and runs == {} and not forged)
    code, output, _ = run_case(with_added(NEW_TIMED), {"LIST_FAILS": "::error::forged"})
    report("a failed test list starts no GitHub command", 2, code, output, code == 2 and "| ::error::forged" in output)
    with tempfile.TemporaryDirectory() as stubs:
        stub = Path(stubs) / "git"
        stub.write_text("#!/bin/sh\nprintf 'broken\\n::error::forged\\n' >&2\nexit 1\n")
        stub.chmod(0o755)
        code, output, _ = run_case(None, {"PATH": f"{stubs}{os.pathsep}{os.environ['PATH']}"})
        report("a git error starts no GitHub command", 2, code, output, code == 2 and "| ::error::forged" in output)
    with tempfile.TemporaryDirectory() as home:
        (Path(home) / ".gitconfig").write_text("[safe]\n\tdirectory = *\n")
        another_owner = {"GIT_TEST_ASSUME_DIFFERENT_OWNER": "1", "HOME": home}
        code, output, runs = run_case(BASE_SOURCE.replace("< 5", "< 6"), another_owner)
        report("a checkout of another user that safe.directory allows is read", 0, code, output, code == 0 and runs == waits)
    one = {"mod_a::tests::new_test": 20}
    timed = "fn new_test() {\n    let _ = std::time::Instant::now();\n}\n"
    above = "#[cfg_attr(\n    all(),\n    ignore\n)]\n"
    for name, before, after in (
        ("a removed attribute over several lines above the test attribute", above + "#[test]\n" + timed, "#[test]\n" + timed),
        ("a removed attribute over several lines below the test attribute", "#[test]\n" + above + timed, "#[test]\n" + timed),
        ("a changed string in an attribute above a blank line", '#[cfg(feature = "a")]\n\n#[test]\n' + timed, '#[cfg(feature = "b")]\n\n#[test]\n' + timed),
    ):
        code, output, runs = run_case(with_added(after), {}, base_source=with_added(before))
        report(f"{name} selects the test", 0, code, output, code == 0 and runs == one)
    twice = "mod a {\n#[test]\n" + timed + "}\nmod b {\n#[test]\n" + timed + "}\n"
    code, output, runs = run_case(with_added(twice.replace("now();", "now(); let _x = 1;", 1)), {}, base_source=with_added(twice))
    report("two tests with one name stop the rerun", 2, code, output, code == 2 and "src/lib.rs:" in output)
    code, output, runs = run_case(with_added("#[test]\n#[allow(unused,\r unused_mut)]\n" + timed), {})
    report("a carriage return inside an attribute hides no test", 0, code, output, code == 0 and runs == one)
    code, output, runs = run_case(with_added(NEW_TIMED), {"LISTED": "m\u00f3dulo::tests::new_test"})
    report("a test in a module with a non-ASCII name stops the rerun", 2, code, output, code == 2 and "write it plainly" in output)
    for name, added in (
        ("a test attribute on no function", "#[test]\nconst X: u8 = 1;\n"),
        ("a test a macro writes", "macro_rules! t {\n    ($n:ident) => {\n        #[test]\n        fn $n() {}\n    };\n}\n"),
    ):
        code, output, runs = run_case(with_added(added), {}, flags=("--select-only",))
        report(f"{name} stops the selection", 2, code, output, code == 2 and "src/lib.rs:" in output)
    # CI reads the selected names from standard output, so the reason for a refusal goes to standard error.
    code, output, _ = run_case(with_added("#[test]\nconst X: u8 = 1;\n"), {}, flags=("--select-only",), output=lambda result: result.stderr)
    report("a refused selection says why on standard error", 2, code, output, code == 2 and "write it plainly" in output)
    code, output, _ = run_case(None, {}, base="0" * 40)
    report("unknown base commit", 2, code, output, code == 2)
    print(f"{total - failures} of {total} cases passed.")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
