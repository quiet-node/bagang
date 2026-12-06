#!/usr/bin/env python3
"""Fail a change that touches a harness path and any other path, and a documentation test fenced `ignore`.

Usage: harness_paths.py BASE HEAD

The change is the diff from the merge base of BASE and HEAD to HEAD, the same
range a pull request shows. The harness paths are those of ADR-0021 decision 15.
A changed Cargo.toml is split by meaning: its lint and profile settings
(`[lints]` and `[profile.*]`) are harness settings, and the rest of the file is
not. A Cargo.toml change that alters no setting at all, such as a comment, is
counted as a harness change, so that the check fails closed.

The Rust sources under src/ and tests/ at HEAD are also read for a code fence
whose info string holds `ignore` or `ignore-<target>`, such as ```ignore or
```rust,ignore: rustdoc skips such a documentation test, and no lint asks for a
reason (ADR-0026 decision 20).

Exit codes: 0 when the change is harness only or has no harness path and no
documentation test is fenced `ignore`, 1 when the change mixes the two or a
documentation test is fenced `ignore`, 2 when the check could not run.
"""

import re
import subprocess
import sys
import tomllib

HARNESS_DIRS = (".github/", ".claude/", ".cargo/")
HARNESS_FILES = frozenset(
    {
        "CLAUDE.md",
        "CODEOWNERS",
        "deny.toml",
        "rust-toolchain.toml",
        "clippy.toml",
        "docs/decisions/0020-code-layout-and-rust-tools.md",
        "docs/decisions/0021-gates-and-harness-build-order.md",
        "docs/decisions/0026-test-strategy-and-engineering-standards.md",
        "docs/decisions/0027-pull-request-review.md",
    }
)
CARGO_TOML = "Cargo.toml"
CARGO_HARNESS_KEYS = ("lints", "profile")
SOURCE_DIRS = ("src", "tests")
# A fence of three or more backticks or tildes that opens a line, after an
# optional doc comment marker or `#[doc = "`; the rest of the line is its info string.
FENCE = re.compile(r'^\s*(?://[/!]|/\*[*!]|\*|#!?\[doc\s*=\s*r?#*")?\s*(?:`{3,}|~{3,})(.*)$')


def git(*args):
    """Run git and return its standard output, raising when git fails."""
    return subprocess.run(
        ["git", *args], check=True, capture_output=True, encoding="utf-8"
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


def is_ignore_fence(line):
    """Say whether a line opens a code fence whose info string marks the test ignored."""
    match = FENCE.match(line)
    if not match:
        return False
    tokens = re.split(r"[^\w.-]+", match.group(1))
    return any(token == "ignore" or token.startswith("ignore-") for token in tokens)


def ignored_doc_tests(head):
    """List each line of a Rust source under src/ or tests/ at HEAD that fences a test `ignore`."""
    names = git("ls-tree", "-r", "-z", "--name-only", head, "--", *SOURCE_DIRS)
    found = []
    for path in names.split("\0"):
        if not path.endswith(".rs"):
            continue
        text = git("show", f"{head}:{path}")
        for number, line in enumerate(text.splitlines(), start=1):
            if is_ignore_fence(line):
                found.append(f"{path}:{number}: {line.strip()}")
    return found


def main(argv):
    if len(argv) != 3:
        print("usage: harness_paths.py BASE HEAD", file=sys.stderr)
        return 2
    base, head = argv[1], argv[2]
    try:
        harness, other = classify(base, head)
        fences = ignored_doc_tests(head)
    except (subprocess.CalledProcessError, tomllib.TOMLDecodeError, UnicodeDecodeError) as err:
        detail = getattr(err, "stderr", "") or str(err)
        print(f"::error::The harness-path check could not run: {detail.strip()}")
        return 2
    print(f"Changes from the merge base of {base} and {head}:")
    for path in harness:
        print(f"  harness: {path}")
    for path in other:
        print(f"  other:   {path}")
    failed = False
    if harness and other:
        print(
            "::error::This change touches a harness path and another path. "
            "A pull request that changes a harness path changes nothing else "
            "(ADR-0021 decision 15)."
        )
        failed = True
    for fence in fences:
        print(
            f"::error::A documentation test is fenced ignore at {fence}. "
            "Fence it no_run or text instead (ADR-0026 decision 20)."
        )
        failed = True
    if failed:
        return 1
    print("Harness-path check passed.")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
