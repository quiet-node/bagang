#!/usr/bin/env python3
"""Run required_tests.py against a table of cases, each with its own registry and test list.

Usage: test_required_tests.py

Each case writes a registry and the output of `cargo test -- --list`, runs the
check, and expects its exit code (0 passes, 1 names a missing test, 2 means the
check could not run) and the text that the output must hold.
"""

import re
import subprocess
import sys
import tempfile
from pathlib import Path

CHECK = Path(__file__).resolve().with_name("required_tests.py")

LISTING = """a::tests::kept: test
a::tests::other: test
a::tests::slow: test
b::tests::bench: benchmark
c: test

3 tests, 1 benchmark
"""
REGISTRY = """# A comment, then a blank line.

a::tests::kept | ADR-0026 decision 1
c | ADR-0026 decision 2
"""

# Each case: name, registry text, listing text, expected exit code, text the output must hold.
CASES = [
    ("every listed test is present", REGISTRY, LISTING, 0, "All 2 required tests exist."),
    (
        "a test absent from the list is named",
        REGISTRY + "a::tests::gone | ADR-0026 decision 3\n",
        LISTING,
        1,
        "a::tests::gone (ADR-0026 decision 3)",
    ),
    (
        "a renamed test is named",
        REGISTRY,
        LISTING.replace("a::tests::kept: test", "a::tests::kept_renamed: test"),
        1,
        "a::tests::kept (ADR-0026 decision 1)",
    ),
    (
        "a benchmark does not count as a test",
        REGISTRY + "b::tests::bench | ADR-0026 decision 3\n",
        LISTING,
        1,
        "b::tests::bench (ADR-0026 decision 3)",
    ),
    (
        "a longer name does not stand in for a listed one",
        REGISTRY,
        LISTING.replace("a::tests::kept: test", "a::tests::kept_longer: test"),
        1,
        "a::tests::kept (",
    ),
    ("an empty registry could not run", "# nothing\n", LISTING, 2, "lists no test"),
    ("a row without a decision could not run", "a::tests::kept\n", LISTING, 2, "line 1"),
    ("a row without a test could not run", "| ADR-0026 decision 1\n", LISTING, 2, "line 1"),
    (
        "a repeated row could not run",
        REGISTRY + "a::tests::kept | ADR-0026 decision 1\n",
        LISTING,
        2,
        "line 5 lists a::tests::kept again",
    ),
    ("an empty test list could not run", REGISTRY, "running 0 tests\n", 2, "no test"),
]


def run_case(registry, listing):
    """Run the check on the two texts and return its exit code and output."""
    with tempfile.TemporaryDirectory() as tmp:
        registry_file = Path(tmp) / "required-tests.txt"
        listing_file = Path(tmp) / "list.txt"
        registry_file.write_text(registry)
        listing_file.write_text(listing)
        result = subprocess.run(
            [sys.executable, str(CHECK), str(registry_file), str(listing_file)],
            capture_output=True, text=True,
        )
        return result.returncode, result.stdout + result.stderr


REAL_REGISTRY = Path(__file__).resolve().parent.parent / "required-tests.txt"

SRC = Path(__file__).resolve().parent.parent.parent / "src"
DECISION_NAMED = re.compile(r"ADR-0026 decisions? ((?:\d+(?:,? and |, )?)+)")
FUNCTION = re.compile(r"\s*(?:pub(?:\([a-z]+\))? )?(?:async )?fn (\w+)")


def tests_naming_decision_2_or_3():
    """Return the full path of the first `#[test]` fn after each comment in src that names ADR-0026 decision 2 or 3."""
    found = set()
    for file in sorted(SRC.rglob("tests.rs")):
        parts = file.relative_to(SRC).with_suffix("").parts
        lines = file.read_text().splitlines()
        for number, line in enumerate(lines):
            comment = line.strip().startswith("//")
            named = DECISION_NAMED.search(line) if comment else None
            if not named or not {"2", "3"} & set(re.findall(r"\d+", named.group(1))):
                continue
            test_at = next((i for i in range(number + 1, len(lines)) if lines[i].strip() == "#[test]"), None)
            if test_at is None:
                continue
            for later in lines[test_at + 1:]:
                match = FUNCTION.match(later)
                if match:
                    found.add("::".join(parts) + "::" + match.group(1))
                    break
    return found


def real_registry_missing():
    """Return the tests naming decision 2 or 3 in src that the real registry file does not list."""
    listed = {
        line.split("|")[0].strip()
        for line in REAL_REGISTRY.read_text().splitlines()
        if line.strip() and not line.startswith("#")
    }
    expected = tests_naming_decision_2_or_3()
    return sorted(expected - listed) if expected else ["(no test in src names decision 2 or 3)"]


def main():
    failures = 0
    for name, registry, listing, expected, text in CASES:
        code, output = run_case(registry, listing)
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
    missing = real_registry_missing()
    ok = not missing
    print(f"{'ok' if ok else 'FAIL':4} the real registry lists every test in src that names decision 2 or 3")
    if not ok:
        failures += 1
        print("not listed: " + ", ".join(missing))
    total = len(CASES) + 2
    print(f"{total - failures} of {total} cases passed.")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
