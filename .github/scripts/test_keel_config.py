#!/usr/bin/env python3
"""Check that Keel puts Bagang's changes in the test-first class of ADR-0026 decision 13.

Usage: KEEL_SCRIPTS=<keel checkout>/scripts test_keel_config.py

It loads `.claude/keel.toml` and plans review rounds with Keel's own `review_panel.py`, from
the Keel checkout that KEEL_SCRIPTS names, so it tests what Keel decides, not a copy of its
rules. Each case is a set of changed paths that must plan the test-first class. A last check
fails when a tracked file under `src/` is neither in `paths.test_first` nor named below as
outside every area of decision 13, so a new module is classed before it merges.

Exit codes: 0 when every case passes, 1 when one fails, 2 when the check could not run.
"""

import os
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]

# Paths that must plan the test-first class, each case on its own, with no ticket.
CASES = [
    ("#129: classify sweep, journal writer", ["src/ops/classify.rs", "src/ops/classify/tests.rs", "src/storage/rules.rs"]),
    ("Plaid transactions, import", ["src/plaid/transactions.rs"]),
    ("classify, journal writer", ["src/ops/classify.rs"]),
    ("work queue, counted set", ["src/ops/work_queue.rs"]),
    ("correct, journal writer", ["src/storage/correct.rs"]),
]

# Files under src/ outside every area of ADR-0026 decision 13, each with its reason. A path
# ending in / names a folder.
NOT_TEST_FIRST = {
    "src/lib.rs": "the module list only",
    "src/client/category_requests.rs": "prints the owner's commands; the engine authorizes them",
    "src/ops/categories_and_rules.rs": "reads only",
    "src/ops/categories_and_rules/": "reads only",
    "src/ops/history.rs": "reads the journal only",
    "src/ops/history/": "reads the journal only",
    "src/storage/history.rs": "reads the journal only",
    "src/storage/history/": "reads the journal only",
    "src/ops/sync_status.rs": "reads only",
    "src/ops/sync_status/": "reads only",
    "src/storage/sync_status.rs": "reads only",
    "src/storage/sync_status/": "reads only",
}


def keel():
    """Import Keel's config loader and review planner from KEEL_SCRIPTS."""
    scripts = os.environ.get("KEEL_SCRIPTS")
    if not scripts:
        raise RuntimeError("KEEL_SCRIPTS is not set")
    sys.path.insert(0, scripts)
    import keel_config
    import review_panel

    return keel_config, review_panel


def classes(review_panel, config, paths):
    """Return the classes Keel plans for paths, with no ticket and a harness check that printed nothing."""
    return review_panel.build_plan(config, paths, None, "no", [], 0, False)["classes"]


def unclassed(keel_config, config):
    """Return the tracked files under src/ that no test-first glob and no NOT_TEST_FIRST entry covers."""
    globs = [glob for group in config["paths"]["test_first"].values() for glob in group]
    tracked = subprocess.run(
        ["git", "-C", str(ROOT), "ls-files", "-z", "src"], check=True, capture_output=True, text=True
    ).stdout.split("\0")
    return [
        path
        for path in tracked
        if path and not keel_config.matches(path, globs) and not keel_config.matches(path, list(NOT_TEST_FIRST))
    ]


def main():
    """Run every case and print one line each; return the exit code."""
    try:
        keel_config, review_panel = keel()
    except (RuntimeError, ImportError) as err:
        print(f"::error::The Keel config check could not run: {err}", file=sys.stderr)
        return 2
    try:
        config = keel_config.load_file(ROOT / ".claude" / "keel.toml")
    except keel_config.ConfigError as err:
        print(f"::error::The Keel config check could not run: {err}", file=sys.stderr)
        return 2
    failures = 0
    for name, paths in CASES:
        found = classes(review_panel, config, paths)
        ok = "test-first" in found
        failures += not ok
        print(f"{'ok' if ok else 'FAIL':4} test-first, got {found}: {name}")
    missing = unclassed(keel_config, config)
    failures += bool(missing)
    print(f"{'ok' if not missing else 'FAIL':4} every file under src/ is classed: {missing or 'none missing'}")
    print(f"{len(CASES) + 1 - failures} of {len(CASES) + 1} cases passed.")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
