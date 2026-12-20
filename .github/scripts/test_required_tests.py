#!/usr/bin/env python3
"""Run required_tests.py against a table of cases, each with its own registry and test binaries.

Usage: test_required_tests.py

Each case writes a registry, a fake test binary for each source file named in the
case, and the `--message-format=json` output of `cargo test --no-run` that points at
them. It runs the check and expects its exit code (0 passes, 1 names a missing test,
2 means the check could not run) and the text that the output must hold.
"""

import json
import os
import stat
import subprocess
import sys
import tempfile
from pathlib import Path

CHECK = Path(__file__).resolve().with_name("required_tests.py")

LIB_LISTING = """a::tests::kept: test
a::tests::other: test
a::tests::slow: test
b::tests::bench: benchmark
c: test

3 tests, 1 benchmark
"""
LIB = "src/lib.rs"
ENGINE = "tests/engine/main.rs"
REGISTRY = """# A comment, then a blank line.

src/lib.rs | a::tests::kept | ADR-0026 decision 1
src/lib.rs | c | ADR-0026 decision 2
"""

# Each case: name, registry text, binaries (source file to listing text), expected exit code,
# text the output must hold.
CASES = [
    ("every listed test is present", REGISTRY, {LIB: LIB_LISTING}, 0, "All 2 required tests exist."),
    (
        "a test absent from the list is named",
        REGISTRY + "src/lib.rs | a::tests::gone | ADR-0026 decision 3\n",
        {LIB: LIB_LISTING},
        1,
        "src/lib.rs a::tests::gone (ADR-0026 decision 3)",
    ),
    (
        "a renamed test is named",
        REGISTRY,
        {LIB: LIB_LISTING.replace("a::tests::kept: test", "a::tests::kept_renamed: test")},
        1,
        "src/lib.rs a::tests::kept (ADR-0026 decision 1)",
    ),
    (
        "a benchmark does not count as a test",
        REGISTRY + "src/lib.rs | b::tests::bench | ADR-0026 decision 3\n",
        {LIB: LIB_LISTING},
        1,
        "b::tests::bench (ADR-0026 decision 3)",
    ),
    (
        "a longer name does not stand in for a listed one",
        REGISTRY,
        {LIB: LIB_LISTING.replace("a::tests::kept: test", "a::tests::kept_longer: test")},
        1,
        "a::tests::kept (",
    ),
    (
        "a test of the same path in another binary does not stand in for the listed one",
        REGISTRY,
        {
            LIB: LIB_LISTING.replace("a::tests::kept: test", "a::tests::kept_renamed: test"),
            ENGINE: "a::tests::kept: test\n",
        },
        1,
        "src/lib.rs a::tests::kept (ADR-0026 decision 1)",
    ),
    (
        "a test is found in the binary the row names",
        REGISTRY + "tests/engine/main.rs | a::tests::kept | ADR-0026 decision 3\n",
        {LIB: LIB_LISTING, ENGINE: "a::tests::kept: test\n"},
        0,
        "All 3 required tests exist.",
    ),
    (
        "a row naming a binary that is not built is named",
        REGISTRY + "tests/gone.rs | a::tests::kept | ADR-0026 decision 3\n",
        {LIB: LIB_LISTING},
        1,
        "tests/gone.rs a::tests::kept (ADR-0026 decision 3)",
    ),
    ("an empty registry could not run", "# nothing\n", {LIB: LIB_LISTING}, 2, "lists no test"),
    ("a row without a decision could not run", "src/lib.rs | a::tests::kept\n", {LIB: LIB_LISTING}, 2, "line 1"),
    ("a row without a test could not run", "src/lib.rs | | ADR-0026 decision 1\n", {LIB: LIB_LISTING}, 2, "line 1"),
    ("a row without a source file could not run", "a::tests::kept | ADR-0026 decision 1\n", {LIB: LIB_LISTING}, 2, "line 1"),
    (
        "a test path with a space could not run",
        "src/lib.rs | a::tests::kept extra | ADR-0026 decision 1\n",
        {LIB: LIB_LISTING},
        2,
        "line 1",
    ),
    (
        "a source file with a space could not run",
        "src/my lib.rs | a::tests::kept | ADR-0026 decision 1\n",
        {LIB: LIB_LISTING},
        2,
        "line 1",
    ),
    (
        "a repeated row could not run",
        REGISTRY + "src/lib.rs | a::tests::kept | ADR-0026 decision 1\n",
        {LIB: LIB_LISTING},
        2,
        "line 5 lists src/lib.rs a::tests::kept again",
    ),
    ("a build with no test could not run", REGISTRY, {LIB: "running 0 tests\n"}, 2, "no test"),
    ("a build with no test binary could not run", REGISTRY, {}, 2, "no test"),
]


def build(tmp, binaries):
    """Write a fake test binary for each source file, and return the build output that names them."""
    lines = []
    for number, (source, listing) in enumerate(binaries.items()):
        listing_file = Path(tmp) / f"listing-{number}.txt"
        listing_file.write_text(listing)
        executable = Path(tmp) / f"binary-{number}"
        executable.write_text(f'#!/bin/sh\n[ "$1" = "--list" ] || exit 3\ncat "{listing_file}"\n')
        executable.chmod(executable.stat().st_mode | stat.S_IXUSR)
        lines.append(json.dumps({
            "reason": "compiler-artifact",
            "target": {"src_path": str(Path.cwd() / source)},
            "profile": {"test": True},
            "executable": str(executable),
        }))
    lines.append(json.dumps({
        "reason": "compiler-artifact",
        "target": {"src_path": str(Path.cwd() / "build.rs")},
        "profile": {"test": False},
        "executable": None,
    }))
    lines.append(json.dumps({"reason": "build-finished", "success": True}))
    return "\n".join(lines) + "\n"


def run_case(registry, binaries):
    """Run the check on the registry text and the fake binaries, and return its exit code and output."""
    with tempfile.TemporaryDirectory() as tmp:
        registry_file = Path(tmp) / "required-tests.txt"
        build_file = Path(tmp) / "build.json"
        registry_file.write_text(registry)
        build_file.write_text(build(tmp, binaries))
        result = subprocess.run(
            [sys.executable, str(CHECK), str(registry_file), str(build_file)],
            capture_output=True, text=True,
        )
        return result.returncode, result.stdout + result.stderr


def main():
    failures = 0
    for name, registry, binaries, expected, text in CASES:
        code, output = run_case(registry, binaries)
        ok = code == expected and text in output
        print(f"{'ok' if ok else 'FAIL':4} expected {expected}, got {code}: {name}")
        if not ok:
            failures += 1
            print(output)
    code = subprocess.run([sys.executable, str(CHECK), "/nonexistent", "/nonexistent"],
                          capture_output=True, text=True).returncode
    ok = code == 2
    print(f"{'ok' if ok else 'FAIL':4} expected 2, got {code}: unreadable files")
    failures += 0 if ok else 1
    total = len(CASES) + 1
    print(f"{total - failures} of {total} cases passed.")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
