#!/usr/bin/env python3
"""Run harness_paths.py against a table of cases, each in a temporary git repository.

Usage: test_harness_paths.py

Each case starts from the same base commit, applies its changes on a branch,
and expects the exit code of the check: 0 passes, 1 fails as mixed, and 2 means
the check could not run. Every case also checks the output contract of Keel's
`paths.harness_check_command`: standard output holds only the changed harness
paths, each followed by a NUL, and nothing when the check could not run. A last
check fails when `paths.harness` in `.claude/keel.toml` names other paths than
the check does.
"""

import importlib.util
import os
import subprocess
import sys
import tempfile
import tomllib
from pathlib import Path

CHECK = Path(__file__).resolve().with_name("harness_paths.py")
KEEL_CONFIG = CHECK.parents[2] / ".claude" / "keel.toml"

CARGO = """[package]
name = "bagang"
version = "0.0.0"
edition = "2024"

[dependencies]

[lints.rust]
unsafe_code = "forbid"

[lints.clippy]
unwrap_used = "deny"

[profile.release]
overflow-checks = true
"""

BASE_FILES = {
    "Cargo.toml": CARGO,
    "src/lib.rs": "//! Bagang.\n",
    "README.md": "# Bagang\n",
    "CLAUDE.md": "# Bagang\n",
    "CODEOWNERS": "* @owner\n",
    "clippy.toml": "allow-unwrap-in-tests = true\n",
    ".github/workflows/ci.yml": "name: CI\n",
    ".claude/settings.json": "{}\n",
    "docs/decisions/0019-license-and-repository.md": "# ADR-0019\n",
    "docs/decisions/0020-code-layout-and-rust-tools.md": "# ADR-0020\n",
    "docs/decisions/0021-gates-and-harness-build-order.md": "# ADR-0021\n",
    "docs/decisions/0026-test-strategy-and-engineering-standards.md": "# ADR-0026\n",
    "docs/decisions/0027-pull-request-review.md": "# ADR-0027\n",
}

DEPENDENCY = CARGO.replace("[dependencies]\n", '[dependencies]\nserde = "1"\n')
LINT = CARGO.replace('unwrap_used = "deny"', 'unwrap_used = "allow"')
PROFILE = CARGO.replace("overflow-checks = true", "overflow-checks = false")
LINT_AND_DEPENDENCY = DEPENDENCY.replace('unwrap_used = "deny"', 'unwrap_used = "allow"')
PROFILE_AND_DEPENDENCY = DEPENDENCY.replace("overflow-checks = true", "overflow-checks = false")
DOTTED_PROFILE = CARGO.replace("[package]\n", "profile.dev.overflow-checks = false\n\n[package]\n")
COMMENT = CARGO.replace("[lints.rust]\n", "[lints.rust]\n# A comment.\n")
CAP_LINTS = '[build]\nrustflags = ["--cap-lints", "allow"]\n'


# Each case: name, changes as {path: new text, or None to delete, or ("rename", new path),
# or ("symlink", link target), or ("index", text) to stage a file in the index only},
# commits that land on the base branch after the case branched, and the expected exit code.
CASES = [
    ("harness only", {".github/workflows/ci.yml": "name: CI 2\n"}, None, 0),
    ("product only", {"src/lib.rs": "//! Changed.\n"}, None, 0),
    ("documents only, no gate record", {"docs/decisions/0019-license-and-repository.md": "# Changed\n"}, None, 0),
    ("mixed: .github and src", {".github/workflows/ci.yml": "name: CI 2\n", "src/lib.rs": "//! Changed.\n"}, None, 1),
    ("mixed: .claude and README", {".claude/settings.json": "{\"a\": 1}\n", "README.md": "# Changed\n"}, None, 1),
    ("harness: .claude and .github together", {".claude/settings.json": "{\"a\": 1}\n", ".github/workflows/ci.yml": "name: CI 2\n"}, None, 0),
    ("one gate record and CLAUDE.md", {"docs/decisions/0026-test-strategy-and-engineering-standards.md": "# Changed\n", "CLAUDE.md": "# Changed\n"}, None, 0),
    ("one gate record and another record", {"docs/decisions/0021-gates-and-harness-build-order.md": "# Changed\n", "docs/decisions/0019-license-and-repository.md": "# Changed\n"}, None, 1),
    ("ADR-0020 and a Cargo.toml lint change", {"docs/decisions/0020-code-layout-and-rust-tools.md": "# Changed\n", "Cargo.toml": LINT}, None, 0),
    ("ADR-0020 and src", {"docs/decisions/0020-code-layout-and-rust-tools.md": "# Changed\n", "src/lib.rs": "//! Changed.\n"}, None, 1),
    (".cargo/config.toml only", {".cargo/config.toml": CAP_LINTS}, None, 0),
    (".cargo/config.toml and src", {".cargo/config.toml": CAP_LINTS, "src/lib.rs": "//! Changed.\n"}, None, 1),
    ("docs/CODEOWNERS is not a harness path", {"docs/CODEOWNERS": "* @other\n", ".github/workflows/ci.yml": "name: CI 2\n"}, None, 1),
    ("CODEOWNERS and src", {"CODEOWNERS": "* @other\n", "src/lib.rs": "//! Changed.\n"}, None, 1),
    ("new rust-toolchain.toml and deny.toml", {"rust-toolchain.toml": "[toolchain]\n", "deny.toml": "[bans]\n"}, None, 0),
    ("look-alike path .githubx is not harness", {".githubx/file": "x\n", ".github/workflows/ci.yml": "name: CI 2\n"}, None, 1),
    ("Cargo.toml lint change only", {"Cargo.toml": LINT}, None, 0),
    ("Cargo.toml lint change and clippy.toml", {"Cargo.toml": LINT, "clippy.toml": "\n"}, None, 0),
    ("Cargo.toml lint change and src", {"Cargo.toml": LINT, "src/lib.rs": "//! Changed.\n"}, None, 1),
    ("Cargo.toml profile change and src", {"Cargo.toml": PROFILE, "src/lib.rs": "//! Changed.\n"}, None, 1),
    ("Cargo.toml lint change with a dependency change", {"Cargo.toml": LINT_AND_DEPENDENCY}, None, 1),
    ("Cargo.toml profile change with a dependency change", {"Cargo.toml": PROFILE_AND_DEPENDENCY}, None, 1),
    ("Cargo.toml dependency change only, with src", {"Cargo.toml": DEPENDENCY, "src/lib.rs": "//! Changed.\n"}, None, 0),
    ("Cargo.toml dependency change with .github", {"Cargo.toml": DEPENDENCY, ".github/workflows/ci.yml": "name: CI 2\n"}, None, 1),
    ("Cargo.toml profile set by a dotted key, with src", {"Cargo.toml": DOTTED_PROFILE, "src/lib.rs": "//! Changed.\n"}, None, 1),
    ("Cargo.toml comment only, with src, fails closed", {"Cargo.toml": COMMENT, "src/lib.rs": "//! Changed.\n"}, None, 1),
    ("Cargo.toml deleted", {"Cargo.toml": None}, None, 1),
    ("rename within .github", {".github/workflows/ci.yml": ("rename", ".github/workflows/main.yml")}, None, 0),
    ("rename within src", {"src/lib.rs": ("rename", "src/main.rs")}, None, 0),
    ("rename from src into .github", {"src/lib.rs": ("rename", ".github/lib.rs")}, None, 1),
    ("rename of a gate record to another record name", {"docs/decisions/0027-pull-request-review.md": ("rename", "docs/decisions/0028-review.md")}, None, 1),
    ("deleted harness file only", {"clippy.toml": None}, None, 0),
    ("deleted harness file and src", {"clippy.toml": None, "src/lib.rs": "//! Changed.\n"}, None, 1),
    ("deleted src file only", {"src/lib.rs": None}, None, 0),
    ("symlink .cargo into src, with a config under it and src", {".cargo": ("symlink", "src/cfg"), "src/cfg/config.toml": CAP_LINTS, "src/lib.rs": "//! Changed.\n"}, None, 1),
    ("symlink only", {"docs/readme-link.md": ("symlink", "../README.md")}, None, 0),
    ("symlink and src", {"docs/readme-link.md": ("symlink", "../README.md"), "src/lib.rs": "//! Changed.\n"}, None, 1),
    ("src file replaced by a symlink, with another src file", {"src/lib.rs": ("symlink", "other.rs"), "src/other.rs": "//! Other.\n"}, None, 1),
    ("regular file named .cargo and src", {".cargo": CAP_LINTS, "src/lib.rs": "//! Changed.\n"}, None, 1),
    (".clippy.toml only", {".clippy.toml": "allow-unwrap-in-tests = true\n"}, None, 0),
    (".clippy.toml and src", {".clippy.toml": "allow-unwrap-in-tests = true\n", "src/lib.rs": "//! Changed.\n"}, None, 1),
    ("rust-toolchain only", {"rust-toolchain": "1.88.0\n"}, None, 0),
    ("rust-toolchain and src", {"rust-toolchain": "1.88.0\n", "src/lib.rs": "//! Changed.\n"}, None, 1),
    ("harness only, base branch moved on with product code", {".github/workflows/ci.yml": "name: CI 2\n"}, {"src/lib.rs": "//! On main.\n"}, 0),
    ("no change", {}, None, 0),
]

# Cases whose standard output is checked exactly: name, changes, and the harness paths the check
# prints, in order, each followed by a NUL.
OUTPUT_CASES = [
    ("product only prints nothing", {"src/lib.rs": "//! Changed.\n"}, []),
    ("harness only prints the path", {".github/workflows/ci.yml": "name: CI 2\n"}, [".github/workflows/ci.yml"]),
    ("mixed prints only the harness path", {".github/workflows/ci.yml": "name: CI 2\n", "src/lib.rs": "//! Changed.\n"}, [".github/workflows/ci.yml"]),
    ("Cargo.toml lint change prints the bare name", {"Cargo.toml": LINT, "src/lib.rs": "//! Changed.\n"}, ["Cargo.toml"]),
    ("Cargo.toml dependency change prints nothing", {"Cargo.toml": DEPENDENCY}, []),
    ("symlink prints the bare name", {"docs/readme-link.md": ("symlink", "../README.md")}, ["docs/readme-link.md"]),
    ("rename within .github prints both names", {".github/workflows/ci.yml": ("rename", ".github/workflows/main.yml")}, [".github/workflows/ci.yml", ".github/workflows/main.yml"]),
]

# Case variants of harness names, each added with a src change. Each must fail as mixed and be
# listed as a harness path. They are staged in the index only, so that a case-insensitive file
# system does not fold them into the base files of the same name.
CASE_VARIANTS = [
    ("claude.md", "# Bagang\n"),
    ("cargo.toml", CARGO),
    (".Cargo/config.toml", CAP_LINTS),
    (".Claude/settings.json", "{}\n"),
]


def git(repo, *args, stdin=None):
    """Run git in the temporary repository with a fixed identity and no signing, and return its output."""
    return subprocess.run(
        ["git", "-c", "user.name=test", "-c", "user.email=test@example.invalid",
         "-c", "commit.gpgsign=false", *args],
        cwd=repo, check=True, capture_output=True, text=True, input=stdin,
    ).stdout


def write(repo, files):
    """Apply a set of changes to the working tree and stage them."""
    for path, content in files.items():
        target = repo / path
        if content is None:
            git(repo, "rm", "-q", path)
        elif content[0] == "rename":
            (repo / content[1]).parent.mkdir(parents=True, exist_ok=True)
            git(repo, "mv", path, content[1])
        elif content[0] == "index":
            blob = git(repo, "hash-object", "-w", "--stdin", stdin=content[1]).strip()
            git(repo, "-c", "core.ignorecase=false", "update-index", "--add",
                "--cacheinfo", f"100644,{blob},{path}")
        elif content[0] == "symlink":
            target.parent.mkdir(parents=True, exist_ok=True)
            if target.exists():
                target.unlink()
            target.symlink_to(content[1])
            git(repo, "add", "--", path)
        else:
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_text(content)
            git(repo, "add", path)


def run_case(changes, base_moves, base="main"):
    """Build the case in a fresh repository and return the check's exit code, standard output, and standard error."""
    with tempfile.TemporaryDirectory() as tmp:
        repo = Path(tmp)
        git(repo, "init", "-q", "-b", "main")
        write(repo, BASE_FILES)
        git(repo, "commit", "-q", "-m", "base")
        git(repo, "checkout", "-q", "-b", "change")
        write(repo, changes)
        git(repo, "commit", "-q", "--allow-empty", "-m", "change")
        if base_moves:
            git(repo, "checkout", "-q", "main")
            write(repo, base_moves)
            git(repo, "commit", "-q", "-m", "main moves on")
        result = subprocess.run(
            [sys.executable, str(CHECK), base, "change"],
            cwd=repo, capture_output=True, text=True, env={**os.environ, "LC_ALL": "C"},
        )
        return result.returncode, result.stdout, result.stderr


def printed_paths(stdout):
    """Return the paths of a NUL-separated standard output, or None when it breaks the contract.

    The contract: empty, or paths that each end with a NUL and hold no line break.
    """
    if stdout and not stdout.endswith("\0") or "\n" in stdout:
        return None
    return stdout.split("\0")[:-1]


def keel_list_differences():
    """Return the paths that only paths.harness of keel.toml, or only harness_paths.py, names."""
    spec = importlib.util.spec_from_file_location("harness_paths", CHECK)
    check = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(check)
    named = set(check.HARNESS_DIRS) | check.HARNESS_FILES
    listed = set(tomllib.loads(KEEL_CONFIG.read_text())["paths"]["harness"])
    return sorted(listed ^ named)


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

    for name, changes, base_moves, expected in CASES:
        code, stdout, stderr = run_case(changes, base_moves)
        report(name, expected, code, stdout + stderr,
               code == expected and printed_paths(stdout) is not None)
    for name, changes, paths in OUTPUT_CASES:
        code, stdout, stderr = run_case(changes, None)
        report(name, f"0 or 1 printing {paths}", code, repr(stdout) + "\n" + stderr,
               code in (0, 1) and printed_paths(stdout) == paths)
    for path, text in CASE_VARIANTS:
        code, stdout, stderr = run_case({path: ("index", text), "src/lib.rs": "//! Changed.\n"}, None)
        report(f"case variant {path} and src", 1, code, repr(stdout) + "\n" + stderr,
               code == 1 and printed_paths(stdout) == [path])
    code, stdout, stderr = run_case({}, None, base="0" * 40)
    report("unknown base commit prints nothing", 2, code, repr(stdout) + "\n" + stderr,
           code == 2 and stdout == "")
    differences = keel_list_differences()
    report("keel.toml paths.harness names the paths harness_paths.py names", "no difference",
           differences, "", not differences)
    print(f"{total - failures} of {total} cases passed.")
    return 1 if failures else 0

if __name__ == "__main__":
    sys.exit(main())
