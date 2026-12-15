#!/usr/bin/env python3
"""Fail when a test that a decision record requires does not exist.

Usage: required_tests.py REGISTRY TEST_LIST

REGISTRY is `.github/required-tests.txt`: one required test per line, as the
test's full path (module path and function name), a vertical bar, and the
decision that requires it. Blank lines and lines that start with `#` are
ignored. TEST_LIST is the output of `cargo test -- --list`, whose test lines
end with `: test`.

Exit codes: 0 when every listed test exists, 1 when a listed test is absent
(each is named), 2 when the check could not run: an unreadable or empty
registry, a malformed or repeated row, or a test list with no tests.
"""

import sys

TEST_SUFFIX = ": test"


def read_registry(path):
    """Return the registry rows as (test path, decision, line number), or raise ValueError."""
    rows = []
    seen = {}
    with open(path, encoding="utf-8") as registry:
        for number, raw in enumerate(registry, start=1):
            line = raw.strip()
            if not line or line.startswith("#"):
                continue
            test, bar, decision = (part.strip() for part in line.partition("|"))
            if not bar or not test or not decision or " " in test:
                raise ValueError(f"line {number} is not `<test path> | <decision>`: {line}")
            if test in seen:
                raise ValueError(f"line {number} lists {test} again; line {seen[test]} has it")
            seen[test] = number
            rows.append((test, decision, number))
    if not rows:
        raise ValueError("the registry lists no test")
    return rows


def read_tests(path):
    """Return the set of test paths in the output of `cargo test -- --list`."""
    with open(path, encoding="utf-8") as listing:
        tests = {
            line.rstrip("\n")[: -len(TEST_SUFFIX)]
            for line in listing
            if line.rstrip("\n").endswith(TEST_SUFFIX)
        }
    if not tests:
        raise ValueError("the test list has no test")
    return tests


def main(argv):
    if len(argv) != 3:
        print(__doc__)
        return 2
    try:
        rows = read_registry(argv[1])
        tests = read_tests(argv[2])
    except (OSError, ValueError) as error:
        print(f"::error::The required-test check could not run: {error}")
        return 2
    missing = [(test, decision) for test, decision, _ in rows if test not in tests]
    for test, decision in missing:
        print(f"::error::Required test not found: {test} ({decision}). A required test was renamed, moved, or removed, or its row is wrong.")
    if missing:
        return 1
    print(f"All {len(rows)} required tests exist.")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
