---
name: money-correctness
description: "Bagang's money and journal rules. Use before writing or reviewing code that touches an amount, cents, the sign of an amount, parsing amounts from bank or file text, totals or the overview, the counted set, the change journal, undo, or bank facts. Money is a test-first area."
---

# Money correctness

## Overview

The rules that keep every amount and total exact and every change recorded, each quoted from the record that sets it. The record wins over this file: when a rule here looks wrong, read the cited decision and follow it. Load `rust-standards` as well for the general Rust rules.

## When to Use

- Before writing or changing code that holds, parses, maps, adds, or shows an amount.
- Before writing a total, the overview, the work queue, or anything that decides which transactions count.
- Before writing code that changes data, because every change is journaled, or that touches undo or bank facts.
- When reviewing a pull request that does any of these.

## Process

1. Money, and the journal and undo, are written test first: "These areas are written test first: money; the journal and undo; keys and authorization; upgrades; backup and restore; import and duplicate matching; secrets." "Any other change that is sensitive for security, can lose data, or is hard to reverse is also written test first" ([ADR-0026](../../../docs/decisions/0026-test-strategy-and-engineering-standards.md) decision 13) Write the tests below before the code.
2. Find the rules below that the change touches, and read the cited decision when one is unclear.
3. Write the code against them. Patterns that compile under this repository's lints are in [examples.md](examples.md).
4. Before committing, and when reviewing, walk [checklist.md](checklist.md).

### Amounts

- "An amount is an `i64` count of cents. Positive means money left the account. Negative means money entered it." ([ADR-0023](../../../docs/decisions/0023-data-model-and-money-rules.md) decision 22)
- "Each source is mapped to that rule at the edge, and the mapping is written down per source" (ADR-0023 decision 23). The table of sources is in that decision; read it before writing a mapping.
- "An amount is parsed from its decimal text, exactly. It never passes through a floating-point number. An amount with more than two decimal places is refused." (ADR-0023 decision 24)
- "A transaction that is not in US dollars is not stored." (ADR-0023 decision 25)
- "One type holds cents and offers only checked arithmetic. An overflow is an error, never a wrapped value." (ADR-0023 decision 26) "Money goes through the one cents type." (ADR-0026 decision 16)
- "Amounts are integer columns that hold an `i64` count of cents. No column holds money as a floating-point number." (ADR-0023 decision 21)

### The counted set

- "One predicate defines what is counted, and every total uses it: posted, not marked as a duplicate, and with at least one live link to a source (decision 5)." "It is written once in the engine." (ADR-0023 decision 29)
- "A link is live when its source has not removed the transaction and its source is not an excluded import." (ADR-0023 decision 5)
- "The overview's pending line is the one exception: it totals and counts the pending transactions that are not marked as a duplicate and have at least one live link" ([ADR-0025](../../../docs/decisions/0025-operation-contract.md) decision 4)
- "The work queue lists a transaction when it has no category, is not marked as a duplicate, and has at least one live link, whether it is pending or posted." (ADR-0023 decision 29) It is the other filter that does not use the counted predicate.

### The journal

- "The journal entry and the change it describes are written in the same database transaction." ([ADR-0003](../../../docs/decisions/0003-change-journal-and-undo.md) decision 1)
- "Nothing is erased. Journal entries are never updated or deleted. A correction or an undo is a new entry that refers to the earlier one." (ADR-0003 decision 2)
- "Bank facts are frozen. Data received from a bank, such as amount, date, and description, cannot be changed by any client." "Only the bank data provider changes bank facts." (ADR-0003 decision 3)
- "Every change belongs to a batch." "Batches and journal entries are ordered by an identifier that only grows, not by the clock, which can be set back." (ADR-0003 decision 4)
- "No table uses `ON DELETE CASCADE`. Nothing that the journal refers to disappears as a side effect." (ADR-0023 decision 16)
- "With the flag, the change runs inside a transaction that is rolled back." "Nothing is saved, no journal entry is written" (ADR-0025 decision 14)
- Undo follows ADR-0003 decisions 5 and 8 and ADR-0025 decisions 17 to 22. Read them in full before writing undo.

### Required tests

[ADR-0026](../../../docs/decisions/0026-test-strategy-and-engineering-standards.md) decisions 1 to 12 are the binding list of required tests: a change adds the ones for every area it touches. The ones that code under this skill falls under, in the record's words:

- "Duplicate matching. A property test applies syncs, imports, removals by the provider, and exclusions of an import from several sources in every order. A transaction that a live source reports is counted exactly once, and two real purchases of the same amount stay two" (ADR-0026 decision 1)
- "Amount parsing. A property test checks that decimal text becomes the exact count of cents with no floating point, and that an amount with more than two decimal places is refused" (ADR-0026 decision 4)
- "Journal. A property test checks that every change has its journal entry, written in the same transaction as the change." (ADR-0026 decision 3)
- "Undo. A property test applies a batch and then undoes it, and the state equals the state before the batch" (ADR-0026 decision 2)
- "Repeated writes. A test calls each write twice. The second call changes nothing more and answers as its repeat rule says" (ADR-0026 decision 10)
- "A wrong mapping for one source flips every amount from it, so each mapping is covered by tests" (ADR-0023, Consequences)

## Common Rationalizations

| Thought | Answer |
|---|---|
| "`f64` is fine, it is only for display." | ADR-0023 decision 24: an amount never passes through a floating-point number, not even for display. The `float_arithmetic` lint catches float arithmetic only: parsing text into an `f64`, rounding it with `.round()`, and formatting it pass the lints, so only reading the code finds them. |
| "Round the third decimal place." | ADR-0023 decision 24: more than two decimal places is refused. |
| "`saturating_add` is safe enough." | ADR-0023 decision 26: an overflow is an error, never a wrapped value. A clamped total is wrong with no error. |
| "This report needs a slightly different filter." | ADR-0023 decision 29: one predicate, written once, used by every total. |
| "Flip the sign where the total is shown." | ADR-0023 decision 23: each source is mapped at the edge. |
| "Write the journal entry after the commit." | ADR-0003 decision 1: the same database transaction. |
| "Fix the wrong entry in place." | ADR-0003 decision 2: a correction is a new entry. |
| "The bank's description is wrong; correct it." | ADR-0003 decision 3: bank facts are frozen. |

## Red Flags

- `f32`, `f64`, `parse::<f64>`, `as f64`, `.round()`, or a decimal-number crate near an amount.
- An amount typed as `i32` or `u64`, or `+`, `-`, `wrapping_`, or `saturating_` on a bare `i64` amount.
- A sign change on an amount before it is stored, anywhere but the mapping of its source.
- A total, or a filter of the counted set, that restates posted, duplicate, or live-link conditions instead of using the one predicate. The pending line and the work queue follow their own rules quoted above.
- `UPDATE`, `DELETE`, `INSERT OR REPLACE`, or `REPLACE INTO` on journal entries (the last two delete the existing row), `DELETE FROM` on any table the journal refers to, or `ON DELETE CASCADE`.
- A change to an existing bank fact of ADR-0023 decision 4 by anything but the provider: "the account, the amount, the posted date, Plaid's authorized date when present, and the description as received".
- A `commit()` before the journal entry is written, or a journal write on a second connection.
- A change with no batch, or ordering by time instead of the identifier.

## Verification

- The tests that ADR-0026 decisions 1 to 12 require for every area the change touches, including those quoted under Required tests, exist and pass with `cargo test --locked <filter>`. "Its tests are written before its code and are in the pull request before the review runs and, for a milestone ticket, when the owner tries the change." ([ADR-0026](../../../docs/decisions/0026-test-strategy-and-engineering-standards.md) decision 26)
- The light gate of `CLAUDE.md` passes: `cargo fmt --check`, `cargo clippy --all-targets --locked -- -D warnings`.
- Every question in [checklist.md](checklist.md) is answered by reading the changed code. Its searches only point at code to read: an empty result proves nothing.
