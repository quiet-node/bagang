Title: test: run the exclusion of an import and its undo at full size
Branch: test/434-exclusion-at-full-size

Closes #434

## Overview

The full size scaling job runs the exclusion of an import and its undo at two sizes, so work that grows faster than the data shows in its log as a failed test. No product code changes.

## What changed

`src/storage/scaling_tests.rs` has three more tests, ignored in the default run like the others of that file:

- `excluding_an_import_scales_linearly_with_its_rows`: the exclusion, by the number of rows of the import.
- `undoing_an_exclusion_scales_linearly_with_the_rows_of_its_import`: the undo of that exclusion, by the same number.
- `undoing_an_old_exclusion_scales_linearly_with_the_journal_written_since`: the undo of an old exclusion, by the number of journal entries written since.

Each one runs a scenario that the default tests already run at a small size, and counts the steps SQLite takes. The count may grow less than 25 times when the data grows 10 times.

## Testing

The full size scaling job of this pull request runs the three tests with the others: `cargo test --locked --lib scaling_tests -- --ignored`.
