#!/usr/bin/env python3
"""Fail a change that touches a harness path and any other path.

Usage: harness_paths.py BASE HEAD

The change is the diff from the merge base of BASE and HEAD to HEAD, the same
range a pull request shows. The harness paths are those of ADR-0021 decision 15.
A changed Cargo.toml is split by meaning: its lint and profile settings
(`[lints]` and `[profile.*]`) are harness settings, and the rest of the file is
not. A Cargo.toml change that alters no setting at all, such as a comment, is
counted as a harness change, so that the check fails closed.

Exit codes: 0 when the change is harness only or has no harness path, 1 when it
mixes the two, 2 when the check could not run.
"""

import subprocess
import sys
import tomllib

HARNESS_DIRS = (".github/", ".claude/")
HARNESS_FILES = frozenset(
    {
        "CLAUDE.md",
        "CODEOWNERS",
        "docs/CODEOWNERS",
        "deny.toml",
        "rust-toolchain.toml",
        "clippy.toml",
        "docs/decisions/0021-gates-and-harness-build-order.md",
        "docs/decisions/0026-test-strategy-and-engineering-standards.md",
        "docs/decisions/0027-pull-request-review.md",
    }
)
CARGO_TOML = "Cargo.toml"
CARGO_HARNESS_KEYS = ("lints", "profile")


def git(*args):
    """Run git and return its standard output, raising when git fails."""
    return subprocess.run(
        ["git", *args], check=True, capture_output=True, text=True
    ).stdout


def changed_paths(base, head):
    """List every path the change adds, deletes, or modifies; a rename lists both names."""
    out = git("diff", "--no-renames", "--name-only", "-z", base, head, "--")
    return [path for path in out.split("\0") if path]


def cargo_manifest(commit):
    """Parse Cargo.toml at a commit, or return an empty table when the file is absent."""
    try:
        text = git("show", f"{commit}:{CARGO_TOML}")
    except subprocess.CalledProcessError:
        return {}
    return tomllib.loads(text)


def cargo_parts(base, head):
    """Say whether a changed Cargo.toml changes harness settings, other settings, or both."""
    old = cargo_manifest(base)
    new = cargo_manifest(head)
    harness = any(old.get(key) != new.get(key) for key in CARGO_HARNESS_KEYS)
    rest = {k: v for k, v in old.items() if k not in CARGO_HARNESS_KEYS} != {
        k: v for k, v in new.items() if k not in CARGO_HARNESS_KEYS
    }
    if not harness and not rest:
        harness = True
    return harness, rest


def is_harness(path):
    """Say whether a path other than Cargo.toml is a harness path."""
    return path in HARNESS_FILES or path.startswith(HARNESS_DIRS)


def classify(base, head):
    """Split the paths changed since the merge base into harness paths and other paths."""
    base = git("merge-base", base, head).strip()
    harness, other = [], []
    for path in changed_paths(base, head):
        if path == CARGO_TOML:
            lints_or_profile, rest = cargo_parts(base, head)
            if lints_or_profile:
                harness.append(f"{path} [lints] or [profile.*]")
            if rest:
                other.append(f"{path} outside [lints] and [profile.*]")
        elif is_harness(path):
            harness.append(path)
        else:
            other.append(path)
    return harness, other


def main(argv):
    if len(argv) != 3:
        print("usage: harness_paths.py BASE HEAD", file=sys.stderr)
        return 2
    base, head = argv[1], argv[2]
    try:
        harness, other = classify(base, head)
    except (subprocess.CalledProcessError, tomllib.TOMLDecodeError) as err:
        detail = getattr(err, "stderr", "") or str(err)
        print(f"::error::The harness-path check could not run: {detail.strip()}")
        return 2
    print(f"Changes from the merge base of {base} and {head}:")
    for path in harness:
        print(f"  harness: {path}")
    for path in other:
        print(f"  other:   {path}")
    if harness and other:
        print(
            "::error::This change touches a harness path and another path. "
            "A pull request that changes a harness path changes nothing else "
            "(ADR-0021 decision 15)."
        )
        return 1
    print("Harness-path check passed.")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
