#!/usr/bin/env python3
"""Check which systems mac_needed.py and the CI step that runs it choose for the tests job."""

import json
import os
import pathlib
import re
import shutil
import subprocess
import sys
import tempfile
import unittest

import yaml

import mac_needed

SCRIPTS = pathlib.Path(__file__).resolve().parent
CI = SCRIPTS.parent / "workflows" / "ci.yml"
LINUX = ["ubuntu-latest"]
BOTH = ["ubuntu-latest", "macos-latest"]
UNREAD = (
    ".claude/settings.json",
    ".claude/hooks/stop-checks.sh",
    ".claude/skills/rust-standards/SKILL.md",
    ".github/required-tests.txt",
    ".github/scripts/money_loss.py",
    ".github/workflows/keel-pr-check.yml",
    ".github/workflows/release.yml",
    "CLAUDE.md",
    "CONTRIBUTING.md",
    "LICENSE",
    "README.md",
    "SECURITY.md",
    "docs/decisions/0021-gates-and-harness-build-order.md",
    "docs/owner-guide.md",
)
READ = (
    ".cargo/config.toml",
    ".github/scripts/harness_paths.py",
    ".github/scripts/mac_needed.py",
    ".github/workflows/ci.yml",
    ".mcp.json",
    "Cargo.lock",
    "Cargo.toml",
    "build.rs",
    "docs/decisions/0006-duplicate-removal.md",
    "install.sh",
    "rust-toolchain.toml",
    "skills/bagang/SKILL.md",
    "src/lib.rs",
    "tests/engine/main.rs",
    "a-new-file",
    "readme.md",
    ".github-x",
    "Docs/x.md",
    "docs-extra/x",
    "src/LICENSE",
    "tests/fixtures/plaid/README.md",
)
# Other spellings of the files under an unread directory that keep macOS: the default macOS file system ignores case.
SPELLINGS = (
    ".github/scripts/Harness_paths.py",
    ".github/scripts/MAC_NEEDED.py",
    ".github/workflows/CI.yml",
    "docs/decisions/0006-Duplicate-removal.md",
)


class Repository(unittest.TestCase):
    """A throwaway repository whose first commit holds every path above."""

    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = pathlib.Path(folder.name)
        self.git("init", "-q")
        for path in UNREAD + READ:
            self.write(path, f"{path}\n")
        self.base = self.commit()

    def git(self, *args):
        identity = ["-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false"]
        return subprocess.run(["git", *identity, *args], cwd=self.root, check=True, capture_output=True, text=True).stdout.strip()

    def write(self, path, text):
        target = self.root / path
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(text)

    def commit(self):
        self.git("add", "-A")
        self.git("commit", "-q", "--allow-empty", "-m", "c")
        return self.git("rev-parse", "HEAD")

    def changed(self, *paths):
        for path in paths:
            self.write(path, "changed\n")
        return self.commit()


class ScriptTests(Repository):
    def systems(self, head, base=None):
        run = subprocess.run(
            [sys.executable, "-B", str(SCRIPTS / "mac_needed.py"), base or self.base, head],
            cwd=self.root, check=True, capture_output=True, text=True,
        )
        return json.loads(run.stdout)

    def check(self, expected, head, base=None):
        self.assertEqual(self.systems(head, base), expected)

    def test_each_unread_path_runs_linux_only(self):
        for path in UNREAD:
            with self.subTest(path=path):
                self.git("reset", "-q", "--hard", self.base)
                self.check(LINUX, self.changed(path))

    def test_a_keel_version_move_runs_linux_only(self):
        self.check(LINUX, self.changed(".claude/settings.json", ".github/workflows/keel-pr-check.yml"))

    def test_each_other_path_runs_both(self):
        for path in READ:
            with self.subTest(path=path):
                self.git("reset", "-q", "--hard", self.base)
                self.check(BOTH, self.changed(path))

    def test_another_spelling_of_a_file_that_keeps_macos_runs_both(self):
        for path in SPELLINGS:
            with self.subTest(path=path):
                self.assertFalse(mac_needed.is_unread(path, False))

    def test_what_the_base_branch_gained_does_not_count(self):
        head = self.changed("README.md")
        self.git("reset", "-q", "--hard", self.base)
        self.check(LINUX, head, base=self.changed("src/lib.rs"))

    def test_a_name_that_is_not_utf_8_runs_both(self):
        with open(os.fsencode(self.root / "docs") + b"/\xff", "wb") as file:
            file.write(b"x")
        self.check(BOTH, self.commit())

    def test_a_mix_runs_both(self):
        self.check(BOTH, self.changed("README.md", "src/lib.rs"))

    def test_a_rename_counts_both_names(self):
        for old, new in (("src/lib.rs", "docs/lib.rs"), ("docs/owner-guide.md", "src/guide.md")):
            with self.subTest(old=old):
                self.git("reset", "-q", "--hard", self.base)
                self.git("mv", old, new)
                self.check(BOTH, self.commit())

    def test_a_symbolic_link_runs_both(self):
        os.symlink("../src/lib.rs", self.root / "docs" / "link")
        self.check(BOTH, self.commit())

    def test_an_empty_change_runs_both(self):
        self.check(BOTH, self.base)

    def test_an_unreadable_change_runs_both(self):
        self.check(BOTH, self.changed("README.md"), base="0" * 40)


class TestJobTests(unittest.TestCase):
    """The tests job of ci.yml, whose macOS run the list leaves out."""

    def test_every_github_file_it_uses_on_macos_keeps_macos(self):
        steps = yaml.safe_load(CI.read_text())["jobs"]["test"]["steps"]
        on_macos = "".join(str(step) for step in steps if step.get("if") != "runner.os == 'Linux'")
        pattern = r"\.github/[\w./-]*\w"
        self.assertIn(".github/scripts/required_tests.py", re.findall(pattern, "".join(map(str, steps))))
        for path in re.findall(pattern, on_macos):
            with self.subTest(path=path):
                self.assertFalse(mac_needed.is_unread(path, False))


class DecidingJobTests(unittest.TestCase):
    """The job of ci.yml that chooses the systems."""

    def test_nothing_of_the_pull_request_is_checked_out_or_run_in_it(self):
        steps = yaml.safe_load(CI.read_text())["jobs"]["test-systems"]["steps"]
        self.assertEqual([step.get("id") or step["uses"].partition("@")[0] for step in steps], ["actions/checkout", "pick"])
        self.assertEqual(steps[0]["with"]["ref"], "${{ github.event.pull_request.base.sha || github.sha }}")


class StepTests(Repository):
    """The shell of the step in ci.yml that chooses the systems."""

    SCRIPT = ".github/scripts/mac_needed.py"
    LINUX_ALWAYS = "print('[\"ubuntu-latest\"]')\n"

    def step(self, head, event="pull_request"):
        steps = yaml.safe_load(CI.read_text())["jobs"]["test-systems"]["steps"]
        shell = next(step["run"] for step in steps if step.get("id") == "pick")
        output = self.root / ".git" / "output"
        output.write_text("")
        pull = event == "pull_request"
        if event == "pull_request":
            self.git("checkout", "-q", self.base)  # the job checks out the base commit
        env = {**os.environ, "EVENT": event, "PR_BASE": self.base if pull else "", "PR_HEAD": head if pull else "", "GITHUB_OUTPUT": str(output)}
        subprocess.run(["bash", "-e", "-c", shell], cwd=self.root, env=env, check=True, capture_output=True)
        name, _, value = output.read_text().strip().partition("=")
        self.assertEqual(name, "systems")
        return json.loads(value)

    def base_with_the_scripts(self):
        for name in ("mac_needed.py", "harness_paths.py"):
            (self.root / ".github/scripts" / name).write_bytes((SCRIPTS / name).read_bytes())
        self.base = self.commit()

    def test_the_base_script_decides(self):
        self.base_with_the_scripts()
        self.assertEqual(self.step(self.changed("README.md")), LINUX)

    def test_a_pull_request_cannot_excuse_itself(self):
        self.base_with_the_scripts()
        self.write(self.SCRIPT, self.LINUX_ALWAYS)
        self.assertEqual(self.step(self.changed("src/lib.rs")), BOTH)

    def test_a_base_without_the_script_runs_both(self):
        shutil.rmtree(self.root / ".github/scripts")
        self.base = self.commit()
        self.write(self.SCRIPT, self.LINUX_ALWAYS)
        self.assertEqual(self.step(self.changed("README.md")), BOTH)

    def test_a_base_script_that_fails_fails_the_step(self):
        self.write(self.SCRIPT, "raise SystemExit(1)\n")
        self.base = self.commit()
        with self.assertRaises(subprocess.CalledProcessError):
            self.step(self.changed("README.md"))

    def test_another_event_runs_both(self):
        self.base_with_the_scripts()
        for event in ("push", "workflow_dispatch"):
            with self.subTest(event=event):
                self.assertEqual(self.step(self.changed("README.md"), event), BOTH)


if __name__ == "__main__":
    unittest.main()
