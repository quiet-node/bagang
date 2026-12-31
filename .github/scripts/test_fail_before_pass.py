#!/usr/bin/env python3
"""Test fail_before_pass.py: its pure functions in a table, and the whole check on small crates.

Usage: test_fail_before_pass.py

CI_WORKFLOW names the workflow file whose fail-before-pass job is checked,
`.github/workflows/fail-before-pass.yml` by default.

The first part checks each verdict and rule on text, and the shape of the job in the
workflow. The second part builds a
throwaway git repository holding a small crate, applies a change on a branch, runs
the check as CI does, and expects its exit code (0 passes or skips, 1 refuses, 2
could not run) and text that the output must hold. Every case, whatever its exit code,
gives the check an empty temporary directory and fails when the check leaves a file or a
folder there, changes which git worktrees the repository lists, or changes a folder of
someone else, unless the case expects it.
The last case fails when this file itself leaves something in its temporary directory.
"""

import contextlib
import importlib.util
import io
import os
import re
import shlex
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path
from types import SimpleNamespace

import yaml

CHECK = Path(__file__).resolve().with_name("fail_before_pass.py")
spec = importlib.util.spec_from_file_location("fail_before_pass", CHECK)
fbp = importlib.util.module_from_spec(spec)
spec.loader.exec_module(fbp)
WORKFLOW = Path(os.environ.get("CI_WORKFLOW", CHECK.parents[1] / "workflows" / "fail-before-pass.yml"))
# Every temporary folder of this file is made in this one, and main() requires it empty at the end.
TEMPORARY = tempfile.TemporaryDirectory()
tempfile.tempdir = os.environ["TMPDIR"] = TEMPORARY.name


def result(passed=0, failed=0, ignored=0):
    """Return the result line of a libtest run."""
    return f"test result: ok. {passed} passed; {failed} failed; {ignored} ignored; 0 measured; 0 filtered out"


def fields_of_a_tree(name):
    """Return the file names that git_fields reads from a git tree that holds one file with this name, given as bytes."""
    with tempfile.TemporaryDirectory() as repo:
        def git(*args, data=b""):
            return subprocess.run(["git", *args], cwd=repo, input=data, capture_output=True, check=True).stdout.strip()
        git("init", "-q")
        blob = git("hash-object", "-w", "--stdin")
        tree = git("mktree", "-z", data=b"100644 blob " + blob + b"\t" + name + b"\0")
        return fbp.git_fields(repo, "ls-tree", "-z", "--name-only", tree.decode())


def error_of(call, *args):
    """Return the text of the error that call raises, or the empty string when it raises none."""
    try:
        call(*args)
    except (fbp.CheckError, subprocess.CalledProcessError) as error:
        return str(error)
    return ""


def warning_of_removal(name, error):
    """Return what remove_old_side prints for a folder with this name whose removal raises error."""
    def cleanup():
        raise error
    with contextlib.redirect_stdout(io.StringIO()) as output:
        fbp.remove_old_side(None, SimpleNamespace(name=name, cleanup=cleanup))
    return output.getvalue()


def removal_of_a_folder_that_is_gone():
    """Return what the removal of the check's folder returns when the folder is no longer there."""
    folder = fbp.OwnFolder()
    os.rmdir(folder.name)
    return folder.cleanup()


def removal_while_a_file_goes():
    """Return whether the check's folder is removed when a file in it is deleted by another during the removal."""
    folder = fbp.OwnFolder()
    gone = Path(folder.name, "gone")
    gone.touch()
    unlink = os.unlink

    def late(path, **options):
        if gone.exists():
            unlink(gone)
        unlink(path, **options)

    os.unlink = late
    try:
        folder.cleanup()
    except FileNotFoundError:
        return False
    finally:
        os.unlink = unlink
    return not os.path.exists(folder.name)


def refusal_of_a_linked_parent(content):
    """Return the error of declare_tests_module when the parent module is a link to a file with this content."""
    with tempfile.TemporaryDirectory() as folder:
        outside, checkout = Path(folder, "outside"), Path(folder, "old")
        outside.write_bytes(content)
        (checkout / "src").mkdir(parents=True)
        (checkout / "src/part.rs").symlink_to(outside)
        try:
            fbp.declare_tests_module(checkout, "src/part/tests.rs")
        except (fbp.CheckError, ValueError) as error:
            return str(error)
        return ""


# What the check takes as a test file, and what it does not.
TEST_PATHS = ["src/a/tests.rs", "src/a/tests/b/c.rs", "src/tests.rs", "src/tests/x.rs", "tests/cli.rs", "tests/data.txt"]
OTHER_PATHS = ["other/tests/x.rs", "src/a.rs", "src/a/tests_helper.rs", "src/a/xtests.rs", "src/lib.rs", "src/mytests/x.rs", "src/tests/data.txt"]


def test_files_of_a_repository():
    """Return the paths that the copy to the old side writes, and those that the first commit's diff keeps."""
    with tempfile.TemporaryDirectory() as folder:
        repo, old = Path(folder, "repo"), Path(folder, "old")

        def git(*args):
            return subprocess.run(["git", "-c", "user.name=t", "-c", "user.email=t@t", *args], cwd=repo, capture_output=True, check=True).stdout

        repo.mkdir()
        git("init", "-q")
        git("commit", "-q", "--allow-empty", "-m", "base")
        for path in TEST_PATHS + OTHER_PATHS:
            (repo / path).parent.mkdir(parents=True, exist_ok=True)
            (repo / path).write_text("x\n")
        git("add", "-A")
        git("commit", "-q", "-m", "change")
        subprocess.run(["git", "init", "-q", old], check=True)
        fbp.copy_head_tests(repo, "HEAD", old)
        copied = sorted(path.relative_to(old).as_posix() for path in old.rglob("*") if path.is_file() and ".git" not in path.parts)
        kept = git(*fbp.first_commit_diff("HEAD", "--name-only")[1:]).decode().split()
    return copied, sorted(kept)


def stale_forms_of_a_moved_module():
    """Return the files that are left in an old checkout after the copy, and those that have to be left.

    The checkout holds the other form of each test module that the head moved, which the copy removes. It also
    holds files that stay: product files, names that only look like the other form, and a test file that the
    head removed, because the old code can still declare its module.
    """
    moved = {"src/a/tests/x/mod.rs": "src/a/tests/x.rs", "src/a/tests/y.rs": "src/a/tests/y/mod.rs",
             "src/b/tests/mod.rs": "src/b/tests.rs", "src/c/tests.rs": "src/c/tests/mod.rs",
             "tests/e/common.rs": "tests/e/common/mod.rs", "tests/f/common/mod.rs": "tests/f/common.rs"}
    # What shares only a part of its name with a test module of the head, and a file that the head removed: all stay.
    head = {"src/a/tests/...rs", "src/g/tests/v1.2/mod.rs", "src/h/tests/n.rs", "src/i/tests/common.sh", "tests/mod.rs"}
    kept = ["src/a/mod.rs", "src/d/tests.rs", "src/g/tests/v1.rs", "src/h/tests/n", "src/i/tests/common/mod.rs", "tests.rs"]
    with tempfile.TemporaryDirectory() as folder:
        repo, old = Path(folder, "repo"), Path(folder, "old")

        def git(*args):
            subprocess.run(["git", "-c", "user.name=t", "-c", "user.email=t@t", *args], cwd=repo, capture_output=True, check=True)

        for root, paths in ((repo, [*moved, *head]), (old, [*moved.values(), *kept])):
            for path in paths:
                (root / path).parent.mkdir(parents=True, exist_ok=True)
                (root / path).write_text("x\n")
        git("init", "-q")
        git("add", "-A")
        git("commit", "-q", "-m", "change")
        subprocess.run(["git", "init", "-q", old], check=True)
        subprocess.run(["git", "add", "-A"], cwd=old, check=True)
        fbp.copy_head_tests(repo, "HEAD", old)
        return sorted(path for path in [*moved.values(), *kept] if (old / path).exists()), kept


def first_commit_names(paths):
    """Return the paths that the first commit's diff keeps, of a commit that makes each path a link."""
    with tempfile.TemporaryDirectory() as repo:
        def git(*args):
            return subprocess.run(["git", "-c", "user.name=t", "-c", "user.email=t@t", *args], cwd=repo, capture_output=True, check=True).stdout

        git("init", "-q")
        git("commit", "-q", "--allow-empty", "-m", "base")
        for path in paths:
            (Path(repo) / path).parent.mkdir(parents=True, exist_ok=True)
            (Path(repo) / path).symlink_to("elsewhere")
        git("add", "-A")
        git("commit", "-q", "-m", "change")
        return git(*fbp.first_commit_diff("HEAD", "--name-only")[1:]).decode().split()


PANIC = "thread 'a' (1) panicked at src/tests.rs:3:5:\nassertion `left == right` failed\n  left: 1\n right: 2\n"

# Each case: name, actual, expected.
UNIT_CASES = [
    *((f"a linked parent module {kind} is named and not read", refusal_of_a_linked_parent(content),
       "src/part.rs is a link in the old checkout, so the check does not read or write there")
      for kind, content in (("that is not text", b"\xff\xfe"), ("that declares the tests", b"mod tests;\n"))),
    ("the removal of a folder that is gone does nothing", removal_of_a_folder_that_is_gone(), None),
    ("the removal goes on when a file goes away under it", removal_while_a_file_goes(), True),
    ("a removal that fails in any way prints one harmless warning and raises nothing",
     warning_of_removal("/tmp/\udcff##[error]", Exception("no \udcff\n::error::x")),
     "::warning::The check could not remove /tmp/\\udcff#\\#[error] or its git worktree: no \\udcff\n| ::error::x\n"),
    ("a passing run", fbp.classify(0, result(passed=1)), ("pass", "")),
    ("a failing run keeps its panic message", fbp.classify(101, PANIC + result(failed=1)), ("fail", "assertion `left == right` failed")),
    ("a not yet implemented panic", fbp.classify(101, "panicked at src/lib.rs:2:5:\nnot yet implemented\n" + result(failed=1)), ("unimplemented", "not yet implemented")),
    ("a not implemented panic", fbp.classify(101, "panicked at src/lib.rs:2:5:\nnot implemented: later\n" + result(failed=1)), ("unimplemented", "not implemented: later")),
    ("an ignored test", fbp.classify(0, result(ignored=1)), ("ignored", "")),
    ("a test that was not found", fbp.classify(0, result()), ("absent", "")),
    ("a run with no result line", fbp.classify(-6, "memory allocation failed"), ("crashed", "")),
    ("an ordinary file name is quoted for any shell", fbp.quoted("docs/r\u00e9sum\u00e9 2.md"), "'docs/r\u00e9sum\u00e9 2.md'"),
    ("a file name with a character that cannot be printed, or a byte that is not UTF-8, is shown as its bytes",
     fbp.quoted("a\u3000'\\\n\udce9.md"), r"$'a\xe3\x80\x80\x27\x5c\x0a\xe9.md'"),
    ("bash reads a quoted file name back as it was",
     subprocess.run(["bash", "-c", "printf %s " + fbp.quoted("##[error]'\\\r\n\udce9.md")], capture_output=True).stdout, b"##[error]'\\\r\n\xe9.md"),
    ("a tool's output starts no command of its own", fbp.inert("error: a\r::error::b\n##[error]c"), "error: a\n| ::error::b\n| #\\#[error]c"),
    ("a file name that git lists is read exactly", fields_of_a_tree(b"a\xe9\r\n.md"), ["a\udce9\r\n.md"]),
    ("a git command that fails while it lists file names says why",
     "not-a-commit" in error_of(fbp.git_fields, CHECK.parent, "ls-tree", "-z", "not-a-commit").partition("failed: ")[2], True),
    ("only tests.rs files, the Rust files under a tests folder of src and the tests folder are test files",
     test_files_of_a_repository(), (TEST_PATHS, OTHER_PATHS)),
    ("a test module that moved between x.rs and x/mod.rs, under a tests folder of src or the root, leaves no other form",
     *stale_forms_of_a_moved_module()),
    ("the first commit's changes leave out a link that has the name of the tests folder",
     first_commit_names(["src/a.rs", "tests"]), ["src/a.rs"]),
    ("the docstring names the Rust files under a tests folder as test files",
     "the Rust files under `src/**/tests/`" in " ".join(fbp.__doc__.split()), True),
    ("a ticket from Closes", fbp.ticket_numbers("Closes #12.\n"), [12]),
    ("a ticket from Part of", fbp.ticket_numbers("Part of #7"), [7]),
    ("a ticket named in a link is not a ticket", fbp.ticket_numbers("See #5 and issue 6"), []),
    ("a bug ticket runs the check", fbp.decide_trigger([{"bug"}], "feat/1-x", ["src/a.rs"]), (True, "")),
    ("a money-loss ticket runs the check", fbp.decide_trigger([{"money-loss"}], "feat/1-x", ["tests/a.rs"]), (True, "")),
    ("a fix branch runs the check", fbp.decide_trigger([], "fix/1-x", ["src/a.rs"]), (True, "")),
    ("a flaky-test ticket skips it", fbp.decide_trigger([{"bug", "flaky-test"}], "fix/1-x", ["src/a.rs"]), (False, "the ticket carries flaky-test")),
    ("a fix branch whose only ticket is flaky-test skips it", fbp.decide_trigger([{"flaky-test"}], "fix/1-x", ["src/a.rs"]), (False, "the ticket carries flaky-test")),
    ("another ticket's flaky-test does not skip a bug ticket", fbp.decide_trigger([{"bug"}, {"flaky-test"}], "feat/1-x", ["src/a.rs"]), (True, "")),
    ("another ticket's flaky-test does not skip a fix branch", fbp.decide_trigger([{"enhancement"}, {"flaky-test"}], "fix/1-x", ["src/a.rs"]), (True, "")),
    ("a change with no src or tests file skips it", fbp.decide_trigger([{"bug"}], "fix/1-x", ["README.md"]), (False, "the change touches no src/ or tests/ file")),
    ("a feature ticket skips it", fbp.decide_trigger([{"enhancement"}], "feat/1-x", ["src/a.rs"])[0], False),
    ("a guard row", fbp.guard_tests("Intro\n\nGuard tests:\n- a::tests::keeps_x: it holds on old code by design\n\nMore"), {"a::tests::keeps_x": "it holds on old code by design"}),
    ("a guard row with no reason is not a guard", fbp.guard_tests("Guard tests:\n- a::tests::keeps_x\n"), {}),
    ("no guard section", fbp.guard_tests("Closes #1"), {}),
    ("a blank line ends the guard list", fbp.guard_tests("Guard tests:\n- a::t: r\n\n- b::u: x\n"), {"a::t": "r"}),
    ("a blank line before the first guard row", fbp.guard_tests("**Guard tests:**\n\n- a::t: r\n"), {"a::t": "r"}),
    ("an added should_panic", fbp.added_should_panic("+#[should_panic]\n+fn x() {}\n"), ["#[should_panic]"]),
    ("an added should_panic in cfg_attr", fbp.added_should_panic("+#[cfg_attr(test, should_panic)]\n"), ["#[cfg_attr(test, should_panic)]"]),
    ("an added should_panic in a cfg_attr over several lines", fbp.added_should_panic("+#[cfg_attr(\n+    test,\n+    should_panic\n+)]\n"), ["should_panic"]),
    ("an added line that looks like a file header", fbp.added_should_panic("diff --git a/x b/x\n+++ b/should_panic\n@@ -0,0 +1 @@\n+++*/ #[should_panic]\n"), ["++*/ #[should_panic]"]),
    ("a should_panic that was already there", fbp.added_should_panic(" #[should_panic]\n-#[should_panic]\n"), []),
    ("fail then fail, pass then pass", fbp.judge(["fail", "fail"], ["pass", "pass"], False), ""),
    ("a pass on old code with no guard", fbp.judge(["pass", "pass"], ["pass", "pass"], False), "the test passes on the old code and is not listed under Guard tests:"),
    ("a pass on old code with a guard", fbp.judge(["pass", "pass"], ["pass", "pass"], True), ""),
    ("an old side that disagrees", fbp.judge(["fail", "pass"], ["pass", "pass"], True), "the old side's runs disagree"),
    ("an absent test on old code", fbp.judge(["absent", "absent"], ["pass", "pass"], False), "the old side's verdict is absent"),
    ("an ignored test on old code", fbp.judge(["ignored", "ignored"], ["pass", "pass"], False), "the old side's verdict is ignored"),
    ("a crash on old code", fbp.judge(["crashed", "crashed"], ["pass", "pass"], False), "the old side's verdict is crashed"),
    ("an unimplemented panic on old code", fbp.judge(["unimplemented", "unimplemented"], ["pass", "pass"], False), "the old side's verdict is unimplemented"),
    ("a failure at the head", fbp.judge(["fail", "fail"], ["pass", "fail"], False), "the test does not pass at the head (pass, fail)"),
    ("a closed standard output does not change the exit code of a check that could not run",
     subprocess.run(["/bin/sh", "-c", 'exec "$0" "$1" >&-', sys.executable, str(CHECK)], env={}).returncode, 2),
    ("a guard does not excuse a refused verdict", fbp.judge(["absent", "absent"], ["pass", "pass"], True), "the old side's verdict is absent"),
]


def job_steps(workflow, job):
    """Return the text of each step of a job in the workflow text."""
    match = re.search(rf"^  {job}:\n(.*?)(?=^  \S|\Z)", workflow, re.M | re.S)
    return re.split(r"^      - ", match.group(1), flags=re.M)[1:] if match else []


NO_OTHER_JOB = "an edit of a pull request runs no other job, so it neither starts nor cancels a test run"


def workflow_cases(workflow):
    """Return (name, holds) for each rule on the fail-before-pass job in the workflow text."""
    steps = job_steps(workflow, "fail-before-pass")
    pull_request = re.search(r"^  pull_request:\n((?:    .*\n)*)", workflow, re.M)
    script = next((step for step in steps if "id: script" in step), None)
    tests = [i for i, step in enumerate(steps) if "run: python3 .github/scripts/test_fail_before_pass.py" in step]
    readers = [step for step in steps if 'PR_BODY="$(cat "$RUNNER_TEMP/pr-body")"' in step]
    return [
        ("an edit of a pull request runs the check again",
         pull_request is not None and re.search(r"types: \[[^\]]*\bedited\b", pull_request.group(1)) is not None),
        (NO_OTHER_JOB,
         list(yaml.safe_load(workflow)["jobs"]) == ["fail-before-pass"]),
        ("the description is read when the job runs, not from the event",
         script is not None and "github.event.pull_request.body" not in "".join(steps)
         and re.search(r'gh pr view "\$PR_NUMBER" [^\n]*--json body[^\n]*> "\$RUNNER_TEMP/pr-body"', script) is not None),
        ("the trigger step and the check step both read the description from that file",
         len(readers) == 2 and script in readers),
        ("the check's own tests run on a pull request only when it changes the script or those tests",
         script is not None and len(tests) == 1 and steps.index(script) < tests[0]
         and "if: github.event_name != 'pull_request' || steps.script.outputs.tests == 'true'" in steps[tests[0]]
         and re.search(r'git diff --quiet "\$PR_BASE\.\.\.\$PR_HEAD" -- "\$script" \.github/scripts/test_fail_before_pass\.py; then\n\s*echo "tests=true" >> "\$GITHUB_OUTPUT"', script) is not None),
    ]


# Each case: name, how the workflow writes the name of a second job, which the rule NO_OTHER_JOB must refuse.
SECOND_JOB_CASES = [
    ("a second job whose name is in double quotes", '"extra"'),
    ("a second job whose name is in single quotes", "'extra'"),
]


LIB = "pub fn add(a: i32, b: i32) -> i32 {\n    a - b\n}\n\n#[cfg(test)]\nmod tests;\n"
TESTS = "use super::*;\n\n#[test]\nfn adds_zero() {\n    assert_eq!(add(1, 0), 1);\n}\n"
FIXED_LIB = LIB.replace("a - b", "a + b")
FAILING_TEST = TESTS + "\n#[test]\nfn adds_two_numbers() {\n    assert_eq!(add(2, 3), 5);\n}\n"
PASSING_TEST = TESTS + "\n#[test]\nfn adds_nothing_twice() {\n    assert_eq!(add(2, 0), 2);\n}\n"
IGNORED_TEST = TESTS + "\n#[test]\n#[ignore]\nfn adds_two_numbers() {\n    assert_eq!(add(2, 3), 5);\n}\n"
TOKENLESS_TEST = TESTS + '\n#[test]\nfn adds_without_a_token() {\n    assert!(std::env::var_os("GH_TOKEN").is_none() && std::env::var_os("GITHUB_TOKEN").is_none());\n    assert_eq!(add(2, 3), 5);\n}\n'
# Git settings and variables that each change what a plain `git diff` prints.
HOSTILE_SETTINGS = {
    "color.ui": "always", "diff.noprefix": "true", "diff.external": "true", "diff.context": "0",
    "diff.interHunkContext": "50", "diff.renames": "false",
}
HOSTILE_VARIABLES = {"GIT_DIFF_OPTS": "--unified=0", "GIT_EXTERNAL_DIFF": "true"}


SHOULD_PANIC_TEST =FAILING_TEST + "\n#[test]\n#[should_panic]\nfn adds_to_a_panic() {\n    assert_eq!(add(1, 1), 3);\n}\n"
# A new function the old code lacks: the head's tests do not compile there until a stub exists.
SUB_FIXED_LIB = FIXED_LIB.replace("#[cfg(test)]", "pub fn sub(a: i32, b: i32) -> i32 {\n    a - b\n}\n\n#[cfg(test)]")
SUB_STUB_LIB = LIB.replace("#[cfg(test)]", "pub fn sub(_a: i32, _b: i32) -> i32 {\n    0\n}\n\n#[cfg(test)]")
SUB_TEST = TESTS + "\n#[test]\nfn subtracts() {\n    assert_eq!(sub(5, 3), 2);\n}\n"
# A test that locks the git worktree it runs in and breaks its .git file; the .git of the repository itself is a folder.
WORKTREE_BREAKING_TEST = TESTS + '\n#[test]\nfn adds_two_numbers() {\n    if std::path::Path::new(".git").is_file() {\n        std::process::Command::new("git").args(["worktree", "lock", "."]).status().unwrap();\n        std::fs::write(".git", "x").unwrap();\n    }\n    assert_eq!(add(2, 3), 5);\n}\n'
# A document of the base commit, long enough that git sees a rename when its last line changes too.
GUIDE = "".join(f"line {n}\n" for n in range(20))
BASE = {
    "Cargo.toml": '[package]\nname = "demo"\nversion = "0.0.0"\nedition = "2021"\n',
    "Cargo.lock": '# This file is automatically @generated by Cargo.\n# It is not intended for manual editing.\nversion = 4\n\n[[package]]\nname = "demo"\nversion = "0.0.0"\n',
    "src/lib.rs": LIB,
    "src/tests.rs": TESTS,
    "README.md": "# demo\n",
    "GUIDE.md": GUIDE,
}

# Shell scripts for STUBS: the real git, and the end of a cargo whose output is not JSON, so that the check could not run.
REAL_GIT = f'exec {shlex.quote(shutil.which("git"))} "$@"'
NOT_JSON = "echo '{not json'"
NOT_REMOVED = "::warning::The check could not remove "
# Shell lines that put a link in place of the check's temporary folder: to the folder of these scripts, to the folder of
# someone else, which holds an `old` too, to a folder in it, which holds none, and to nothing.
LINK_HERE, LINK_OTHER, LINK_INTO_OTHER, LINK_NOWHERE = (
    f'for folder in "$TMPDIR"/fail-before-pass-*; do /bin/rm -r "$folder"; /bin/ln -s {target} "$folder"; done'
    for target in ('"${0%/*}"', '"${0%/*}/../other"', '"${0%/*}/../other/old"', "/nonexistent")
)
# A link in place of the old checkout, to that of someone else.
LINK_OLD = '/bin/rm -r "$PWD"; /bin/ln -s "${0%/*}/../other/old" "$PWD"'
# Another folder, not a link, in place of the temporary folder.
MOVE_FOLDER = (
    'for folder in "$TMPDIR"/fail-before-pass-*; do /bin/mkdir -p "$TMPDIR/moved/old"; echo x > "$TMPDIR/moved/old/work"; '
    '/bin/rm -r "$folder"; /bin/mv "$TMPDIR/moved" "$folder"; done'
)


def cargo_that(*actions):
    """Return a stub that is the real cargo, but first runs the shell lines of the first action whose pattern matches.

    Each action is a pattern and its lines. The pattern matches the folder, the text of src/tests.rs and that of README.md.
    """
    cases = "".join(f"{pattern}) {lines};;\n" for pattern, lines in actions)
    return (
        f'case "$PWD $(/bin/cat src/tests.rs README.md)" in\n{cases}esac\n'
        f'PATH={shlex.quote(os.environ["PATH"])} exec {shlex.quote(shutil.which("cargo"))} "$@"'
    )


# What an older Python does otherwise. Before 3.12, TemporaryDirectory does not know `delete`.
NO_DELETE_ARGUMENT = """import tempfile

def init(self, suffix=None, prefix=None, dir=None, ignore_cleanup_errors=False):
    pass

tempfile.TemporaryDirectory.__init__ = init
"""
# Python 3.12.3 cannot delete a folder that is very deep. Here that is each folder that the check moved aside.
NO_DEEP_DELETION = """import os, shutil

def rmtree(path, *args, delete=shutil.rmtree, **more):
    if os.path.basename(path).startswith("old-"):
        raise RecursionError("maximum recursion depth exceeded")
    delete(path, *args, **more)

shutil.rmtree = rmtree
"""


def once(lines):
    """Return shell lines that run these lines and end the stub with exit code 1, but only the first time."""
    return f'if [ ! -e "${{0%/*}}/once" ]; then echo > "${{0%/*}}/once"; {lines}; exit 1; fi'


# Links that a commit tracks. From the old checkout they lead to the folder of someone else, from src/ and from a folder in it.
LINK_TO_SRC, LINK_TO_DOCUMENT = Path("../../../../other/old/src"), Path("../../../../other/old/README.md")
LINK_FROM_PART = ".." / LINK_TO_DOCUMENT
# Shell lines that leave a hard link and a link to a folder of someone else behind folders without permissions.
LOCKED_LINKS = (
    '/bin/mkdir -p ../locked/in; /bin/ln "${0%/*}/../other/old/README.md" ../locked/in/hard; '
    '/bin/ln -s "${0%/*}/../other/old/src" ../locked/in/soft; /bin/chmod 500 ../locked/in; /bin/chmod 0 ../locked'
)
# A git that, after it checks out the merge base's document, puts a link where the check copies that document's text next.
LINKS_THE_NEW_NAME = (
    'case "$*" in *"checkout -q "*GUIDE.md) /bin/ln -sf "${0%/*}/../other/old/README.md" MANUAL.md.link;'
    f' {REAL_GIT.removeprefix("exec ")} && /bin/mv -f MANUAL.md.link MANUAL.md; exit;; esac\n{REAL_GIT}'
)
# A first commit that tracks a link in place of a folder, then the fix, with a real folder and its tests there.
PART_LINKED_THEN_FIX = [
    {"src/lib.rs": "pub mod part;\n" + LIB, "src/part": LINK_TO_SRC},
    {"src/part": None, "src/part/mod.rs": "pub fn one() -> i32 {\n    1\n}\n\n#[cfg(test)]\nmod tests;\n",
     "src/part/tests.rs": "", "src/tests.rs": TESTS + "\n#[test]\nfn uses_part() {\n    assert_eq!(crate::part::one(), 1);\n}\n"},
]


# The builds at the head, of the head's test on the old side, and of the old side.
HEAD_BUILD, OLD_BUILD_OF_SUB, OLD_BUILD = '*"/repo "*', '*"/old "*"sub("*', '*"/old "*'
# A first commit with a stub, then the fix with its test: the old side needs a second attempt.
STUB_THEN_FIX = [{"src/lib.rs": SUB_STUB_LIB}, {"src/lib.rs": SUB_FIXED_LIB, "src/tests.rs": SUB_TEST}]

# Each case: name, commits on the branch (each {path: text}), environment, expected code of run_case, text the output must hold.
E2E_CASES = [
    ("a fix whose new test fails on the old code",
     [{"src/lib.rs": FIXED_LIB, "src/tests.rs": FAILING_TEST}], {"PR_BRANCH": "fix/1-add"}, 0, "| fail/fail | pass/pass |"),
    ("a new test that passes on the old code",
     [{"src/lib.rs": FIXED_LIB, "src/tests.rs": PASSING_TEST}], {"PR_BRANCH": "fix/1-add"}, 1, "passes on the old code and is not listed under Guard tests:"),
    ("a new test that passes on the old code and is a guard",
     [{"src/lib.rs": FIXED_LIB, "src/tests.rs": PASSING_TEST + "\n"}],
     {"PR_BRANCH": "fix/1-add", "PR_BODY": "Closes #1\n\nGuard tests:\n- tests::adds_nothing_twice: it holds on old code by design\n"}, 0, "| pass/pass | pass/pass |"),
    ("a new test that is ignored",
     [{"src/lib.rs": FIXED_LIB, "src/tests.rs": IGNORED_TEST}], {"PR_BRANCH": "fix/1-add"}, 1, "the old side's verdict is ignored"),
    ("an added should_panic",
     [{"src/lib.rs": FIXED_LIB, "src/tests.rs": SHOULD_PANIC_TEST}], {"PR_BRANCH": "fix/1-add"}, 1, "adds #[should_panic]"),
    ("an added should_panic on a line that looks like a file header",
     [{"src/lib.rs": FIXED_LIB, "src/tests.rs": SHOULD_PANIC_TEST.replace("#[should_panic]", "/*\n++*/ #[should_panic]")}], {"PR_BRANCH": "fix/1-add"}, 1, "adds #[should_panic]"),
    ("an added should_panic after a lone carriage return",
     [{"src/lib.rs": FIXED_LIB, "src/tests.rs": SHOULD_PANIC_TEST.replace("#[test]\n#[should_panic]", "#[test]\r#[should_panic]")}], {"PR_BRANCH": "fix/1-add"}, 1, "adds #[should_panic]"),
    ("an attribute that turns diffs off does not hide an added should_panic",
     [{"src/lib.rs": FIXED_LIB, "src/tests.rs": SHOULD_PANIC_TEST, ".gitattributes": "*.rs -diff\n"}], {"PR_BRANCH": "fix/1-add"}, 1, "adds #[should_panic]"),
    ("an added should_panic line with a carriage return starts no GitHub command",
     [{"src/lib.rs": FIXED_LIB, "src/tests.rs": SHOULD_PANIC_TEST.replace("#[should_panic]", "#[should_panic]\r::error::forged")}],
     {"PR_BRANCH": "fix/1-add"}, 1, "| ::error::forged"),
    ("hostile git settings do not hide an added should_panic",
     [{"src/lib.rs": FIXED_LIB, "src/tests.rs": SHOULD_PANIC_TEST}],
     {"PR_BRANCH": "fix/1-add", "GIT_SETTINGS": HOSTILE_SETTINGS, **HOSTILE_VARIABLES}, 1, "adds #[should_panic]"),
    ("an added should_panic whose expected message holds a GitHub command is printed as plain text",
     [{"src/lib.rs": FIXED_LIB, "src/tests.rs": SHOULD_PANIC_TEST.replace("[should_panic]", '[should_panic(expected = "##[error]x")]')}],
     {"PR_BRANCH": "fix/1-add"}, 1, 'Lines: #[should_panic(expected = "#\\#[error]x")]'),
    ("a pull request with no new test",
     [{"src/lib.rs": FIXED_LIB}], {"PR_BRANCH": "fix/1-add"}, 1, "adds no test"),
    ("head tests that do not compile on old code, with no stub commit",
     [{"src/tests.rs": SUB_TEST}, {"src/lib.rs": SUB_FIXED_LIB}], {"PR_BRANCH": "fix/1-sub"}, 1,
     "head tests do not compile on old code or stub commit"),
    ("a stub commit first lets the head's tests compile on the old side",
     [{"src/lib.rs": SUB_STUB_LIB, "src/tests.rs": SUB_TEST}, {"src/lib.rs": SUB_FIXED_LIB}],
     {"PR_BRANCH": "fix/1-sub"}, 0, "| fail/fail | pass/pass |"),
    ("a feature branch with a feature ticket skips the check",
     [{"src/lib.rs": FIXED_LIB, "src/tests.rs": PASSING_TEST}], {"PR_BRANCH": "feat/1-add", "TICKET_LABELS": "enhancement"}, 0, "skipped"),
    ("a flaky-test ticket skips the check",
     [{"src/lib.rs": FIXED_LIB, "src/tests.rs": PASSING_TEST}], {"PR_BRANCH": "fix/1-add", "TICKET_LABELS": "bug,flaky-test"}, 0, "carries flaky-test"),
    ("naming another ticket that carries flaky-test does not skip the check",
     [{"src/lib.rs": FIXED_LIB, "src/tests.rs": PASSING_TEST}],
     {"PR_BRANCH": "feat/1-add", "PR_BODY": "Closes #1\nPart of #2\n", "TICKET_LABELS": None, "GH_LABELS": {1: "bug", 2: "flaky-test"}}, 1,
     "passes on the old code and is not listed under Guard tests:"),
    ("a change that touches no src or tests file skips the check",
     [{"README.md": "# changed\n"}], {"PR_BRANCH": "fix/1-add"}, 0, "touches no src/ or tests/ file"),
    ("the pull request's tests never see a GitHub token",
     [{"src/lib.rs": FIXED_LIB, "src/tests.rs": TOKENLESS_TEST}],
     {"PR_BRANCH": "fix/1-add", "GH_TOKEN": "secret", "GITHUB_TOKEN": "secret"}, 0, "| fail/fail | pass/pass |"),
    ("a missing cargo means the check could not run",
     [{"src/lib.rs": FIXED_LIB, "src/tests.rs": FAILING_TEST}], {"PR_BRANCH": "fix/1-add", "CARGO": "/nonexistent"}, 2, "could not run"),
    ("cargo output that is not JSON means the check could not run",
     [{"src/lib.rs": FIXED_LIB, "src/tests.rs": FAILING_TEST}], {"PR_BRANCH": "fix/1-add", "CARGO": "BAD_CARGO"}, 2, "could not run"),
    ("an old-side test binary that cannot start means the check could not run",
     [{"src/lib.rs": FIXED_LIB, "src/tests.rs": FAILING_TEST}], {"PR_BRANCH": "fix/1-add", "CARGO": "UNSTARTABLE_CARGO"}, 2, "could not run"),
    ("a git that is gone when the check cleans up gives a warning and keeps the exit code",
     [{"src/lib.rs": FIXED_LIB, "src/tests.rs": FAILING_TEST}],
     {"PR_BRANCH": "fix/1-add", "STUBS": {"git": REAL_GIT, "cargo": f'/bin/rm "${{0%/*}}/git"\n{NOT_JSON}'}}, 2, NOT_REMOVED),
    ("a git that fails when the check cleans up gives a warning and keeps the exit code",
     [{"src/lib.rs": FIXED_LIB, "src/tests.rs": FAILING_TEST}],
     {"PR_BRANCH": "fix/1-add", "STUBS": {"git": REAL_GIT, "cargo": f"printf '#!/bin/sh\\nexit 128\\n' > \"${{0%/*}}/git\"\n{NOT_JSON}"}}, 2, NOT_REMOVED),
    ("a git that refuses to remove the worktree gives a warning and keeps the exit code",
     [{"src/lib.rs": FIXED_LIB, "src/tests.rs": FAILING_TEST}],
     {"PR_BRANCH": "fix/1-add", "STUBS": {"git": f'[ "$1 $2" = "worktree remove" ] && exit 128\n{REAL_GIT}'}}, "0, git worktrees changed", NOT_REMOVED),
    ("a temporary folder that cannot be removed gives a warning and keeps the exit code",
     [{"src/lib.rs": FIXED_LIB, "src/tests.rs": FAILING_TEST}],
     {"PR_BRANCH": "fix/1-add", "STUBS": {"git": REAL_GIT, "cargo": f'/bin/chmod 555 "$TMPDIR"\n{NOT_JSON}'}}, "2, temporary files left", NOT_REMOVED),
    ("a link in place of the temporary folder does not lead the check to a worktree that is not its own",
     [{"src/lib.rs": FIXED_LIB, "src/tests.rs": FAILING_TEST}],
     {"PR_BRANCH": "fix/1-add", "STUBS": {"git": REAL_GIT, "cargo": f'git worktree add -q --detach "${{0%/*}}/old"\n{LINK_HERE}\n{NOT_JSON}'}},
     "2, temporary files left, git worktrees changed", NOT_REMOVED),
    ("a link to nothing in place of the temporary folder gives a warning and keeps the exit code",
     [{"src/lib.rs": FIXED_LIB, "src/tests.rs": FAILING_TEST}],
     {"PR_BRANCH": "fix/1-add", "STUBS": {"git": REAL_GIT, "cargo": f"{LINK_NOWHERE}\n{NOT_JSON}"}}, "2, temporary files left", NOT_REMOVED),
    ("a test that locks the old side's worktree and breaks its .git file leaves nothing behind",
     [{"src/lib.rs": FIXED_LIB, "src/tests.rs": WORKTREE_BREAKING_TEST}], {"PR_BRANCH": "fix/1-add"}, 0, "| fail/fail | pass/pass |"),
    ("another worktree whose folder is away during the run stays registered",
     [{"src/lib.rs": FIXED_LIB, "src/tests.rs": FAILING_TEST}], {"PR_BRANCH": "fix/1-add", "WORKTREE_AWAY": "true"}, 0, "| fail/fail | pass/pass |"),
    ("another worktree whose folder is away stays registered when the old side needs a second attempt",
     STUB_THEN_FIX, {"PR_BRANCH": "fix/1-sub", "WORKTREE_AWAY": "true"}, 0, "| fail/fail | pass/pass |"),
    ("a path of another worktree that a build leads to the old checkout stops the check before git drops its record",
     STUB_THEN_FIX,
     {"PR_BRANCH": "fix/1-sub", "WORKTREE_AWAY": "true",
      "STUBS": {"git": REAL_GIT, "cargo": cargo_that((OLD_BUILD_OF_SUB, '/bin/ln -s "$PWD" "${0%/*}/../away"; exit 1'))}},
     2, "/away leads to "),
    ("such a path that differs only in upper and lower case stops the check too, because git can be set to ignore that",
     STUB_THEN_FIX,
     {"PR_BRANCH": "fix/1-sub", "WORKTREE_AWAY": "true",
      "STUBS": {"git": REAL_GIT, "cargo": cargo_that(
          (OLD_BUILD_OF_SUB, '"${0%/*}/git" config core.ignorecase true; /bin/ln -s "${PWD%/old}/OLD" "${0%/*}/../away"; exit 1'))}},
     2, "/away leads to "),
    ("a link in place of the folder of the old side's builds does not lead the next build to the folder of someone else",
     STUB_THEN_FIX,
     {"PR_BRANCH": "fix/1-sub",
      "STUBS": {"git": REAL_GIT, "cargo": cargo_that(
          (OLD_BUILD_OF_SUB, once('/bin/rm -rf "$CARGO_TARGET_DIR"; /bin/ln -s "${0%/*}/../other/old" "$CARGO_TARGET_DIR"')))}},
     0, "| fail/fail | pass/pass |"),
    ("a link inside the folder of the old side's builds does not lead the next build to the folder of someone else",
     STUB_THEN_FIX,
     {"PR_BRANCH": "fix/1-sub",
      "STUBS": {"git": REAL_GIT, "cargo": cargo_that(
          (OLD_BUILD_OF_SUB, once('/bin/mkdir -p "$CARGO_TARGET_DIR"; /bin/rm -rf "$CARGO_TARGET_DIR/debug"; /bin/ln -s "${0%/*}/../other/old" "$CARGO_TARGET_DIR/debug"')))}},
     0, "| fail/fail | pass/pass |"),
    ("an old checkout and a folder of its builds that an older Python cannot delete stay aside, and the next attempt starts in new folders",
     STUB_THEN_FIX,
     {"PR_BRANCH": "fix/1-sub", "OLD_PYTHON": NO_DEEP_DELETION,
      "STUBS": {"git": REAL_GIT, "cargo": cargo_that(
          (OLD_BUILD_OF_SUB, once('/bin/mkdir -p "$CARGO_TARGET_DIR"; echo > "$CARGO_TARGET_DIR/left"; echo > left')
           + '; [ -e "$PWD"-[0-9]*/left ] && [ -e "$CARGO_TARGET_DIR"-*/left ] && [ ! -e left ] && [ ! -e "$CARGO_TARGET_DIR" ] || exit 1'))}},
     0, "| fail/fail | pass/pass |"),
    ("a folder of the old side's builds that cannot be deleted does not stop the next attempt",
     STUB_THEN_FIX,
     {"PR_BRANCH": "fix/1-sub", "STUBS": {"git": REAL_GIT, "cargo": cargo_that((OLD_BUILD_OF_SUB, once('/bin/mkdir -p "$CARGO_TARGET_DIR/debug"; /bin/chmod 555 "$CARGO_TARGET_DIR"')))}},
     0, "| fail/fail | pass/pass |"),
    ("an error text that the output cannot encode does not change the exit code",
     [{"src/lib.rs": FIXED_LIB, "src/tests.rs": FAILING_TEST}],
     {"PR_BRANCH": "fix/1-add", "PYTHONIOENCODING": "ascii:strict",
      "STUBS": {"git": f'[ "$1 $2" = "worktree add" ] && printf "caf\\303\\251" >&2 && exit 128\n{REAL_GIT}'}},
     2, "caf\\xe9"),
    ("a Python older than 3.12 stops the check",
     [{"src/lib.rs": FIXED_LIB, "src/tests.rs": FAILING_TEST}], {"PR_BRANCH": "fix/1-add", "OLD_PYTHON": NO_DELETE_ARGUMENT}, 2, "needs Python 3.12 or later"),
    ("a link in place of the temporary folder between two attempts does not lead the check to the folder of someone else",
     STUB_THEN_FIX, {"PR_BRANCH": "fix/1-sub", "STUBS": {"git": REAL_GIT, "cargo": cargo_that((OLD_BUILD_OF_SUB, f"{LINK_OTHER}; exit 1"))}},
     "2, temporary files left, git worktrees changed", "could not run"),
    ("such a link between two attempts to a folder that holds no old checkout does not lead the check there",
     STUB_THEN_FIX, {"PR_BRANCH": "fix/1-sub", "STUBS": {"git": REAL_GIT, "cargo": cargo_that((OLD_BUILD_OF_SUB, f"{LINK_INTO_OTHER}; exit 1"))}},
     "2, temporary files left, git worktrees changed", "could not run"),
    ("such a link before the first checkout does not lead the check there",
     STUB_THEN_FIX, {"PR_BRANCH": "fix/1-sub", "STUBS": {"git": REAL_GIT, "cargo": cargo_that((HEAD_BUILD, LINK_INTO_OTHER))}},
     "2, temporary files left", "could not run"),
    ("such a link before the first attempt does not lead the check there",
     STUB_THEN_FIX, {"PR_BRANCH": "fix/1-sub", "STUBS": {"git": REAL_GIT, "cargo": cargo_that((OLD_BUILD_OF_SUB, ":"), (OLD_BUILD, f"{LINK_OTHER}; exit 0"))}},
     "2, temporary files left, git worktrees changed", "could not run"),
    ("another folder in place of the temporary folder between two attempts stays",
     STUB_THEN_FIX, {"PR_BRANCH": "fix/1-sub", "STUBS": {"git": REAL_GIT, "cargo": cargo_that((OLD_BUILD_OF_SUB, f"{MOVE_FOLDER}; exit 1"))}},
     "2, temporary files left, git worktrees changed", "could not run"),
    ("a link in place of the old checkout between two attempts does not lead the check to the folder of someone else",
     STUB_THEN_FIX, {"PR_BRANCH": "fix/1-sub", "STUBS": {"git": REAL_GIT, "cargo": cargo_that((OLD_BUILD_OF_SUB, f"{LINK_OLD}; exit 1"))}},
     1, "head tests do not compile on old code or stub commit"),
    ("an old checkout that is gone does not stop the next attempt",
     STUB_THEN_FIX, {"PR_BRANCH": "fix/1-sub", "STUBS": {"git": REAL_GIT, "cargo": cargo_that((OLD_BUILD_OF_SUB, '/bin/rm -r "$PWD"; exit 1'))}},
     1, "head tests do not compile on old code or stub commit"),
    ("a temporary folder that is gone does not stop the next attempt",
     STUB_THEN_FIX,
     {"PR_BRANCH": "fix/1-sub",
      "STUBS": {"git": REAL_GIT, "cargo": cargo_that((OLD_BUILD_OF_SUB, once('/bin/rm -r "${PWD%/*}"')))}},
     0, "| fail/fail | pass/pass |"),
    ("a link in place of the old checkout before the first attempt does not lead the check to the folder of someone else",
     STUB_THEN_FIX, {"PR_BRANCH": "fix/1-sub", "STUBS": {"git": REAL_GIT, "cargo": cargo_that((OLD_BUILD_OF_SUB, ":"), (OLD_BUILD, f"{LINK_OLD}; exit 0"))}},
     1, "tests::subtracts | fail/fail | pass/pass |"),
    ("a link in place of a folder in the old checkout before the first attempt does not lead the check there",
     STUB_THEN_FIX,
     {"PR_BRANCH": "fix/1-sub",
      "STUBS": {"git": REAL_GIT, "cargo": cargo_that((OLD_BUILD_OF_SUB, ":"), (OLD_BUILD, '/bin/rm -r src; /bin/ln -s "${0%/*}/../other/old/src" src; exit 0'))}},
     1, "tests::subtracts | fail/fail | pass/pass |"),
    ("a link with the name of a file that the check once wrote does not lead the check to the file that it names",
     STUB_THEN_FIX,
     {"PR_BRANCH": "fix/1-sub",
      "STUBS": {"git": REAL_GIT, "cargo": cargo_that((OLD_BUILD_OF_SUB, '/bin/ln -s "${0%/*}/../other/old/first-commit.patch" ..; exit 1'))}},
     1, "head tests do not compile on old code or stub commit"),
    ("a link that the first commit tracks in place of a folder of a test file is not written through",
     PART_LINKED_THEN_FIX, {"PR_BRANCH": "fix/1-part"}, 2, "src/part is a link"),
    ("a removal leaves the mode of what a hard link and a link in the temporary folder name",
     [{"src/lib.rs": FIXED_LIB, "src/tests.rs": FAILING_TEST}],
     {"PR_BRANCH": "fix/1-add", "STUBS": {"git": REAL_GIT, "cargo": cargo_that((OLD_BUILD, LOCKED_LINKS))}},
     0, "| fail/fail | pass/pass |"),
]

BUILD = "cargo test --locked --no-run --message-format=json"
BINARY = r"/debug/\S+/demo-[0-9a-f]+"
RUN_ADDS = "--exact tests::adds_two_numbers --test-threads=1 --color never"

# Each case: name, commits on the branch, environment, and a pattern for each command the output must list after "Commands".
COMMAND_CASES = [
    ("the output lists each command it ran, with its directory and paths",
     [{"src/lib.rs": FIXED_LIB, "src/tests.rs": FAILING_TEST}], {"PR_BRANCH": "fix/1-add"},
     [rf"head build: cd (\S+) && CARGO_TARGET_DIR=\1/target {BUILD}\n",
      rf"merge base build: cd (\S+)/old && CARGO_TARGET_DIR=\1/old-target {BUILD}\n",
      rf"old side build, the head's test files on the merge base \([0-9a-f]{{40}}\): cd (\S+)/old && CARGO_TARGET_DIR=\1/old-target {BUILD}\n",
      rf"head list: cd (\S+) && \1/target{BINARY} --list --format terse\n",
      rf"merge base list: cd (\S+)/old && \1/old-target{BINARY} --list --format terse\n",
      rf"old run: cd (\S+)/old && \1/old-target{BINARY} {RUN_ADDS}\n",
      rf"head run: cd (\S+) && \1/target{BINARY} {RUN_ADDS}\n"]),
]


CARGO_TOML = BASE["Cargo.toml"]
CARGO_LOCK = BASE["Cargo.lock"]

# A crate with a binary and an integration test that runs it, as the engine's tests do.
BIN_WRONG = 'fn main() {\n    println!("{}", 2 - 3);\n}\n'
BIN_FIXED = BIN_WRONG.replace("2 - 3", "2 + 3")
BIN_RUNS = '#[test]\nfn runs() {\n    assert!(std::process::Command::new(env!("CARGO_BIN_EXE_demo")).status().unwrap().success());\n}\n'
BIN_PRINTS = BIN_RUNS + '\n#[test]\nfn prints_five() {\n    let out = std::process::Command::new(env!("CARGO_BIN_EXE_demo")).output().unwrap();\n    assert_eq!(String::from_utf8(out.stdout).unwrap().trim(), "5");\n}\n'
BIN_BASE = {"Cargo.toml": CARGO_TOML, "Cargo.lock": CARGO_LOCK, "src/main.rs": BIN_WRONG, "tests/cli.rs": BIN_RUNS}

# A module whose first test file arrives with the fix, and the declaration of that module in a file the check does not copy.
CALC_LIB = "pub mod calc;\n"
CALC = "pub fn add(a: i32, b: i32) -> i32 {\n    a - b\n}\n"
CALC_DECLARED = CALC + "\n#[cfg(test)]\nmod tests;\n"
CALC_TESTS = "use super::*;\n\n#[test]\nfn adds_two_numbers() {\n    assert_eq!(add(2, 3), 5);\n}\n"
CALC_BASE = {"Cargo.toml": CARGO_TOML, "Cargo.lock": CARGO_LOCK, "src/lib.rs": CALC_LIB, "src/calc.rs": CALC}

# A function that never returns until the fix, and a test of it.
HANG_LIB = "pub fn add(a: i32, b: i32) -> i32 {\n    let _ = (a, b);\n    loop {\n        std::thread::sleep(std::time::Duration::from_millis(50));\n    }\n}\n\n#[cfg(test)]\nmod tests;\n"
HANG_FIXED = "pub fn add(a: i32, b: i32) -> i32 {\n    a + b\n}\n\n#[cfg(test)]\nmod tests;\n"
HANG_TESTS = "use super::*;\n\n#[test]\nfn compiles() {}\n"
HANG_TEST = HANG_TESTS + "\n#[test]\nfn adds() {\n    assert_eq!(add(2, 3), 5);\n}\n"
HANG_BASE = {"Cargo.toml": CARGO_TOML, "Cargo.lock": CARGO_LOCK, "src/lib.rs": HANG_LIB, "src/tests.rs": HANG_TESTS}
# A build script that runs the given code in the old checkout, where .git is a file.
BUILD_SCRIPT = 'fn main() {\n    if std::path::Path::new(".git").is_file() {\n        %s\n    }\n}\n'
GUARD_SUBTRACTS = "Closes #1\n\nGuard tests:\n- tests::subtracts: it holds by design\n"

# A branch whose first commit adds a stub and a new test in a file of its own, and a change on
# main, merged into the branch, that adds a function and a test of it in a test file main owns.
MUL = "pub fn mul(a: i32, b: i32) -> i32 {\n    a * b\n}\n\n"
SUB_TEST_FILE = "use demo::sub;\n\n#[test]\nfn subtracts() {\n    assert_eq!(sub(5, 3), 2);\n}\n"
MAIN_MUL = {"src/lib.rs": MUL + LIB, "src/tests.rs": TESTS + "\n#[test]\nfn multiplies() {\n    assert_eq!(mul(2, 3), 6);\n}\n"}
# A main change next to the line the stub commit changed: replaying that commit on main conflicts,
# though the branch, which moved the stub before it merged main, merges main cleanly.
STUB_TOP = "pub fn sub(_a: i32, _b: i32) -> i32 {\n    0\n}\n\n"
MAIN_NEXT_TO_STUB = LIB.replace("}\n\n#[cfg(test)]", "}\n// add ends here\n#[cfg(test)]")
SUB_RIGHT_LIB = LIB.replace("#[cfg(test)]", "pub fn sub(a: i32, b: i32) -> i32 {\n    a - b\n}\n\n#[cfg(test)]")
# Two changes to the same line of a file: the first commit's and main's. The branch drops its own
# line before it merges main, so only the replay of the first commit conflicts.
DOC = "# demo\n"
DOC_STUB = DOC + "sub subtracts\n"
DOC_MAIN = DOC + "mul multiplies\n"
SUB_STUB = {"src/lib.rs": SUB_STUB_LIB, "tests/sub.rs": SUB_TEST_FILE}
SUB_FIX = {"src/lib.rs": MUL + SUB_FIXED_LIB}
READS_DOC = "\n#[test]\nfn the_document_names_sub() {\n    assert!(include_str!(\"../README.md\").contains(\"sub subtracts\"));\n}\n"
READS_BOTH_TEXTS = READS_DOC.replace("names_sub", "names_both").replace(");\n}", " && include_str!(\"../README.md\").contains(\"mul multiplies\"));\n}")
READS_DOC_LINE = "\n#[test]\nfn the_document_line_is_right() {\n    assert_eq!(include_str!(\"../README.md\").lines().%s, Some(\"%s\"));\n}\n"
LIB_MUL_NEXT_TO_STUB = MAIN_NEXT_TO_STUB.replace("#[cfg(test)]", MUL.rstrip("\n") + "\n#[cfg(test)]")
MAIN_MUL_NEXT_TO_STUB = {"src/lib.rs": LIB_MUL_NEXT_TO_STUB, "src/tests.rs": MAIN_MUL["src/tests.rs"]}
# A file name that would write its own line into the log, and two forms of command that GitHub reads there.
FORGING_NAME = "docs/##[error]x\r\n::error::forged\n.md"
NOTHING_FORGED = r"\A(?![\s\S]*(?:\n::error::forged|##\[))"
NOT_BUILT = r"its changes do not apply on the merge base[\s\S]*head tests do not compile on old code or stub commit"

# A test target with its own harness lists a name and prints a panic message that each hold `##[`.
CUSTOM_CARGO = CARGO_TOML + '\n[[test]]\nname = "custom"\nharness = false\n'
CUSTOM_BASE = {**BASE, "Cargo.toml": CUSTOM_CARGO, "tests/custom.rs": "fn main() {}\n"}
CUSTOM_TEST = '''fn main() {
    if std::env::args().any(|arg| arg == "--list") {
        println!("##[error]name: test");
    } else if demo::add(2, 3) == 5 {
        println!("test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out");
    } else {
        println!("panicked at tests/custom.rs:1:1:\\n##[error]message");
        println!("test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out");
        std::process::exit(101);
    }
}
'''

# Each case: name, commits on the branch before main moves, commits on main, commits on the branch
# after it merges main, environment, expected exit code, pattern the output must match.
MERGE_CASES = [
    ("a first commit with a file under tests/ that main also added still applies",
     [{"src/lib.rs": SUB_STUB_LIB, "src/tests.rs": SUB_TEST, "src/tests/note.rs": "// branch\n"}, {"src/tests/note.rs": None}],
     [{"src/tests/note.rs": "// main\n"}], [{"src/lib.rs": SUB_FIXED_LIB}], {"PR_BRANCH": "fix/1-sub"}, 0,
     r"(?=[\s\S]*\| fail/fail \| pass/pass \|)[\s\S]*old side apply, the first commit's changes"),
    ("a stub commit first, then a merge of main that changed a test file",
     [{"src/lib.rs": SUB_STUB_LIB, "tests/sub.rs": SUB_TEST_FILE}], [MAIN_MUL], [{"src/lib.rs": MUL + SUB_FIXED_LIB}],
     {"PR_BRANCH": "fix/1-sub"}, 0,
     r"(?=[\s\S]*\| fail/fail \| pass/pass \|)[\s\S]*do not build on the merge base \(([0-9a-f]{40})\)[\s\S]*"
     r"old side apply, the first commit's changes to other files on the merge base \1: cd \S+ && git diff --no-ext-diff --no-textconv --no-color --src-prefix=a/ --dst-prefix=b/ --find-renames --diff-algorithm=myers --indent-heuristic --inter-hunk-context=0 --binary --unified=3 '([0-9a-f]{40})\^' \2 "
     r"[^\n]*\| git apply --3way\n- old side build, the head's test files on the merge base \(\1\) with the first commit's changes \(\2\) applied: "),
    ("a first commit whose new test already passes, then a merge of main that changed a test file",
     [{"src/lib.rs": SUB_RIGHT_LIB, "tests/sub.rs": SUB_TEST_FILE}], [MAIN_MUL], [{"src/lib.rs": MUL + SUB_FIXED_LIB}],
     {"PR_BRANCH": "fix/1-sub"}, 1, re.escape("passes on the old code and is not listed under Guard tests:")),
    ("a stub commit whose replay on the merge base conflicts falls back to the first commit itself",
     [{"src/lib.rs": SUB_STUB_LIB, "tests/sub.rs": SUB_TEST_FILE}, {"src/lib.rs": STUB_TOP + LIB}], [{"src/lib.rs": MAIN_NEXT_TO_STUB}],
     [{"src/lib.rs": STUB_TOP.replace("_a", "a").replace("_b", "b").replace("    0", "    a - b") + MAIN_NEXT_TO_STUB}],
     {"PR_BRANCH": "fix/1-sub"}, 0, re.escape("| fail/fail | pass/pass |")),
    ("a replay that conflicts only in a document keeps both texts",
     [{**SUB_STUB, "README.md": DOC_STUB}, {"README.md": DOC}], [{**MAIN_MUL, "README.md": DOC_MAIN}], [SUB_FIX],
     {"PR_BRANCH": "fix/1-sub"}, 0,
     r"conflict only in documents, so the old side keeps the lines of both versions: README\.md\n(?=[\s\S]*\| fail/fail \| pass/pass \|)"
     r"[\s\S]*\| git -c core\.attributesFile=\S+ apply --3way\n[^\n]*with the first commit's changes \([0-9a-f]{40}\) applied: "),
    ("a document conflict does not excuse a new test that already passes",
     [{**SUB_STUB, "src/lib.rs": SUB_RIGHT_LIB, "README.md": DOC_STUB}, {"README.md": DOC}], [{**MAIN_MUL, "README.md": DOC_MAIN}], [SUB_FIX],
     {"PR_BRANCH": "fix/1-sub"}, 1, re.escape("passes on the old code and is not listed under Guard tests:")),
    ("a new test that reads the conflicting document sees the first commit's text",
     [{**SUB_STUB, "tests/sub.rs": SUB_TEST_FILE + READS_DOC, "README.md": DOC_STUB}, {"README.md": DOC}], [{**MAIN_MUL, "README.md": DOC_MAIN}],
     [{**SUB_FIX, "README.md": DOC_MAIN + "sub subtracts\n"}], {"PR_BRANCH": "fix/1-sub"}, 1,
     r"the_document_names_sub \| pass/pass \| pass/pass \| - \| the test passes on the old code"),
    ("a new test that passes with the first commit's own document is refused, though it fails on the merged one",
     [{**SUB_STUB, "tests/sub.rs": SUB_TEST_FILE + READS_DOC_LINE % ("nth(1)", "sub subtracts"), "README.md": DOC_STUB}, {"README.md": DOC}],
     [{**MAIN_MUL, "README.md": DOC_MAIN}], [{**SUB_FIX, "README.md": DOC_STUB + "mul multiplies\n"}], {"PR_BRANCH": "fix/1-sub"}, 1,
     r"the_document_line_is_right \| pass/pass \| pass/pass \| - \| the test passes on the old code[\s\S]*"
     r"the documents as [0-9a-f]{40} has them: [^\n]*\n(?:- old run: [^\n]*\n)*- old run: [^\n]*the_document_line_is_right"),
    ("a name that holds a GitHub command is printed as plain text when its test does not fail with the documents of one side",
     [{**SUB_STUB, "Cargo.toml": CUSTOM_CARGO, "README.md": DOC_STUB,
       "tests/custom.rs": CUSTOM_TEST.replace("demo::add(2, 3) == 5", 'include_str!("../README.md").lines().nth(1) == Some("sub subtracts")')}, {"README.md": DOC}],
     [{**MAIN_MUL, "README.md": DOC_MAIN}], [{**SUB_FIX, "README.md": DOC_STUB + "mul multiplies\n"}], {"PR_BRANCH": "fix/1-sub"}, 1,
     NOTHING_FORGED + r"[\s\S]*test:custom #\\#\[error\]name does not fail with the documents as [0-9a-f]{40} has them\."),
    ("a new test that passes with main's own document is refused, though it fails on the merged one",
     [{**SUB_STUB, "tests/sub.rs": SUB_TEST_FILE + READS_DOC_LINE % ("last()", "mul multiplies"), "README.md": DOC_STUB}, {"README.md": DOC}],
     [{**MAIN_MUL, "README.md": DOC_MAIN}], [{**SUB_FIX, "README.md": DOC_STUB + "mul multiplies\n"}], {"PR_BRANCH": "fix/1-sub"}, 1,
     r"the_document_line_is_right \| pass/pass \| pass/pass \| - \| the test passes on the old code"),
    ("a new test that finds the text of both versions in the conflicting document is refused",
     [{**SUB_STUB, "tests/sub.rs": SUB_TEST_FILE + READS_BOTH_TEXTS, "README.md": DOC_STUB}, {"README.md": DOC}],
     [{**MAIN_MUL, "README.md": DOC_MAIN}], [{**SUB_FIX, "README.md": DOC_STUB + "mul multiplies\n"}], {"PR_BRANCH": "fix/1-sub"}, 1,
     r"the_document_names_both \| pass/pass \| pass/pass \| - \| the test passes on the old code"),
    ("a conflicting document that the first commit renamed also runs with main's text under the new name",
     [{**SUB_STUB, "tests/sub.rs": SUB_TEST_FILE + READS_DOC_LINE.replace("README", "MANUAL") % ("last()", "mul multiplies"),
       "GUIDE.md": None, "MANUAL.md": GUIDE + "sub subtracts\n"}, {"GUIDE.md": GUIDE, "MANUAL.md": None}],
     [{**MAIN_MUL, "GUIDE.md": GUIDE + "mul multiplies\n"}], [{**SUB_FIX, "MANUAL.md": GUIDE + "sub subtracts\nmul multiplies\n"}],
     {"PR_BRANCH": "fix/1-sub"}, 1,
     r"both versions: MANUAL\.md\n[\s\S]*subtracts \| fail/fail \| pass/pass \| [^\n]* \| ok \|\n"
     r"[^\n]*the_document_line_is_right \| pass/pass \| pass/pass \| - \| the test passes on the old code"),
    ("the text of a renamed document is not written through a link that has taken its place",
     [{**SUB_STUB, "tests/sub.rs": SUB_TEST_FILE + READS_DOC_LINE.replace("README", "MANUAL") % ("last()", "mul multiplies"),
       "GUIDE.md": None, "MANUAL.md": GUIDE + "sub subtracts\n"}, {"GUIDE.md": GUIDE, "MANUAL.md": None}],
     [{**MAIN_MUL, "GUIDE.md": GUIDE + "mul multiplies\n"}], [{**SUB_FIX, "MANUAL.md": GUIDE + "sub subtracts\nmul multiplies\n"}],
     {"PR_BRANCH": "fix/1-sub", "STUBS": {"git": LINKS_THE_NEW_NAME}}, 2, "MANUAL.md is a link"),
    ("a new test that passes with main's own document is refused, though the first commit renamed another document to its name",
     [{**SUB_STUB, "tests/sub.rs": SUB_TEST_FILE + READS_DOC_LINE.replace("README", "MANUAL") % ("last()", "main manual"),
       "GUIDE.md": None, "MANUAL.md": GUIDE + "sub subtracts\n"}, {"MANUAL.md": None, "GUIDE.md": GUIDE}],
     [{**MAIN_MUL, "GUIDE.md": GUIDE + "mul multiplies\n", "MANUAL.md": "main manual\n"}], [SUB_FIX], {"PR_BRANCH": "fix/1-sub"}, 1,
     r"both versions: MANUAL\.md\n[\s\S]*the_document_line_is_right \| pass/pass \| pass/pass \| - \| the test passes on the old code"),
    ("a new test that passes with main's own document is refused, also when that document's name holds line breaks",
     [{**SUB_STUB, "tests/sub.rs": SUB_TEST_FILE + READS_DOC_LINE.replace("README.md", FORGING_NAME.replace("\r", "\\r").replace("\n", "\\n")) % ("last()", "main manual"),
       "GUIDE.md": None, FORGING_NAME: GUIDE + "sub subtracts\n"}, {FORGING_NAME: None, "GUIDE.md": GUIDE}],
     [{**MAIN_MUL, "GUIDE.md": GUIDE + "mul multiplies\n", FORGING_NAME: "main manual\n"}], [SUB_FIX], {"PR_BRANCH": "fix/1-sub"}, 1,
     r"the_document_line_is_right \| pass/pass \| pass/pass \| - \| the test passes on the old code"),
    ("a conflicting document that the first commit moved into a folder with the document's old name",
     [{**SUB_STUB, "GUIDE.md": None, "GUIDE.md/a.md": GUIDE + "sub subtracts\n"}, {"GUIDE.md/a.md": None}, {"GUIDE.md": GUIDE}],
     [{**MAIN_MUL, "GUIDE.md": GUIDE + "mul multiplies\n"}], [SUB_FIX], {"PR_BRANCH": "fix/1-sub"}, 0,
     r"both versions: GUIDE\.md/a\.md\n[\s\S]*\| fail/fail \| pass/pass \|"),
    ("a head whose build script fails starts no command for GitHub with the script's output",
     [SUB_STUB], [MAIN_MUL], [{"build.rs": 'fn main() {\n    panic!("a\\n::error::forged ##[error]b");\n}\n'}], {"PR_BRANCH": "fix/1-sub"}, 2,
     r"\A(?![\s\S]*(?:\n\s*::error::forged|##\[))[\s\S]*could not run: [\s\S]*::error::forged"),
    ("a conflicting document that the first commit renamed only in letter case",
     [{**SUB_STUB, "GUIDE.md": None, "guide.md": GUIDE + "sub subtracts\n"}, {"guide.md": None, "GUIDE.md": GUIDE}],
     [{**MAIN_MUL, "GUIDE.md": GUIDE + "mul multiplies\n"}], [SUB_FIX], {"PR_BRANCH": "fix/1-sub"}, 0,
     r"both versions: guide\.md\n[\s\S]*\| fail/fail \| pass/pass \|"),
    ("a conflicting document renamed to a name that holds line breaks and a command for GitHub keeps both texts and writes no line of its own",
     [{**SUB_STUB, "GUIDE.md": None, FORGING_NAME: GUIDE + "sub subtracts\n"}, {FORGING_NAME: None, "GUIDE.md": GUIDE}],
     [{**MAIN_MUL, "GUIDE.md": GUIDE + "mul multiplies\n"}], [SUB_FIX], {"PR_BRANCH": "fix/1-sub"}, 0,
     NOTHING_FORGED + r"[\s\S]*both versions: \$'docs/\\x23\\x23\[error\]x\\x0d\\x0a::error::forged\\x0a\.md'\n[\s\S]*\| fail/fail \| pass/pass \|"),
    ("a conflict in code beside a document with such a name stops the replay and writes no line of the name's own",
     [{**SUB_STUB, "GUIDE.md": None, FORGING_NAME: GUIDE + "sub subtracts\n"}, {"src/lib.rs": STUB_TOP + LIB, FORGING_NAME: None, "GUIDE.md": GUIDE}],
     [{**MAIN_MUL_NEXT_TO_STUB, "GUIDE.md": "top\n" + GUIDE}],
     [{"src/lib.rs": STUB_TOP.replace("_a", "a").replace("_b", "b").replace("    0", "    a - b") + LIB_MUL_NEXT_TO_STUB}],
     {"PR_BRANCH": "fix/1-sub"}, 1, NOTHING_FORGED + r"[\s\S]*" + NOT_BUILT),
    ("a conflicting document with a letter outside ASCII in its name",
     [{**SUB_STUB, "docs/r\u00e9sum\u00e9.md": DOC_STUB}, {"docs/r\u00e9sum\u00e9.md": None}], [{**MAIN_MUL, "docs/r\u00e9sum\u00e9.md": DOC_MAIN}], [SUB_FIX],
     {"PR_BRANCH": "fix/1-sub"}, 0, r"both versions: 'docs/r\u00e9sum\u00e9\.md'\n[\s\S]*\| fail/fail \| pass/pass \|"),
    ("a conflict in code stops the replay, also when a document conflicts too",
     [{**SUB_STUB, "README.md": DOC_STUB}, {"src/lib.rs": STUB_TOP + LIB, "README.md": DOC}], [{**MAIN_MUL_NEXT_TO_STUB, "README.md": DOC_MAIN}],
     [{"src/lib.rs": STUB_TOP.replace("_a", "a").replace("_b", "b").replace("    0", "    a - b") + LIB_MUL_NEXT_TO_STUB}],
     {"PR_BRANCH": "fix/1-sub"}, 1, NOT_BUILT),
    ("a conflict in a Markdown file inside src stops the replay",
     [{**SUB_STUB, "src/notes.md": DOC_STUB}, {"src/notes.md": None}], [{**MAIN_MUL, "src/notes.md": DOC_MAIN}], [SUB_FIX],
     {"PR_BRANCH": "fix/1-sub"}, 1, NOT_BUILT),
    ("a link in place of the temporary folder before the documents are restored does not lead the check to the folder of someone else",
     [{**SUB_STUB, "src/lib.rs": SUB_RIGHT_LIB, "README.md": DOC_STUB}, {"README.md": DOC}], [{**MAIN_MUL, "README.md": DOC_MAIN}], [SUB_FIX],
     {"PR_BRANCH": "fix/1-sub", "STUBS": {"git": REAL_GIT, "cargo": cargo_that((f'*"/old "*"}}\n{DOC_STUB.strip()}"', f"{LINK_OTHER}; exit 0"))}},
     "2, temporary files left, git worktrees changed", "could not run"),
    ("a link in place of the old checkout before the documents are restored does not lead the check there",
     [{**SUB_STUB, "src/lib.rs": SUB_RIGHT_LIB, "README.md": DOC_STUB}, {"README.md": DOC}], [{**MAIN_MUL, "README.md": DOC_MAIN}], [SUB_FIX],
     {"PR_BRANCH": "fix/1-sub", "STUBS": {"git": REAL_GIT, "cargo": cargo_that((f'*"/old "*"}}\n{DOC_STUB.strip()}"', f"{LINK_OLD}; exit 0"))}},
     1, r"subtracts \| pass/pass \| pass/pass \|"),
    ("a document that main deleted stops the replay",
     [{**SUB_STUB, "README.md": DOC_STUB}, {"README.md": DOC}], [{**MAIN_MUL, "README.md": None}], [SUB_FIX],
     {"PR_BRANCH": "fix/1-sub"}, 1, NOT_BUILT),
]

# A module whose tests are a tests.rs with a helper and a file under its tests folder that calls it.
ADDS = "\n#[test]\nfn adds_two_numbers() {\n    assert_eq!(add(2, 3), 5);\n}\n"
HELPED_TESTS = "use super::*;\n\nmod correct;\n\npub fn two() -> i32 {\n    2\n}\n"
CALLER = "use super::*;\n\n#[test]\nfn two_is_two() {\n    assert_eq!(two(), 2);\n}\n"
HELPED_BASE = {**BASE, "src/tests.rs": HELPED_TESTS, "src/tests/correct.rs": CALLER}
NEW_HELPER = HELPED_TESTS.replace("two() -> i32 {\n    2", "two(one: i32) -> i32 {\n    one + 1")
DEEP_BASE = {**CALC_BASE, "src/calc.rs": CALC_DECLARED, "src/calc/tests.rs": "mod correct;\n",
             "src/calc/tests/correct.rs": "mod deep;\n", "src/calc/tests/correct/deep.rs": ""}

# Each case: name, base files, commits on the branch, environment, expected exit code, pattern the output must match.
BASE_CASES = [
    ("a test file under tests/ that moved to mod.rs after the first commit builds on the old side", HELPED_BASE,
     [{"src/lib.rs": FIXED_LIB, "src/tests.rs": HELPED_TESTS + ADDS},
      {"src/tests/correct.rs": None, "src/tests/correct/mod.rs": CALLER}],
     {"PR_BRANCH": "fix/1-add"}, 0, "| lib:demo tests::adds_two_numbers | fail/fail | pass/pass |"),
    ("a changed helper in tests.rs and its caller under tests/, after the first commit", HELPED_BASE,
     [{"src/lib.rs": FIXED_LIB, "src/tests.rs": HELPED_TESTS + ADDS},
      {"src/tests.rs": NEW_HELPER + ADDS, "src/tests/correct.rs": CALLER.replace("two(), 2", "two(1), 2")}],
     {"PR_BRANCH": "fix/1-add"}, 0, "| lib:demo tests::adds_two_numbers | fail/fail | pass/pass |"),
    ("a new test in a new file under tests/ fails on the old code", BASE,
     [{"src/lib.rs": FIXED_LIB, "src/tests.rs": TESTS + "\nmod fresh;\n", "src/tests/fresh.rs": "use super::*;\n" + ADDS}],
     {"PR_BRANCH": "fix/1-add"}, 0, "| lib:demo tests::fresh::adds_two_numbers | fail/fail | pass/pass |"),
    ("a new test under tests/ that passes on the old code is refused for that", HELPED_BASE,
     [{"src/lib.rs": FIXED_LIB, "src/tests/correct.rs": CALLER + "\n#[test]\nfn adds_nothing_twice() {\n    assert_eq!(add(2, 0), 2);\n}\n"}],
     {"PR_BRANCH": "fix/1-add"}, 1, "| pass/pass | pass/pass | - | the test passes on the old code"),
    ("a file in a deeper folder under tests/ is copied", DEEP_BASE,
     [{"src/calc.rs": CALC_DECLARED.replace("a - b", "a + b"), "src/calc/tests/correct/deep.rs": "use crate::calc::add;\n" + ADDS}],
     {"PR_BRANCH": "fix/1-add"}, 0, "| lib:demo calc::tests::correct::deep::adds_two_numbers | fail/fail | pass/pass |"),
    ("a link that the merge base tracks in place of a folder of a test file is not written through",
     {**BASE, "src/part": LINK_TO_SRC},
     [{"src/part": None, "src/part/tests.rs": "", "src/lib.rs": FIXED_LIB, "src/tests.rs": FAILING_TEST}],
     {"PR_BRANCH": "fix/1-add"}, 2, "src/part is a link"),
    ("a link that the merge base tracks in place of a test file is not written through",
     {**BASE, "src/part/tests.rs": LINK_FROM_PART},
     [{"src/part/tests.rs": "", "src/lib.rs": FIXED_LIB, "src/tests.rs": FAILING_TEST}],
     {"PR_BRANCH": "fix/1-add"}, 2, "src/part/tests.rs is a link"),
    ("a link that the merge base tracks in place of the file that gets `mod tests;` is not written through",
     {**BASE, "src/part.rs": LINK_TO_DOCUMENT},
     [{"src/part.rs": "", "src/part/tests.rs": "", "src/lib.rs": FIXED_LIB, "src/tests.rs": FAILING_TEST}],
     {"PR_BRANCH": "fix/1-add"}, 2, "src/part.rs is a link"),
    ("a CLI fix proved by an integration test that runs the binary",
     BIN_BASE, [{"src/main.rs": BIN_FIXED, "tests/cli.rs": BIN_PRINTS}], {"PR_BRANCH": "fix/1-cli"}, 0, "| fail/fail | pass/pass |"),
    ("a one-commit pull request whose tests need a new function, with no guard",
     BASE, [{"src/lib.rs": SUB_FIXED_LIB, "src/tests.rs": SUB_TEST}], {"PR_BRANCH": "fix/1-sub"}, 1,
     "head tests do not compile on old code or stub commit"),
    ("a one-commit pull request whose tests need a new function, with a guard",
     BASE, [{"src/lib.rs": SUB_FIXED_LIB, "src/tests.rs": SUB_TEST}], {"PR_BRANCH": "fix/1-sub", "PR_BODY": GUARD_SUBTRACTS}, 1,
     "head tests do not compile on old code or stub commit"),
    ("a module's first test file added after its declaration, in two commits",
     CALC_BASE, [{"src/calc.rs": CALC_DECLARED, "src/calc/tests.rs": CALC_TESTS}, {"src/calc.rs": CALC_DECLARED.replace("a - b", "a + b")}],
     {"PR_BRANCH": "fix/1-calc"}, 0, "| fail/fail | pass/pass |"),
    ("a module's first test file in the same commit as the fix",
     CALC_BASE, [{"src/calc.rs": CALC_DECLARED.replace("a - b", "a + b"), "src/calc/tests.rs": CALC_TESTS}],
     {"PR_BRANCH": "fix/1-calc"}, 0, "| fail/fail | pass/pass |"),
    ("a fix for a test that never returns",
     HANG_BASE, [{"src/lib.rs": HANG_FIXED, "src/tests.rs": HANG_TEST}], {"PR_BRANCH": "fix/1-hang", "TEST_TIMEOUT": "5"}, 0,
     "| fail/fail | pass/pass | timed out after 5 s |"),
    ("a build script that locks the old side's worktree and breaks its .git file does not stop the second attempt",
     {**BASE, "build.rs": BUILD_SCRIPT % 'std::process::Command::new("git").args(["worktree", "lock", "."]).status().unwrap(); std::fs::write(".git", "x").unwrap();'},
     STUB_THEN_FIX, {"PR_BRANCH": "fix/1-sub"}, 0, "| fail/fail | pass/pass |"),
    ("a build script that deletes the .git file of the old side does not stop the second attempt",
     {**BASE, "build.rs": BUILD_SCRIPT % 'std::fs::remove_file(".git").unwrap();'},
     STUB_THEN_FIX, {"PR_BRANCH": "fix/1-sub"}, 0, "| fail/fail | pass/pass |"),
    ("a test name and a panic message that hold a GitHub command are printed as plain text", CUSTOM_BASE,
     [{"src/lib.rs": FIXED_LIB, "tests/custom.rs": CUSTOM_TEST}], {"PR_BRANCH": "fix/1-add"}, 0,
     r"| test:custom #\#[error]name | fail/fail | pass/pass | #\#[error]message | ok |"),
]


# Each case: name, environment, and what the check appends to the output file when it only decides whether to run.
TRIGGER_CASES = [
    ("a fix branch is triggered and nothing is built", {"PR_BRANCH": "fix/1-add"}, "labels=bug\ntriggered=true\n"),
    ("the labels of each ticket are passed on",
     {"PR_BRANCH": "feat/1-add", "PR_BODY": "Closes #1\nPart of #2\n", "TICKET_LABELS": None, "GH_LABELS": {1: "money-loss bug", 2: "flaky-test"}},
     "labels=bug,money-loss;flaky-test\ntriggered=true\n"),
    ("a feature ticket is not triggered", {"PR_BRANCH": "feat/1-add", "TICKET_LABELS": "enhancement"}, ""),
]


def git(repo, *args):
    """Run git in repo and return its standard output."""
    return subprocess.run(
        ["git", "-C", str(repo), *args], capture_output=True, text=True, check=True,
        env={**os.environ, "GIT_AUTHOR_NAME": "t", "GIT_AUTHOR_EMAIL": "t@t", "GIT_COMMITTER_NAME": "t", "GIT_COMMITTER_EMAIL": "t@t"},
    ).stdout


def worktrees(repo):
    """Return the set of folders of the git worktrees that repo lists."""
    return set(re.findall(r"^worktree (.+)", git(repo, "worktree", "list", "--porcelain"), re.MULTILINE))


def contents(folder):
    """Return {path: (mode, owner, content)} of everything under folder, with None as the content of what is not a file."""
    return {path: (path.lstat().st_mode, path.lstat().st_uid, path.read_bytes() if path.is_file() else None) for path in folder.rglob("*")}


def write(repo, files):
    """Write each file into repo, or delete it when its text is None, or make it a link when its text is a Path."""
    for path, text in files.items():
        if text is None:
            git(repo, "rm", "-q", "--", path)
            continue
        (repo / path).parent.mkdir(parents=True, exist_ok=True)
        if (repo / path).is_symlink():
            (repo / path).unlink()
        if isinstance(text, Path):
            (repo / path).symlink_to(text)
        else:
            (repo / path).write_text(text)


def commit_all(repo, commits):
    """Write and commit each set of files in turn."""
    for files in commits:
        write(repo, files)
        git(repo, "add", "-A")
        git(repo, "commit", "-q", "-m", "change")


def replayed_under_hostile_git():
    """Return the source that apply_first_commit leaves under the hostile settings and variables."""
    with tempfile.TemporaryDirectory() as tmp:
        repo, old = Path(tmp) / "repo", Path(tmp) / "old"
        repo.mkdir()
        git(repo, "init", "-q")
        commit_all(repo, [{"src/lib.rs": "fn a() {}\n"}, {"src/lib.rs": "fn b() {}\n"}])
        git(repo, "worktree", "add", "-q", "--detach", str(old), "HEAD~1")
        for name, value in HOSTILE_SETTINGS.items():
            git(repo, "config", name, value)
        os.environ.update(HOSTILE_VARIABLES)
        try:
            fbp.apply_first_commit(str(repo), "HEAD", str(old))
        except fbp.BuildError as error:
            return str(error)
        finally:
            for name in HOSTILE_VARIABLES:
                del os.environ[name]
        return (old / "src/lib.rs").read_text()


def run_case(commits, environment, args=(), base_files=None, timeout=900, main_commits=(), after_merge=()):
    """Build the case in a fresh repository, run the check, and return its exit code and output.

    base_files replaces BASE as the base commit. main_commits land on main after the branch's
    commits; the branch then merges main and adds after_merge, and the base is main's tip. A run
    that exceeds timeout seconds returns the code "timeout", and a run that leaves something in its
    temporary directory, or adds or removes a git worktree, or changes the folder of someone else,
    returns its exit code with words that say so.
    """
    with tempfile.TemporaryDirectory() as tmp:
        repo = Path(tmp) / "repo"
        repo.mkdir()
        temporary = Path(tmp) / "temporary"
        temporary.mkdir()
        # The check gets its temporary directory through a link, as macOS gives it: git lists a worktree by the real path.
        (Path(tmp) / "link").symlink_to(temporary)
        git(repo, "init", "-q", "-b", "main")
        write(repo, base_files or BASE)
        git(repo, "add", "-A")
        git(repo, "commit", "-q", "-m", "base")
        base = git(repo, "rev-parse", "HEAD").strip()
        git(repo, "checkout", "-q", "-b", "change")
        commit_all(repo, commits)
        if main_commits:
            git(repo, "checkout", "-q", "main")
            commit_all(repo, main_commits)
            base = git(repo, "rev-parse", "HEAD").strip()
            git(repo, "checkout", "-q", "change")
            git(repo, "merge", "-q", "--no-edit", "main")
            commit_all(repo, after_merge)
        head = git(repo, "rev-parse", "HEAD").strip()
        if "GIT_SETTINGS" in environment:
            for name, value in environment["GIT_SETTINGS"].items():
                git(repo, "config", name, value)
            environment = {key: value for key, value in environment.items() if key != "GIT_SETTINGS"}
        if environment.get("CARGO") == "BAD_CARGO":
            # A cargo that succeeds and prints a line that is not JSON.
            fake = Path(tmp) / "cargo"
            fake.write_text("#!/bin/sh\necho '{not json'\n")
            fake.chmod(0o755)
            environment = {**environment, "CARGO": str(fake)}
        if environment.get("CARGO") == "UNSTARTABLE_CARGO":
            # A cargo whose builds give, in turn: a head binary that lists one test, a merge-base
            # binary that lists none, and an old-side binary that cannot be executed.
            # The space in the folder's name shows whether a script quotes its own path.
            stubs = Path(tmp) / "stub commands"
            stubs.mkdir()
            for n, (text, mode) in enumerate([("#!/bin/sh\necho 't: test'\n", 0o755), ("#!/bin/sh\n", 0o755), ("x", 0o644)], 1):
                (stubs / f"bin{n}").write_text(text)
                (stubs / f"bin{n}").chmod(mode)
            fake = stubs / "cargo"
            fake.write_text(
                '#!/bin/sh\nstubs="${0%/*}"\nn=$(($(cat "$stubs/count" 2>/dev/null || echo 0) + 1))\necho $n > "$stubs/count"\n'
                'echo "{\\"reason\\":\\"compiler-artifact\\",\\"profile\\":{\\"test\\":true},'
                '\\"target\\":{\\"kind\\":[\\"lib\\"],\\"name\\":\\"demo\\"},\\"executable\\":\\"$stubs/bin$n\\"}"\n'
            )
            fake.chmod(0o755)
            environment = {**environment, "CARGO": str(fake)}
        if "STUBS" in environment:
            # Shell scripts that the check finds before the real commands. With a stub cargo they are
            # the only commands, so that a script can take git away. The space in the folder's name shows
            # whether a script quotes its own path.
            stubs = Path(tmp) / "stub commands"
            stubs.mkdir()
            scripts = environment["STUBS"]
            for name, script in scripts.items():
                (stubs / name).write_text(f"#!/bin/sh\n{script}\n")
                (stubs / name).chmod(0o755)
            environment = {key: value for key, value in environment.items() if key != "STUBS"}
            environment["PATH"] = f"{stubs}{os.pathsep}{os.environ['PATH']}"
            if "cargo" in scripts:
                environment.update(PATH=str(stubs), CARGO=str(stubs / "cargo"))
        if "WORKTREE_AWAY" in environment:
            # Another worktree whose folder is not there, as on a disk that is not mounted.
            git(repo, "worktree", "add", "--detach", str(Path(tmp) / "away"))
            (Path(tmp) / "away").rename(Path(tmp) / "moved")
        if "OLD_PYTHON" in environment:
            # Python imports this file when it starts.
            (Path(tmp) / "sitecustomize.py").write_text(environment["OLD_PYTHON"])
            environment = {**environment, "PYTHONPATH": tmp}
        if "GH_LABELS" in environment:
            # A gh that prints the labels of each ticket, as `gh issue view <n> --json labels` does.
            bin_dir = Path(tmp) / "bin"
            bin_dir.mkdir()
            cases = "".join(f"  {number}) echo {labels};;\n" for number, labels in environment["GH_LABELS"].items())
            (bin_dir / "gh").write_text(f'#!/bin/sh\ncase "$3" in\n{cases}esac\n')
            (bin_dir / "gh").chmod(0o755)
            environment = {key: value for key, value in environment.items() if key != "GH_LABELS"}
            environment["PATH"] = f"{bin_dir}{os.pathsep}{os.environ['PATH']}"
        env = {**os.environ, "BASE_SHA": base, "HEAD_SHA": head, "PR_BODY": "Closes #1\n", "TICKET_LABELS": "bug", "TMPDIR": str(Path(tmp) / "link"), **environment}
        # The folder of someone else: a worktree with changes, where the check's own folder has its old checkout, and in it
        # files with the names of some that the check writes or once wrote.
        other = Path(tmp) / "other"
        git(repo, "worktree", "add", "-q", "--detach", str(other / "old"))
        write(other / "old", dict.fromkeys(["README.md", "src/tests.rs", "first-commit.patch"], "not committed"))
        before, others = worktrees(repo), contents(other)
        try:
            result = subprocess.run(
                [sys.executable, str(CHECK), *args], cwd=repo, capture_output=True, text=True, timeout=timeout,
                env={key: value for key, value in env.items() if value is not None},
            )
        except subprocess.TimeoutExpired:
            return "timeout", ""
        output = result.stdout + result.stderr
        traces = {"temporary files left": os.listdir(temporary), "git worktrees changed": sorted(before ^ worktrees(repo)),
                  "folder of someone else changed": sorted({str(path) for path, _ in others.items() ^ contents(other).items()})}
        if any(traces.values()):
            return ", ".join([str(result.returncode), *(trace for trace, names in traces.items() if names)]), f"{output}{traces}\n"
        return result.returncode, output


def main():
    failures = 0
    total = 0
    for name, actual, expected in UNIT_CASES:
        total += 1
        ok = actual == expected
        print(f"{'ok' if ok else 'FAIL':4} {name}")
        if not ok:
            failures += 1
            print(f"     expected {expected!r}, got {actual!r}")
    for name, holds in workflow_cases(WORKFLOW.read_text()):
        total += 1
        print(f"{'ok' if holds else 'FAIL':4} workflow: {name}")
        if not holds:
            failures += 1
    for name, job in SECOND_JOB_CASES:
        total += 1
        second_job = f"  {job}:\n    runs-on: ubuntu-latest\n    steps:\n      - run: echo extra\n"
        holds = dict(workflow_cases(WORKFLOW.read_text() + second_job))[NO_OTHER_JOB]
        print(f"{'FAIL' if holds else 'ok':4} refused: {name}")
        if holds:
            failures += 1
    total += 1
    replayed = replayed_under_hostile_git()
    print(f"{'ok' if replayed == 'fn b() {}' + chr(10) else 'FAIL':4} hostile git settings do not change the replayed commit")
    if replayed != "fn b() {}\n":
        failures += 1
        print(repr(replayed))
    for name, commits, environment, expected, text in E2E_CASES:
        total += 1
        code, output = run_case(commits, environment)
        ok = code == expected and text in output
        print(f"{'ok' if ok else 'FAIL':4} expected {expected}, got {code}: {name}")
        if not ok:
            failures += 1
            print(output)
    for name, commits, environment, patterns in COMMAND_CASES:
        total += 1
        code, output = run_case(commits, environment)
        commands = output.partition("Commands")[2]
        missing = [pattern for pattern in patterns if not re.search(pattern, commands)]
        ok = code == 0 and commands != "" and not missing and "<" not in commands
        print(f"{'ok' if ok else 'FAIL':4} commands: {name}")
        if not ok:
            failures += 1
            print(missing, output)
    for name, base_files, commits, environment, expected, text in BASE_CASES:
        total += 1
        code, output = run_case(commits, environment, base_files=base_files, timeout=300)
        ok = code == expected and text in output and "##[" not in output
        print(f"{'ok' if ok else 'FAIL':4} expected {expected}, got {code}: {name}")
        if not ok:
            failures += 1
            print(output)
    for name, commits, main_commits, after_merge, environment, expected, pattern in MERGE_CASES:
        total += 1
        code, output = run_case(commits, environment, timeout=300, main_commits=main_commits, after_merge=after_merge)
        ok = code == expected and re.search(pattern, output) is not None
        print(f"{'ok' if ok else 'FAIL':4} expected {expected}, got {code}: {name}")
        if not ok:
            failures += 1
            print(output)
    for name, environment, expected_output in TRIGGER_CASES:
        total += 1
        with tempfile.TemporaryDirectory() as folder:
            output_file = Path(folder) / "output"
            code, output = run_case(
                [{"src/lib.rs": FIXED_LIB}], {**environment, "GITHUB_OUTPUT": str(output_file)}, args=("--trigger-only",)
            )
            written = output_file.read_text() if output_file.exists() else ""
        ok = code == 0 and written == expected_output and "adds no test" not in output
        print(f"{'ok' if ok else 'FAIL':4} trigger only: {name}")
        if not ok:
            failures += 1
            print(code, repr(written), output)
    total += 1
    left = os.listdir(TEMPORARY.name)
    print(f"{'FAIL' if left else 'ok':4} this file leaves nothing in its temporary directory")
    if left:
        failures += 1
        print(left)
    print(f"{total - failures} of {total} cases passed.")
    return 1 if failures else 0


if __name__ == "__main__":
    with TEMPORARY:
        sys.exit(main())
