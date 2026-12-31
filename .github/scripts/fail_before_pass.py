#!/usr/bin/env python3
"""Fail a bug-fix pull request unless each new test fails on the old code and passes on the new.

Usage: fail_before_pass.py [--trigger-only]

With --trigger-only the script only decides whether the check runs: when it does, it
appends `triggered=true` and `labels=` with the tickets' labels in the TICKET_LABELS
form to the file named by GITHUB_OUTPUT, and it builds nothing.

Environment: BASE_SHA and HEAD_SHA name the pull request's base and head commits;
PR_BRANCH is its head branch and PR_BODY its description. TICKET_LABELS replaces the
labels that `gh issue view` reads for the tickets the description names: one entry for
each ticket, separated by `;`, each a comma separated list of labels. CARGO names the
cargo program, `cargo` by default, and TEST_TIMEOUT the seconds a test may run.

The check runs when a ticket named by `Closes #n` or `Part of #n` carries `bug` or
`money-loss`, or the branch starts with `fix/`. It skips when the change touches no
`src/` or `tests/` file, or when every ticket that carries `bug` or `money-loss` also
carries `flaky-test` (every named ticket, when none carries those labels).

New tests are the test IDs at the head commit that the merge base does not have. The
old side is the merge base with the head's test files (`src/**/tests.rs`, the Rust files under
`src/**/tests/`, `tests/**`) copied onto it, or, when that does not build, the merge base with the changes that the pull
request's first commit made to other files applied, and the same copy. The fallback replays the
first commit on the merge base, not the commit itself, so a change of the default branch that the
pull request merged stays on the old side with the head's test files that hold its tests. When the
changes conflict only in documents (`.md` files outside `src/`), the old side keeps the lines of
both versions of each conflicting part. No commit holds that text, so a new test that fails there
also runs with those documents as the first commit has them, and as the merge base has them, and a
pass on either counts as a pass on the old side. A conflict in any other file stops the replay, and
so does a document that git cannot merge as text, such as one that a side deleted. When that does
not build, or the changes do not apply, the last attempt is the first commit itself with the same
copy. A pull request of one commit has no such fallback, and merge commits are never its first
commit. A copied `src/**/tests.rs` is declared (`#[cfg(test)] mod tests;`) in its parent module when
the old code does not declare it. The head and the old side build in separate target directories, so
a test that runs the crate's own binary runs that side's binary. Each
new test runs alone (`--exact`), twice on each side, and a run that lasts longer than
`TEST_TIMEOUT` seconds (120 by default) counts as a failure. It must fail both times on
the old side and pass both times at the head. A test listed under
`Guard tests:` in the description, with a reason, may pass on the old side.

The old side lives in a temporary folder, as a git worktree that the script makes anew before each
step that writes in it. Each of its builds starts with an empty target directory. All of it is
removed when the script ends, so the commands it prints for the old side name a folder that is gone.
A warning says when the removal failed; it does not change the exit code. The removal changes the mode
of folders only. The script reads and writes no file of the old side through a link, such as one that
a commit tracks: it stops with exit code 2 and names the link. The code that the script
builds and runs can put something else in place of the temporary folder, such as a link. The script
looks for that before each step that writes or deletes there: it stops with exit code 2, or, at the
removal, leaves what is there and prints the warning. It does not notice a change between that look
and the step.

The script needs Python 3.12 or later.

Exit codes: 0 when the check passes or skips, 1 when it refuses the pull request,
2 when the check could not run.
"""

import contextlib
import json
import os
import re
import shlex
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path

CARGO = os.environ.get("CARGO", "cargo")
BUILD = [CARGO, "test", "--locked", "--no-run", "--message-format=json"]
RUNS = 2
TEST_TIMEOUT = int(os.environ.get("TEST_TIMEOUT", "120"))
# The test files, as git glob patterns: the old side gets the head's, and the first commit's changes leave them out.
TEST_FILES = ("src/**/tests.rs", "src/**/tests/**/*.rs", "tests/**")
CODE_FILES = re.compile(r"^(?:src|tests)/")
# Git attributes that merge a conflicting document by keeping the lines of both versions.
# What a setting of the user or the repository could change about what git prints for a diff.
DIFF_OPTIONS = (
    "--no-ext-diff",
    "--no-textconv",
    "--no-color",
    "--src-prefix=a/",
    "--dst-prefix=b/",
    "--find-renames",
    "--diff-algorithm=myers",
    "--indent-heuristic",
    "--inter-hunk-context=0",
)
DOCUMENT_ATTRIBUTES = "*.md merge=union\n/src/** !merge\n"
RESULT = re.compile(
    r"test result: \w+\. (\d+) passed; (\d+) failed; (\d+) ignored; \d+ measured; \d+ filtered out"
)
TRIGGER_LABELS = frozenset({"bug", "money-loss"})
SKIP_LABEL = "flaky-test"
TOKENS = ("GH_TOKEN", "GITHUB_TOKEN")
REFUSED_OLD = frozenset({"absent", "ignored", "crashed", "unimplemented"})


class CheckError(Exception):
    """The check could not run."""


class BuildError(Exception):
    """The tests did not build."""


def ticket_numbers(body):
    """Return the ticket numbers that `Closes #n` or `Part of #n` names in the description."""
    return [int(n) for n in re.findall(r"(?i)\b(?:closes|part of)\s+#(\d+)", body)]


def decide_trigger(tickets, branch, changed_paths):
    """Return (runs, reason): whether the check runs, and why it skips when it does not.

    tickets holds the set of labels of each ticket the description names. The skip label
    counts only when every ticket that carries a trigger label carries it too, or, when no
    ticket carries a trigger label, every named ticket does; naming another ticket never
    switches the check off.
    """
    triggering = [labels for labels in tickets if labels & TRIGGER_LABELS] or tickets
    if triggering and all(SKIP_LABEL in labels for labels in triggering):
        return False, f"the ticket carries {SKIP_LABEL}"
    if not any(CODE_FILES.match(path) for path in changed_paths):
        return False, "the change touches no src/ or tests/ file"
    if any(labels & TRIGGER_LABELS for labels in tickets) or branch.startswith("fix/"):
        return True, ""
    return False, "the ticket carries neither bug nor money-loss and the branch does not start with fix/"


def guard_tests(body):
    """Return {test path: reason} from the `Guard tests:` list of the description.

    A row is `- <test path>: <reason>`; the list ends at the first line that is not a row.
    Blank lines before the first row are skipped.
    """
    guards = {}
    lines = body.split("\n")
    for index, line in enumerate(lines):
        if re.match(r"\s*(?:\*\*)?Guard tests:?(?:\*\*)?:?\s*$", line):
            rows = 0
            for row in lines[index + 1 :]:
                match = re.match(r"\s*[-*]\s+`?([A-Za-z0-9_]+(?:::[A-Za-z0-9_]+)*)`?\s*:\s+(\S.*)$", row)
                if not match:
                    if row.strip() or rows:
                        break
                    continue
                rows += 1
                guards[match.group(1)] = match.group(2).strip()
    return guards


def split_lines(text):
    """Return the lines of text as git counts them: only a line feed ends one."""
    return text.split("\n")


def added_should_panic(diff):
    """Return the added lines of a diff that name `should_panic`.

    Any added line that holds the word counts, so `#[cfg_attr(test, should_panic)]` and an
    attribute written over several lines are caught as well as `#[should_panic]`. A line that
    starts with `+++` names a file only between a `diff --git` line and the first hunk.
    """
    added = []
    in_file_header = False
    for line in split_lines(diff):
        if line.startswith("diff --git "):
            in_file_header = True
        elif line.startswith("@@"):
            in_file_header = False
        elif not in_file_header and line.startswith("+") and re.search(r"\bshould_panic\b", line):
            added.append(line[1:].strip())
    return added


def classify(returncode, output):
    """Return (verdict, panic message) for one test run.

    The verdicts: pass, fail, absent (no test ran), ignored, crashed (no result line),
    and unimplemented (a `not yet implemented` or `not implemented` panic).
    """
    match = RESULT.search(output)
    panic = ""
    found = re.search(r"panicked at [^\n]*:\n([^\n]*)", output)
    if found:
        panic = found.group(1).strip()
    if not match:
        return "crashed", panic
    passed, failed, ignored = (int(n) for n in match.groups())
    if failed:
        if re.search(r"not (?:yet )?implemented", panic):
            return "unimplemented", panic
        return "fail", panic
    if passed:
        return "pass", ""
    if ignored:
        return "ignored", ""
    return "absent", ""


def judge(old, head, guarded):
    """Return the refusal for one test's verdicts, or "" when they are right.

    old and head are lists of verdicts, one for each run.
    """
    for verdict in set(old):
        if verdict in REFUSED_OLD:
            return f"the old side's verdict is {verdict}"
    if len(set(old)) > 1:
        return "the old side's runs disagree"
    if set(head) != {"pass"}:
        return f"the test does not pass at the head ({', '.join(head)})"
    if old[0] == "pass" and not guarded:
        return "the test passes on the old code and is not listed under Guard tests:"
    return ""


def render_table(rows):
    """Return the table of test, old verdict, head verdict, panic message, and result."""
    lines = ["| test | old | head | panic on old | result |", "|---|---|---|---|---|"]
    for name, old, head, panic, result in rows:
        lines.append(f"| {name} | {'/'.join(old)} | {'/'.join(head)} | {panic or '-'} | {result or 'ok'} |")
    return plain("\n".join(lines))


def run(command, cwd, env=None, check=False, timeout=None):
    """Run a command and return the completed process, text decoded leniently.

    A command that runs past timeout seconds is killed and raises subprocess.TimeoutExpired.
    """
    result = subprocess.run(
        command, cwd=cwd, capture_output=True, text=True, encoding="utf-8", errors="replace",
        env=env, timeout=timeout,
    )
    if check and result.returncode != 0:
        raise CheckError(f"`{' '.join(command)}` failed: {result.stdout}{result.stderr}")
    return result


def quoted(word):
    """Return word quoted for a shell, on one line and with no text that GitHub reads as a command.

    A word that holds a character that cannot be printed, or `##[`, which GitHub reads as a command
    anywhere in a line, is written as bash's `$'...'` with those characters as bytes.
    """
    if word.isprintable() and "##[" not in word:
        return shlex.quote(word)
    return "$'" + "".join(
        char if char.isprintable() and char not in "#'\\" else "".join(f"\\x{byte:02x}" for byte in os.fsencode(char))
        for char in word
    ) + "'"


def plain(text):
    """Return text with no `##[`, which GitHub reads as a command anywhere in a line."""
    return text.replace("##[", "#\\#[")


def inert(text):
    """Return text so that no line after its first starts a command that GitHub would run.

    What a tool prints can hold a file name of the pull request, and a line break in that name.
    """
    return plain("\n| ".join(text.splitlines()))


def say(own, outside=""):
    """Print a line of the script, followed by text from outside that can start no GitHub command.

    own must start the line unless it is a GitHub command of the script itself.
    """
    print(own + inert(outside))


def diff_command(*args):
    """Return the `git diff` command for args, with what a git setting could change fixed."""
    return ["git", "diff", *DIFF_OPTIONS, *args]


def diff_environment():
    """Return the environment for a diff: no git setting or diff variable of the user or the system."""
    env = {
        name: value
        for name, value in os.environ.items()
        if not name.startswith("GIT_CONFIG") and name not in ("GIT_DIFF_OPTS", "GIT_EXTERNAL_DIFF")
    }
    return {**env, "GIT_CONFIG_GLOBAL": os.devnull, "GIT_CONFIG_NOSYSTEM": "1"}


def shown(cwd, command, target_dir=None):
    """Return command as a shell line that runs it in cwd, with CARGO_TARGET_DIR when given."""
    target = f"CARGO_TARGET_DIR={shlex.quote(str(target_dir))} " if target_dir else ""
    return f"cd {shlex.quote(str(cwd))} && {target}{' '.join(map(quoted, command))}"


def list_command(executable):
    """Return the command that lists the tests of a test binary."""
    return [executable, "--list", "--format", "terse"]


def test_command(executable, name):
    """Return the command that runs one test of a test binary alone."""
    return [executable, "--exact", name, "--test-threads=1", "--color", "never"]


def git_bytes(cwd, *args):
    """Run git in cwd and return the bytes of its standard output, raising when git fails.

    A diff is run with diff_command and diff_environment.
    """
    if args[0] == "diff":
        result = subprocess.run(diff_command(*args[1:]), cwd=cwd, capture_output=True, env=diff_environment())
    else:
        result = subprocess.run(["git", *args], cwd=cwd, capture_output=True)
    if result.returncode != 0:
        raise CheckError(f"`{' '.join(['git', *args])}` failed: {result.stderr.decode('utf-8', 'replace')}")
    return result.stdout


def git(cwd, *args):
    """Run git in cwd and return its standard output, raising when git fails.

    Line endings stay as git printed them, so a lone carriage return in a file does not split a line.
    """
    return git_bytes(cwd, *args).decode("utf-8", "replace")


def git_fields(cwd, *args):
    """Run git in cwd with its -z option among args and return the fields it prints, each file name exact."""
    return os.fsdecode(git_bytes(cwd, *args)).split("\0")[:-1]


def build(cwd, env):
    """Build the test binaries and return {label: executable path}, raising BuildError on failure."""
    result = run(BUILD, cwd, env)
    if result.returncode != 0:
        raise BuildError(result.stderr[-4000:])
    binaries = {}
    for line in result.stdout.split("\n"):
        if not line.startswith("{"):
            continue
        message = json.loads(line)
        if message.get("reason") == "compiler-artifact" and message["profile"]["test"] and message.get("executable"):
            target = message["target"]
            binaries[f"{target['kind'][0]}:{target['name']}"] = message["executable"]
    return binaries


def list_tests(binaries, cwd):
    """Return the set of (binary label, test path) that the test binaries list."""
    tests = set()
    for label, executable in binaries.items():
        result = run(list_command(executable), cwd, check=True)
        for line in result.stdout.split("\n"):
            if line.endswith(": test"):
                tests.add((label, line[: -len(": test")]))
    return tests


def run_test(executable, name, cwd):
    """Run one test alone and return (verdict, panic message).

    A test that runs past TEST_TIMEOUT seconds is killed and counts as a failure.
    """
    try:
        result = run(test_command(executable, name), cwd, timeout=TEST_TIMEOUT)
    except subprocess.TimeoutExpired:
        return "fail", f"timed out after {TEST_TIMEOUT} s"
    return classify(result.returncode, result.stdout + result.stderr)


def run_twice(binaries, label, name, cwd):
    """Run one test RUNS times and return a (verdict, panic message) for each run."""
    return [run_test(binaries[label], name, cwd) if label in binaries else ("absent", "") for _ in range(RUNS)]


class OwnFolder(tempfile.TemporaryDirectory):
    """A temporary folder that the script knows by its identity: built code can put something else at its path."""

    def __init__(self):
        # The name is the folder's real path, by which git lists the worktree in it. Python does not delete
        # the folder by itself when the script ends: something else can be at its path then.
        try:
            super().__init__(prefix="fail-before-pass-", dir=os.path.realpath(tempfile.gettempdir()), delete=False)
        except TypeError as error:  # An older Python does not know `delete`, and has made no folder yet.
            raise CheckError("it needs Python 3.12 or later") from error
        self.open()

    def open(self):
        """Keep the folder open until the script ends, so that no other folder gets the number that identifies it."""
        self.made = os.open(self.name, os.O_RDONLY)

    def require(self):
        """Raise an error when something else is at the folder's path, and make the folder again when nothing is."""
        if not os.path.lexists(self.name):
            os.mkdir(self.name, 0o700)
            self.open()
        if not os.path.samestat(os.lstat(self.name), os.fstat(self.made)):
            raise CheckError(f"{self.name} is no longer the folder that the check made")

    def cleanup(self):
        """Remove the folder, after letting its owner list and write every folder in it.

        The method of TemporaryDirectory sets the mode of what it cannot delete, also of a file,
        and a file in the folder can be a hard link to one elsewhere. A link to a folder is left as it is.
        A file that another process deletes during the removal does not stop it.
        """
        def unlock(path):
            if not os.path.islink(path):
                with contextlib.suppress(OSError):  # What stays locked makes the removal fail.
                    os.chmod(path, 0o700)

        def unless_gone(_function, _path, error):
            if not isinstance(error, FileNotFoundError):
                raise error

        if os.path.exists(self.name):
            unlock(self.name)
            for path, folders, _ in os.walk(self.name):
                for name in folders:
                    unlock(os.path.join(path, name))
            shutil.rmtree(self.name, onexc=unless_gone)


def fresh_worktree(repo, folder, commit):
    """Check out commit in a new detached worktree in the temporary folder and return its path.

    The last checkout and the last build are moved aside and deleted, so that nothing that built code
    left there is in the way of the next build. The move and the deletion follow no link in them or in
    their place. What cannot be deleted stays aside until the folder is removed.
    """
    directory = Path(folder.name) / "old"
    folder.require()
    for last in (directory, directory.with_name("old-target")):
        if os.path.lexists(last):
            aside = last.rename(f"{last}-{time.time_ns()}")
            # An older Python fails on a very deep folder with an error that rmtree does not ignore.
            with contextlib.suppress(RecursionError):
                shutil.rmtree(aside, ignore_errors=True)
    # Forced twice, git replaces the first record whose path leads to this directory, also a locked one. That is its
    # record of the last checkout, unless built code put a link at the path of another worktree. Git can be set to
    # ignore upper and lower case there.
    for field in git_fields(repo, "worktree", "list", "--porcelain", "-z"):
        path = field.removeprefix("worktree ")
        if path not in (field, str(directory)) and os.path.realpath(path).casefold() == str(directory).casefold():
            raise CheckError(f"{path} leads to {directory}, so git could drop its record of the worktree there")
    git(repo, "worktree", "add", "--detach", "--force", "--force", str(directory), commit)
    return directory


def remove_old_side(repo, folder):
    """Remove the temporary folder, then git's record of the worktree in it, or print a warning.

    No failure raises an error: the check's exit code must stay as it is. When something else is in
    place of the folder, it stays, and so does the record.
    """
    old_dir = Path(folder.name) / "old"
    try:
        if os.path.lexists(folder.name):
            folder.require()
        folder.cleanup()
        if os.path.lexists(folder.name):
            raise CheckError("something is still there")
        # Nothing is left at this path, so git removes its record of the worktree, also a locked one, and no file.
        if f"worktree {old_dir}" in git_fields(repo, "worktree", "list", "--porcelain", "-z"):
            git(repo, "worktree", "remove", "--force", "--force", str(old_dir))
    except Exception as error:
        warning = inert(f"::warning::The check could not remove {folder.name} or its git worktree: {error}")
        # In ASCII, because printing a character that the output cannot encode would raise an error.
        print(warning.encode("ascii", "backslashreplace").decode())


def checkout_path(directory, path):
    """Return path in the checkout at directory, to read or write it, raising an error when it leads through a link.

    A commit, or what built code left, can put a link there, and what a link names is not the checkout's.
    """
    part = Path(directory)
    for name in Path(path).parts:
        part = part / name
        if part.is_symlink():
            link = part.relative_to(directory).as_posix()
            raise CheckError(f"{link} is a link in the old checkout, so the check does not read or write there")
    return part


def declare_tests_module(directory, path):
    """Declare `mod tests;` in the parent module of a copied src/**/tests.rs, when the old code does not.

    A module's first test file arrives with a `#[cfg(test)] mod tests;` line in a file that
    is not a test file, so without the line the old side never compiles the test.
    """
    parts = Path(path).with_suffix("").parts[:-1]
    candidates = [Path(*parts).with_suffix(".rs"), Path(*parts, "mod.rs")]
    if parts == ("src",):
        candidates = [Path("src", "lib.rs"), Path("src", "main.rs")]
    for candidate in candidates:
        parent = checkout_path(directory, candidate)
        if parent.is_file():
            text = parent.read_text(encoding="utf-8")
            if not re.search(r"\bmod\s+tests\b", text):
                parent.write_text(text.rstrip("\n") + "\n\n#[cfg(test)]\nmod tests;\n", encoding="utf-8")
            return


def copy_head_tests(repo, head, directory):
    """Copy the head's test files onto the worktree at directory."""
    empty = git(repo, "hash-object", "-t", "tree", os.devnull).strip()
    patterns = [f":(glob){pattern}" for pattern in TEST_FILES]
    paths = git_fields(repo, "diff", "-z", "--name-only", "--no-renames", empty, head, "--", *patterns)
    # Rust refuses a module that has both x.rs and x/mod.rs, so the other form of a head's test file goes.
    # Only a test file of the old side goes, and never one of the head: no file name can reach another file.
    stale = set(git_fields(directory, "ls-files", "-z", "--", *patterns)).difference(paths)
    for path in paths:
        if path.endswith(".rs"):
            twin = path[:-len("/mod.rs")] + ".rs" if path.endswith("/mod.rs") else path[:-len(".rs")] + "/mod.rs"
            if twin in stale:
                checkout_path(directory, twin).unlink(missing_ok=True)
        target = checkout_path(directory, path)
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_bytes(subprocess.run(["git", "show", f"{head}:{path}"], cwd=repo, capture_output=True, check=True).stdout)
        if path == "src/tests.rs" or (path.startswith("src/") and path.endswith("/tests.rs")):
            declare_tests_module(directory, path)


def first_commit_diff(commit, *options):
    """Return the command that prints the changes commit made to files other than test files."""
    # `tests/**` does not match a link that has the folder's own name.
    excluded = [":(exclude)tests", *(f":(exclude,glob){pattern}" for pattern in TEST_FILES)]
    return diff_command(*(options or ["--binary", "--unified=3"]), f"{commit}^", commit, "--", ".", *excluded)


def apply_first_commit(repo, commit, directory):
    """Apply the changes commit made to files other than test files onto the worktree at directory.

    When they conflict, they are applied again with DOCUMENT_ATTRIBUTES, which leaves a conflict
    only outside the documents, or in a document that git cannot merge as text, such as one that a
    side deleted. Returns the git command that applied them and, for each document that holds the
    lines of both versions, its path and its path before commit, which differ when commit renamed
    it. Raises BuildError when they do not apply.
    """
    apply = ["git", "apply", "--3way"]
    patch = subprocess.run(
        first_commit_diff(commit), cwd=repo, capture_output=True, check=True, env=diff_environment()
    ).stdout
    documents = {}
    if not patch:
        return apply, documents
    if subprocess.run(apply, cwd=directory, input=patch, capture_output=True).returncode != 0:
        conflicts = git_fields(directory, "diff", "-z", "--name-only", "--diff-filter=U")
        # Each renamed file is three fields: the status, the old path, the new path.
        renames = git_fields(repo, "diff", "-z", "--name-status", "--diff-filter=R", *first_commit_diff(commit)[len(diff_command("--binary", "--unified=3")):])
        old_paths = dict(zip(renames[2::3], renames[1::3]))
        documents = {path: old_paths.get(path, path) for path in conflicts}
        git(directory, "reset", "-q", "--hard")
        with tempfile.NamedTemporaryFile("w", encoding="utf-8", prefix="document-attributes-") as attributes:
            attributes.write(DOCUMENT_ATTRIBUTES)
            attributes.flush()
            apply = ["git", "-c", f"core.attributesFile={attributes.name}", "apply", "--3way"]
            result = subprocess.run(apply, cwd=directory, input=patch, capture_output=True)
        if result.returncode != 0:
            output = (result.stdout + result.stderr).decode("utf-8", "replace")
            raise BuildError(f"its changes do not apply on the merge base: {output}")
    return apply, documents


def ticket_labels(body):
    """Return the set of labels of each ticket that the description names."""
    override = os.environ.get("TICKET_LABELS")
    if override is not None:
        return [{label.strip() for label in ticket.split(",") if label.strip()} for ticket in override.split(";")]
    tickets = []
    for number in ticket_numbers(body):
        result = run(["gh", "issue", "view", str(number), "--json", "labels", "-q", ".labels[].name"], None)
        if result.returncode != 0:
            raise CheckError(f"could not read the labels of #{number}: {result.stderr}")
        tickets.append(set(result.stdout.split()))
    return tickets


def main():
    base, head = os.environ.get("BASE_SHA"), os.environ.get("HEAD_SHA")
    branch, body = os.environ.get("PR_BRANCH", ""), os.environ.get("PR_BODY", "")
    if not base or not head:
        print("::error::BASE_SHA and HEAD_SHA are required.")
        return 2
    repo = Path.cwd()
    folder = None
    try:
        merge_base = git(repo, "merge-base", base, head).strip()
        changed = git(repo, "diff", "--name-only", f"{merge_base}...{head}").split("\n")
        tickets = ticket_labels(body)
        # The token only reads the labels; the pull request's build scripts and tests never get it.
        for name in TOKENS:
            os.environ.pop(name, None)
        runs, reason = decide_trigger(tickets, branch, changed)
        if not runs:
            print(f"Fail-before-pass check skipped: {reason}.")
            return 0
        if "--trigger-only" in sys.argv[1:]:
            print("Fail-before-pass check triggered.")
            output = os.environ.get("GITHUB_OUTPUT")
            if output:
                labels = ";".join(",".join(sorted(ticket)) for ticket in tickets)
                with open(output, "a", encoding="utf-8") as handle:
                    handle.write(f"labels={labels}\ntriggered=true\n")
            return 0
        # --text: an attribute of the pull request, or a NUL byte, would otherwise make git print no lines.
        added = added_should_panic(git(repo, "diff", "-U0", "--text", f"{merge_base}...{head}", "--", "src", "tests"))
        if added:
            say("::error::The pull request adds #[should_panic]; it hides the failure that proves the bug. Lines: ", "; ".join(added))
            return 1
        # The head and the old side build in separate target directories: a test that runs a
        # binary of the crate (CARGO_BIN_EXE_<name>) has the path of that side's binary built in.
        folder = OwnFolder()
        head_env = {**os.environ, "CARGO_TARGET_DIR": str(repo / "target")}
        old_env = {**os.environ, "CARGO_TARGET_DIR": str(Path(folder.name) / "old-target")}
        git(repo, "checkout", "--detach", "-q", head)
        head_binaries = build(repo, head_env)
        head_tests = list_tests(head_binaries, repo)
        commands = [f"head build: {shown(repo, BUILD, head_env['CARGO_TARGET_DIR'])}"]
        old_dir = fresh_worktree(repo, folder, merge_base)
        merge_binaries = build(old_dir, old_env)
        merge_tests = list_tests(merge_binaries, old_dir)
        commands.append(f"merge base build: {shown(old_dir, BUILD, old_env['CARGO_TARGET_DIR'])}")
        new_tests = sorted(head_tests - merge_tests)
        for label in sorted({label for label, _ in new_tests}):
            commands.append(f"head list: {shown(repo, list_command(head_binaries[label]))}")
            if label in merge_binaries:
                commands.append(f"merge base list: {shown(old_dir, list_command(merge_binaries[label]))}")
        if not new_tests:
            print("::error::The pull request adds no test, so nothing proves the bug is fixed.")
            return 1
        print(f"New tests: {len(new_tests)}")
        old_binaries = None
        first = git(repo, "rev-list", "--reverse", "--no-merges", f"{merge_base}..{head}").split("\n")[0]
        # Each attempt: what the old side is, the commit checked out, and whether the first
        # commit's own changes are applied on it.
        attempts = [(f"the merge base ({merge_base})", merge_base, False)]
        if first and first != head:
            attempts.append((f"the merge base ({merge_base}) with the first commit's changes ({first}) applied", merge_base, True))
            attempts.append((f"the first commit ({first})", first, False))
        for attempt, checkout, replay in attempts:
            if old_binaries:
                break
            documents = {}
            try:
                fresh_worktree(repo, folder, checkout)
                if replay:
                    apply, documents = apply_first_commit(repo, first, old_dir)
                if documents:
                    print(
                        "The first commit's changes conflict only in documents, so the old side keeps the lines of both versions: "
                        + ", ".join(map(quoted, documents))
                    )
                copy_head_tests(repo, head, old_dir)
                old_binaries = build(old_dir, old_env)
                if replay:
                    commands.append(
                        f"old side apply, the first commit's changes to other files on the merge base {merge_base}: "
                        f"{shown(old_dir, first_commit_diff(first))} | {shlex.join(apply)}"
                    )
                commands.append(f"old side build, the head's test files on {attempt}: {shown(old_dir, BUILD, old_env['CARGO_TARGET_DIR'])}")
            except BuildError as error:
                say(f"The head's tests do not build on {attempt}: ", str(error))
        if not old_binaries:
            print("::error::head tests do not compile on old code or stub commit")
            return 1
        old_runs = {}
        for label, name in new_tests:
            old_runs[label, name] = run_twice(old_binaries, label, name, old_dir)
            if label in old_binaries:
                commands.append(f"old run: {shown(old_dir, test_command(old_binaries[label], name))}")
        # A failure on merged documents can come from their text alone, which no commit holds. When
        # the merge base has no file at a renamed document's new name, its text goes there too, so
        # that what embeds the document builds. It cannot go there when a document of the merge
        # base has the name of a folder on that path.
        take = ["git", "--literal-pathspecs", "checkout", "-q"]
        base_files = set(git_fields(repo, "ls-tree", "-r", "-z", "--name-only", merge_base))
        base_documents = sorted({*documents, *documents.values()} & base_files)
        # Each copy writes the file that it is listed under.
        copies = {
            path: ["sh", "-c", f"{shlex.join(['git', 'show', f'{merge_base}:{old_path}'])} > {shlex.quote(path)}"]
            for path, old_path in documents.items()
            if path not in base_files and not any(str(folder) in base_documents for folder in Path(path).parents)
        }
        restores = [
            (first, [[*take, first, "--", *documents]], {}),
            (merge_base, [[*take, merge_base, "--", *base_documents]], copies),
        ]
        for commit, restore, written in restores if documents else ():
            fresh_worktree(repo, folder, merge_base)
            apply_first_commit(repo, first, old_dir)
            copy_head_tests(repo, head, old_dir)
            for command in restore:
                run(command, old_dir, check=True)
            for path, command in written.items():
                checkout_path(old_dir, path)
                run(command, old_dir, check=True)
            binaries = build(old_dir, old_env)
            commands.append(
                f"old side build, the documents as {commit} has them: "
                + " && ".join([*(shown(old_dir, command) for command in [*restore, *written.values()]), shown(old_dir, BUILD, old_env["CARGO_TARGET_DIR"])])
            )
            for (label, name), old in old_runs.items():
                if {verdict for verdict, _ in old} == {"fail"}:
                    again = run_twice(binaries, label, name, old_dir)
                    commands.append(f"old run: {shown(old_dir, test_command(binaries[label], name))}")
                    if {verdict for verdict, _ in again} != {"fail"}:
                        print(plain(f"{label} {name} does not fail with the documents as {commit} has them."))
                        old_runs[label, name] = again
        guards = guard_tests(body)
        rows, failed = [], False
        for label, name in new_tests:
            old = old_runs[label, name]
            new = run_twice(head_binaries, label, name, repo)
            problem = judge([v for v, _ in old], [v for v, _ in new], name in guards)
            failed = failed or bool(problem)
            rows.append((f"{label} {name}", [v for v, _ in old], [v for v, _ in new], old[0][1], problem))
    except (CheckError, BuildError, subprocess.CalledProcessError, OSError, ValueError, LookupError) as error:
        say("::error::The fail-before-pass check could not run: ", str(error))
        return 2
    finally:
        if folder:
            remove_old_side(repo, folder)
    print(render_table(rows))
    for label, name in new_tests:
        commands.append(f"head run: {shown(repo, test_command(head_binaries[label], name))}")
    print(f"Commands (each run command runs {RUNS} times, and an old run uses the old side build listed before it):\n" + "\n".join(f"- {command}" for command in commands))
    unused = sorted(set(guards) - {name for _, name in new_tests})
    if unused:
        print("::warning::Guard tests that are not new tests: " + ", ".join(unused))
    return 1 if failed else 0


if __name__ == "__main__":
    # A character that the output cannot encode is printed escaped and does not end the script with an error.
    # Python has no output at all when it starts with a closed one.
    if sys.stdout:
        sys.stdout.reconfigure(errors="backslashreplace")
    sys.exit(main())
