#!/usr/bin/env python3
"""Print the systems the CI tests job runs on for a pull request, as a JSON list.

Usage: mac_needed.py BASE HEAD

The macOS tests are left out only when every path changed since the merge base of
BASE and HEAD is one that neither the program nor its Rust tests read or build
from (ADR-0026 decision 22). Any other path, a symbolic link, an empty list and a
list that cannot be read all keep macOS. A renamed file counts with both names.
CI runs this script, and harness_paths.py which it imports, from a checkout of
the base commit, so a pull request cannot change its own answer.
"""

import json
import subprocess
import sys

import harness_paths

LINUX = "ubuntu-latest"
MACOS = "macos-latest"
UNREAD_DIRS = (".claude/", ".github/", "docs/")
UNREAD_FILES = frozenset(
    {
        "CLAUDE.md",
        "CONTRIBUTING.md",
        "LICENSE",
        "README.md",
        "SECURITY.md",
    }
)
# Under an unread directory, but these keep macOS: the workflow that runs the tests,
# the two scripts that decide, and the record that a Rust test includes. They are
# written in lower case and matched without regard to case, because the default
# macOS file system takes another spelling for the same file.
READ_FILES = frozenset(
    {
        ".github/scripts/harness_paths.py",
        ".github/scripts/mac_needed.py",
        ".github/workflows/ci.yml",
        "docs/decisions/0006-duplicate-removal.md",
    }
)


def is_unread(path, symlink):
    """Say whether a changed path is on the list. A listed name is matched exactly, so another spelling is not on it."""
    if symlink or path.casefold() in READ_FILES:
        return False
    return path in UNREAD_FILES or path.startswith(UNREAD_DIRS)


def systems(base, head):
    """Return the systems for the change from the merge base of `base` and `head` to `head`."""
    try:
        base = harness_paths.git("merge-base", base, head).strip()
        entries = harness_paths.changed_entries(base, head)
    except (subprocess.CalledProcessError, UnicodeDecodeError) as err:
        print(f"::warning::The changed files could not be read, so macOS runs: {err}", file=sys.stderr)
        return [LINUX, MACOS]
    if entries and all(is_unread(path, symlink) for path, symlink in entries):
        return [LINUX]
    return [LINUX, MACOS]


if __name__ == "__main__":
    if len(sys.argv) != 3:
        sys.exit("usage: mac_needed.py BASE HEAD")
    print(json.dumps(systems(sys.argv[1], sys.argv[2])))
