#!/usr/bin/env python3
"""Run required_tests.py against a table of cases, each with its own registry and test list.

Usage: test_required_tests.py

Each case writes a registry and the output of `cargo test -- --list`, runs the
check, and expects its exit code (0 passes, 1 names a missing test, 2 means the
check could not run) and the text that the output must hold.
"""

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

# Tests that carry the ADR-0026 decision 2 (undo restores the state) or decision 3 (every change has its journal entry) property.
DECISION_2_AND_3_TESTS = [
    "storage::undo::tests::a_batch_applied_and_undone_leaves_the_state_as_it_was",
    "storage::journal::tests::every_change_has_its_journal_entry",
    "storage::sync::tests::every_change_from_the_provider_has_its_journal_entry",
    "storage::rules::tests::every_category_and_rule_has_its_entry_and_a_preview_or_refusal_writes_none",
    "storage::category_requests::tests::every_change_an_approval_makes_has_its_journal_entry_and_the_grand_total_stays",
    "storage::owner_undo::tests::an_owner_batch_applied_and_undone_leaves_the_state_as_it_was",
    "storage::undo::tests::a_correction_applied_and_undone_leaves_the_state_as_it_was",
]


def real_registry_missing():
    """Return the decision 2 and 3 tests that the real registry file does not list."""
    listed = {
        line.split("|")[0].strip()
        for line in REAL_REGISTRY.read_text().splitlines()
        if line.strip() and not line.startswith("#")
    }
    return [name for name in DECISION_2_AND_3_TESTS if name not in listed]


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
    print(f"{'ok' if ok else 'FAIL':4} the real registry lists every test that names decision 2 or 3")
    if not ok:
        failures += 1
        print("not listed: " + ", ".join(missing))
    total = len(CASES) + 2
    print(f"{total - failures} of {total} cases passed.")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
