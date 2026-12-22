#!/usr/bin/env python3
"""Check that the macOS tests run where ADR-0026 decision 22 puts them.

The nightly workflow runs the same test commands as the old macOS pull request job. The release workflow runs the tests and the tests of the local hooks in a macOS job of their own, and the build job needs that job and runs no tests.
"""
import re
import sys
from pathlib import Path

WORKFLOWS = Path(__file__).resolve().parents[1] / "workflows"


def job_block(text, name):
    """Return the lines of the top-level job `name`, up to the next job."""
    match = re.search(rf"^  {re.escape(name)}:\n(.*?)(?=^  \S|\Z)", text, re.S | re.M)
    return match.group(1) if match else ""


def main():
    release = (WORKFLOWS / "release.yml").read_text()
    nightly = (WORKFLOWS / "nightly-macos.yml").read_text()
    macos_tests = job_block(release, "macos-tests")
    build = job_block(release, "build")
    failures = []

    def check(ok, message):
        if not ok:
            failures.append(message)

    check("cargo test" not in build, "the release build job runs tests")
    check("macos-latest" in nightly and "schedule:" in nightly and "workflow_dispatch:" in nightly, "nightly-macos.yml does not run on macOS on a schedule and by hand")
    check("test-hooks.sh" in nightly and "cargo test --locked" in nightly and "ignored with no reason" in nightly, "nightly-macos.yml does not run the tests, the refusal of a test ignored with no reason, and the hook tests")
    check("runs-on: macos-latest" in macos_tests, "release.yml has no macOS test job")
    check("ignored with no reason" in macos_tests and "test-hooks.sh" in macos_tests and "cargo test --locked" in macos_tests, "the release macOS test job does not run the tests and the hook tests")
    check("macos-tests" in build.split("strategy:")[0] and "needs:" in build, "the release build job does not need the macOS test job")
    check("cache" not in macos_tests, "the release macOS test job uses a cache")
    if failures:
        print("\n".join(failures))
        return 1
    print("ok")
    return 0


if __name__ == "__main__":
    sys.exit(main())
