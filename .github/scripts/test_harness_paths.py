#!/usr/bin/env python3
"""Run harness_paths.py against a table of cases, each in a temporary git repository.

Usage: test_harness_paths.py

Each case starts from the same base commit, applies its changes on a branch,
and expects the exit code of the check: 0 passes, 1 fails as mixed or for a
documentation test fenced `ignore`, and 2 means the check could not run.
"""

import os
import subprocess
import sys
import tempfile
from pathlib import Path

CHECK = Path(__file__).resolve().with_name("harness_paths.py")
FENCE_ERROR = "::error::A documentation test is fenced ignore"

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


def doc(fence, marker="///"):
    """Return a Rust source with a documentation test opened by the given fence line."""
    return f"{marker} {fence}\n{marker} let x = 1;\n{marker} ```\npub fn f() {{}}\n"


# Each case: name, changes as {path: new text, or None to delete, or ("rename", new path)},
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
    ("harness only, base branch moved on with product code", {".github/workflows/ci.yml": "name: CI 2\n"}, {"src/lib.rs": "//! On main.\n"}, 0),
    ("no change", {}, None, 0),
]

# Each case: name, changes as in CASES, and whether the check refuses a documentation
# test fenced `ignore`. A refused case must exit 1 and print the fence error; any other
# case must exit 0.
FENCE_CASES = [
    ("doc test fenced ignore", {"src/lib.rs": doc("```ignore")}, True),
    ("doc test fenced rust,ignore", {"src/lib.rs": doc("```rust,ignore")}, True),
    ("doc test fenced rust ignore", {"src/lib.rs": doc("```rust ignore")}, True),
    ("doc test fenced ignore after a space", {"src/lib.rs": doc("``` ignore")}, True),
    ("doc test fenced ignore-windows", {"src/lib.rs": doc("```ignore-windows")}, True),
    ("doc test fenced ignore with tildes", {"src/lib.rs": doc("~~~ignore")}, True),
    ("doc test fenced ignore with four backticks", {"src/lib.rs": doc("````ignore")}, True),
    ("doc test fenced ignore in an inner doc comment", {"src/lib.rs": doc("```ignore", "//!")}, True),
    ("doc test fenced ignore in a block doc comment", {"src/lib.rs": "/**\n * ```ignore\n * let x = 1;\n * ```\n */\npub fn f() {}\n"}, True),
    ("doc test fenced ignore in a doc attribute", {"src/lib.rs": '#[doc = "```ignore"]\npub fn f() {}\n'}, True),
    ("doc test fenced ignore in a nested module", {"src/storage/mod.rs": doc("```ignore")}, True),
    ("doc test fenced ignore under tests", {"tests/cli.rs": doc("```ignore")}, True),
    ("doc test fenced ignore with a harness change", {"src/lib.rs": doc("```ignore"), ".github/workflows/ci.yml": "name: CI 2\n"}, True),
    ("doc test fenced no_run", {"src/lib.rs": doc("```no_run")}, False),
    ("doc test fenced text", {"src/lib.rs": doc("```text")}, False),
    ("doc test fenced rust,should_panic", {"src/lib.rs": doc("```rust,should_panic")}, False),
    ("doc test with no info string", {"src/lib.rs": doc("```")}, False),
    ("ignore fence in a plain comment is not a doc test", {"src/lib.rs": doc("```ignore", "//")}, False),
    ("ignore fence outside src and tests", {"README.md": "```ignore\nx\n```\n", "benches/bench.rs": doc("```ignore")}, False),
]


def git(repo, *args):
    """Run git in the temporary repository with a fixed identity and no signing."""
    subprocess.run(
        ["git", "-c", "user.name=test", "-c", "user.email=test@example.invalid",
         "-c", "commit.gpgsign=false", *args],
        cwd=repo, check=True, capture_output=True, text=True,
    )


def write(repo, files):
    """Apply a set of changes to the working tree and stage them."""
    for path, content in files.items():
        target = repo / path
        if content is None:
            git(repo, "rm", "-q", path)
        elif isinstance(content, tuple):
            (repo / content[1]).parent.mkdir(parents=True, exist_ok=True)
            git(repo, "mv", path, content[1])
        else:
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_text(content)
            git(repo, "add", path)


def run_case(changes, base_moves, base="main"):
    """Build the case in a fresh repository and return the check's exit code and output."""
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
        return result.returncode, result.stdout + result.stderr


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
        code, output = run_case(changes, base_moves)
        report(name, expected, code, output, code == expected)
    for name, changes, refused in FENCE_CASES:
        code, output = run_case(changes, None)
        expected = 1 if refused else 0
        report(name, expected, code, output, code == expected and (FENCE_ERROR in output) == refused)
    code, output = run_case({}, None, base="0" * 40)
    report("unknown base commit", 2, code, output, code == 2)
    print(f"{total - failures} of {total} cases passed.")
    return 1 if failures else 0

if __name__ == "__main__":
    sys.exit(main())
