#!/usr/bin/env python3
"""Fail a change that touches a harness path and any other path.

Usage: harness_paths.py BASE HEAD

The change is the diff from the merge base of BASE and HEAD to HEAD, the same
range a pull request shows. The harness paths are those of ADR-0021 decision 15,
with their alternate names: a harness directory named without its slash, a
symbolic link, `.clippy.toml`, and `rust-toolchain`. Names are compared
without regard to case, so `claude.md` and `.Cargo/config.toml` are harness
paths, and so is a path that differs from Cargo.toml only in case. A changed
Cargo.toml is split by meaning: its lint and profile settings (`[lints]` and
`[profile.*]`) are harness settings, and the rest of the file is not. A
Cargo.toml change that alters no setting at all, such as a comment, is counted
as a harness change, so that the check fails closed.

Output, the contract of Keel's `paths.harness_check_command` (Keel SPEC
section 8.1): standard output holds each changed harness path, each followed by
a NUL, and nothing else; standard error holds the listing for a person. Exit
codes: 0 when the change is harness only or has no harness path, 1 when the
change mixes the two, 2 when the check could not run, with nothing on standard
output.
"""

import subprocess
import sys

try:
    import tomllib
except ModuleNotFoundError:
    print(
        "::error::The harness-path check could not run: it needs Python 3.11 or later "
        f"for tomllib, and this is Python {sys.version.split()[0]}."
    )
    sys.exit(2)

HARNESS_DIRS = (".github/", ".claude/", ".cargo/")
HARNESS_FILES = frozenset(
    {
        ".github",
        ".claude",
        ".cargo",
        "CLAUDE.md",
        "CODEOWNERS",
        "deny.toml",
        "rust-toolchain.toml",
        "rust-toolchain",
        "clippy.toml",
        ".clippy.toml",
        "docs/decisions/0020-code-layout-and-rust-tools.md",
        "docs/decisions/0021-gates-and-harness-build-order.md",
        "docs/decisions/0026-test-strategy-and-engineering-standards.md",
        "docs/decisions/0027-pull-request-review.md",
    }
)
SYMLINK_MODE = "120000"
CARGO_TOML = "Cargo.toml"
FOLDED_DIRS = tuple(name.casefold() for name in HARNESS_DIRS)
FOLDED_FILES = frozenset(name.casefold() for name in HARNESS_FILES | {CARGO_TOML})
CARGO_HARNESS_KEYS = ("lints", "profile")


def git(*args):
    """Run git and return its standard output, raising when git fails."""
    return subprocess.run(
        ["git", *args], check=True, capture_output=True, encoding="utf-8"
    ).stdout


def changed_entries(base, head):
    """List each path the change adds, deletes, or modifies, and whether either side is a symbolic link.

    A rename lists both names.
    """
    fields = git("diff", "--no-renames", "--raw", "-z", base, head, "--").split("\0")
    entries = []
    for meta, path in zip(fields[0::2], fields[1::2]):
        old_mode, new_mode = meta.lstrip(":").split()[:2]
        entries.append((path, SYMLINK_MODE in (old_mode, new_mode)))
    return entries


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
    """Say whether a path other than Cargo.toml is a harness path, without regard to case.

    A path that differs from Cargo.toml only in case is a harness path.
    """
    name = path.casefold()
    return name in FOLDED_FILES or name.startswith(FOLDED_DIRS)


def classify(base, head):
    """Split the paths changed since the merge base into harness paths and other paths.

    Each list holds (path, note) pairs: the bare path, and the reason it is in that list
    when the path alone does not show it, or an empty note.
    """
    base = git("merge-base", base, head).strip()
    harness, other = [], []
    for path, symlink in changed_entries(base, head):
        if symlink:
            harness.append((path, "symbolic link"))
        elif path == CARGO_TOML:
            lints_or_profile, rest = cargo_parts(base, head)
            if lints_or_profile:
                harness.append((path, "[lints] or [profile.*]"))
            if rest:
                other.append((path, "outside [lints] and [profile.*]"))
        elif is_harness(path):
            harness.append((path, ""))
        else:
            other.append((path, ""))
    return harness, other


def listing(kind, entries):
    """Return one line for a person for each (path, note) pair, labelled with its kind."""
    return [f"  {kind} {path}" + (f" ({note})" if note else "") for path, note in entries]


def main(argv):
    """Print the changed harness paths for Keel and the listing for a person; return the exit code."""
    if len(argv) != 3:
        print("usage: harness_paths.py BASE HEAD", file=sys.stderr)
        return 2
    base, head = argv[1], argv[2]
    try:
        harness, other = classify(base, head)
    except (subprocess.CalledProcessError, tomllib.TOMLDecodeError, UnicodeDecodeError) as err:
        detail = getattr(err, "stderr", "") or str(err)
        print(f"::error::The harness-path check could not run: {detail.strip()}", file=sys.stderr)
        return 2
    lines = [f"Changes from the merge base of {base} and {head}:"]
    lines += listing("harness:", harness) + listing("other:  ", other)
    if harness and other:
        lines.append(
            "::error::This change touches a harness path and another path. "
            "A pull request that changes a harness path changes nothing else "
            "(ADR-0021 decision 15)."
        )
    else:
        lines.append("Harness-path check passed.")
    print("\n".join(lines), file=sys.stderr)
    sys.stdout.write("".join(f"{path}\0" for path, _ in harness))
    return 1 if harness and other else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
