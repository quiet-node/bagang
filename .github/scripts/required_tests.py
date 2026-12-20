#!/usr/bin/env python3
"""Fail when a test that a decision record requires does not exist.

Usage: required_tests.py REGISTRY BUILD

REGISTRY is `.github/required-tests.txt`: one required test per line, as the
source file of the test binary that holds it, the test's full path (module path
and function name), and the decision that requires it, separated by vertical
bars. Blank lines and lines that start with `#` are ignored.

BUILD is the output of `cargo test --no-run --message-format=json`. The check
runs each test binary it names with `--list` and looks for each row in the
binary of its source file, so a test of the same path in another binary never
stands in for a listed one. The test lines of a listing end with `: test`.

Exit codes: 0 when every listed test exists, 1 when a listed test is absent
(each is named), 2 when the check could not run: an unreadable or empty
registry, a malformed or repeated row, a build that names no test binary, a
binary that does not list, or a build with no test.
"""

import json
import os
import subprocess
import sys

TEST_SUFFIX = ": test"


def read_registry(path):
    """Return the registry rows as (source file, test path, decision, line number), or raise ValueError."""
    rows = []
    seen = {}
    with open(path, encoding="utf-8") as registry:
        for number, raw in enumerate(registry, start=1):
            line = raw.strip()
            if not line or line.startswith("#"):
                continue
            parts = [part.strip() for part in line.split("|", 2)]
            if len(parts) != 3 or not all(parts) or " " in parts[0] or " " in parts[1]:
                raise ValueError(f"line {number} is not `<source file> | <test path> | <decision>`: {line}")
            source, test, decision = parts
            if (source, test) in seen:
                raise ValueError(f"line {number} lists {source} {test} again; line {seen[(source, test)]} has it")
            seen[(source, test)] = number
            rows.append((source, test, decision, number))
    if not rows:
        raise ValueError("the registry lists no test")
    return rows


def read_binaries(path):
    """Return {source file: test binary} for every test binary in the build output."""
    binaries = {}
    with open(path, encoding="utf-8") as build:
        for line in build:
            try:
                message = json.loads(line)
            except json.JSONDecodeError:
                continue
            if message.get("reason") != "compiler-artifact" or not message.get("profile", {}).get("test"):
                continue
            if message.get("executable"):
                source = os.path.relpath(message["target"]["src_path"])
                binaries[source] = message["executable"]
    if not binaries:
        raise ValueError("the build has no test binary")
    return binaries


def list_tests(executable):
    """Return the set of test paths a test binary lists with `--list`."""
    result = subprocess.run([executable, "--list"], capture_output=True, text=True)
    if result.returncode != 0:
        raise ValueError(f"{executable} --list exited {result.returncode}")
    return {
        line[: -len(TEST_SUFFIX)]
        for line in result.stdout.splitlines()
        if line.endswith(TEST_SUFFIX)
    }


def main(argv):
    if len(argv) != 3:
        print(__doc__)
        return 2
    try:
        rows = read_registry(argv[1])
        binaries = read_binaries(argv[2])
        tests = {source: list_tests(executable) for source, executable in binaries.items()}
    except (OSError, ValueError) as error:
        print(f"::error::The required-test check could not run: {error}")
        return 2
    if not any(tests.values()):
        print("::error::The required-test check could not run: the build lists no test")
        return 2
    missing = [(source, test, decision) for source, test, decision, _ in rows if test not in tests.get(source, ())]
    for source, test, decision in missing:
        print(f"::error::Required test not found: {source} {test} ({decision}). A required test was renamed, moved, or removed, or its row is wrong.")
    if missing:
        return 1
    print(f"All {len(rows)} required tests exist.")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
