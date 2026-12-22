#!/usr/bin/env python3
"""Check that test_macos_workflows.py fails on each way of breaking the macOS rules of ADR-0026 decision 22.

Each case copies the workflows and the check to a temporary folder, breaks one workflow, and requires the check to exit 1. The unbroken copy must exit 0.
"""
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

GITHUB = Path(__file__).resolve().parents[1]
CHECK = "test_macos_workflows.py"


def run_check(edits):
    """Copy the check and the three workflows, apply `edits` as {file: (old, new)}, and return the check's exit code."""
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp) / ".github"
        (root / "scripts").mkdir(parents=True)
        (root / "workflows").mkdir()
        shutil.copy(GITHUB / "scripts" / CHECK, root / "scripts" / CHECK)
        for name in ("ci.yml", "release.yml", "nightly-macos.yml"):
            text = (GITHUB / "workflows" / name).read_text()
            if name in edits:
                old, new = edits[name]
                assert text.count(old) == 1, f"{name}: {old!r} must occur once"
                text = text.replace(old, new)
            (root / "workflows" / name).write_text(text)
        return subprocess.run([sys.executable, str(root / "scripts" / CHECK)], capture_output=True).returncode


class MacosWorkflowChecks(unittest.TestCase):
    def test_unbroken_workflows_pass(self):
        self.assertEqual(run_check({}), 0)

    def test_release_build_with_always_fails(self):
        self.assertEqual(run_check({"release.yml": ("    runs-on: ${{ matrix.os }}\n    timeout-minutes: 30\n", "    runs-on: ${{ matrix.os }}\n    if: ${{ always() }}\n    timeout-minutes: 30\n")}), 1)

    def test_release_macos_tests_continue_on_error_fails(self):
        self.assertEqual(run_check({"release.yml": ("    runs-on: macos-latest\n    timeout-minutes: 30\n", "    runs-on: macos-latest\n    continue-on-error: true\n    timeout-minutes: 30\n")}), 1)

    def test_release_need_only_in_a_comment_fails(self):
        self.assertEqual(run_check({"release.yml": ("needs: [guard, money-loss, macos-tests]", "needs: [guard, money-loss] # macos-tests")}), 1)

    def test_nightly_on_linux_fails(self):
        self.assertEqual(run_check({"nightly-macos.yml": ("    runs-on: macos-latest\n", "    runs-on: ubuntu-latest\n")}), 1)

    def test_nightly_without_schedule_fails(self):
        self.assertEqual(run_check({"nightly-macos.yml": ('  schedule:\n    - cron: "41 4 * * *"\n', '  # schedule:\n')}), 1)

    def test_pull_request_tests_on_macos_fail(self):
        self.assertEqual(run_check({"ci.yml": ("        os: [ubuntu-latest]\n    runs-on: ${{ matrix.os }}\n    timeout-minutes: 20\n", "        os: [ubuntu-latest, macos-latest]\n    runs-on: ${{ matrix.os }}\n    timeout-minutes: 20\n")}), 1)


if __name__ == "__main__":
    unittest.main()
