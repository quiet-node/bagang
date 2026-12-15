---
name: rust-standards
description: "Bagang's Rust rules. Use before writing, changing, or reviewing Rust code or Cargo.toml here: modules and pub(crate), storage and ops, error codes, unwrap and expect, unsafe, SQL parameters, panics, secrets, BankText, dead code, where tests go."
---

# Rust standards

## Overview

The rules that bind Rust code in this repository, each quoted from the record or ticket that sets it. The record wins over this file: when a rule here looks wrong, read the cited decision and follow it. Amounts, totals, and the journal also need the `money-correctness` skill.

## When to Use

- Before writing or changing a `.rs` file, `Cargo.toml`, or a test.
- When reviewing a pull request that changes Rust code. The review itself runs as [ADR-0027](../../../docs/decisions/0027-pull-request-review.md) sets out, with the review skill of issue #48.
- Together with `money-correctness` when the code touches an amount, a total, the journal, or bank facts.

## Process

1. Find the rules below that the change touches, and read the cited decision when one is unclear.
2. Write the code against them. Patterns that compile under this repository's lints are in [examples.md](examples.md).
3. Before committing, and when reviewing, walk [checklist.md](checklist.md).
4. Run the commands under Verification.

### Layout and visibility

- "The engine is one package with modules." "Items are visible outside their module only where another module needs them, with `pub(crate)`." ([ADR-0020](../../../docs/decisions/0020-code-layout-and-rust-tools.md) decision 1)
- "The storage boundary is the `storage` module and the only user of rusqlite; each [ADR-0025](../../../docs/decisions/0025-operation-contract.md) operation is a function in the `ops` module; the HTTP, MCP, owner-socket and command-line adapters call `ops` and nothing depends on them." (ADR-0020 decision 1)
- "Each operation is one function in the engine, and the authorization check lives inside it." (ADR-0025 decision 5) "Each one reads the request, calls the function, and writes its answer. Neither holds a rule of its own." (ADR-0025 decision 6)
- "`src/main.rs` only parses input and calls into `src/lib.rs`." (issue #7)
- "`main` reads the environment and `settings.json` once and passes one settings value down; library code never reads an environment variable." ([ADR-0017](../../../docs/decisions/0017-data-folder-backups-and-upgrades.md) decision 16)
- "Only `main` at startup, the adapters, and the scheduler read the clock; they pass the current time into engine functions." ([ADR-0023](../../../docs/decisions/0023-data-model-and-money-rules.md) decision 30)
- "Code merged before its first caller carries `#[expect(dead_code, reason = "called from #N")]`, never `pub` or `#[allow]`, so the expectation fails once the caller lands." (issue #7) When a unit test already calls the item, the plain attribute fails the test build; examples.md shows which form to use when.
- "A package that no record names is added only when the pull request says why the standard library or a named package cannot do the job; its default features are off, and its version requirement is a caret requirement." (ADR-0020 decision 4)

### Unsafe, lints, and panics

- "Unsafe code is forbidden in the engine's own source, with `unsafe_code = "forbid"` in the package's lint settings." (ADR-0020 decision 6)
- "No `unwrap` or `expect` outside tests. A lint refuses them." ([ADR-0026](../../../docs/decisions/0026-test-strategy-and-engineering-standards.md) decision 15)
- "An `allow` attribute and an ignored test each need a written reason. Built-in lints enforce it." (ADR-0026 decision 20)
- "A panic ends the process with a non-zero code, and the service manager restarts it. A server never runs on after a panic." (ADR-0026 decision 17)
- "A pull request that changes a harness path changes nothing else." ([ADR-0021](../../../docs/decisions/0021-gates-and-harness-build-order.md) decision 15) That decision lists the harness paths, among them the lint and profile settings in `Cargo.toml`, `deny.toml`, and `.cargo/`; read the list there before changing any file outside `src/` and `tests/`. The one exception is `.github/required-tests.txt`, which may change with product code.

### Errors

- "Every error carries a stable code that the response envelope returns." (ADR-0026 decision 18)
- "All codes come from one `code()` match in `ops`, and a released code is never renamed. Codes are lower snake_case strings, and one test asserts the full sorted list of codes so a rename or removal shows in the diff." (ADR-0025 decision 8)
- "An unexpected storage, IO or Plaid failure answers with code `internal` and no source text, and the source is logged" (ADR-0025 decision 8)
- "thiserror for the engine's own error types and anyhow at the top level of the program." ([ADR-0014](../../../docs/decisions/0014-standard-building-blocks.md) decision 7)
- "An error, a message, or a hint never contains bank text and names a transaction by its identifier." (ADR-0025 decision 9)

### SQL and the database

- "SQL uses bound parameters only. A value is never written into the text of a statement." (ADR-0026 decision 14)
- "Every SQL statement is checked by a test against the real schema." ([ADR-0011](../../../docs/decisions/0011-database-access.md) decision 8)
- "Database work runs on its own threads. It never runs on the threads that serve requests." (ADR-0011 decision 2)
- "Each change is one transaction on the write connection. It takes the write lock when it begins and runs to completion whether or not the caller is still connected." (ADR-0011 decision 4) With rusqlite 0.43, `transaction()` uses the connection's default behavior, which is deferred and takes the lock only at the first write, unless `set_transaction_behavior(TransactionBehavior::Immediate)` changed it. So a change begins immediate: it opens with `transaction_with_behavior(TransactionBehavior::Immediate)`, or with `transaction()` on a connection set to `Immediate`. A read may use a deferred transaction.

### Secrets, bank text, and logs

- "Secret values (agent keys, Plaid keys, access tokens) live in one in-project wrapper type whose `Debug` and `Display` print `[redacted]`, with no new dependency." (issue #7)
- "No operation, log entry, error message, or journal entry contains a Plaid key, a token, or an agent key." ([ADR-0007](../../../docs/decisions/0007-secret-storage.md) decision 6)
- "Bank text is one `BankText` type: its `Debug` prints "[bank text]", it has no `Display`, and it serializes the cleaned 200-character copy, in agent responses only. Storage and the journal write the full text through the `storage` module, never through that serializer" ([ADR-0008](../../../docs/decisions/0008-untrusted-bank-text.md) decision 6)
- "No log line holds a key, a token, bank text, or a category name written by an agent; a transaction is named by its identifier. The fields of a log line are named `agent`, `op`, `count`, and `reason`." ([ADR-0003](../../../docs/decisions/0003-change-journal-and-undo.md) decision 7)

### Tests

- "Unit tests sit in a sibling `tests.rs` declared as `#[cfg(test)] mod tests;`. Integration tests sit in `tests/`. No coverage exclusions are added." (issue #7)
- "a test that runs the built `bagang` program (exit codes, owner socket) goes in `tests/` using `env!("CARGO_BIN_EXE_bagang")`, so no module is widened to `pub` for a test." (ADR-0020 decision 1)
- "A test passes a temporary folder directly, or sets the variable on a child process with `Command::env`, never `std::env::set_var`. A test writes port 0 to `settings.json`" (ADR-0017 decision 18)
- "These areas are written test first: money; the journal and undo; keys and authorization; upgrades; backup and restore; import and duplicate matching; secrets." "Any other change that is sensitive for security, can lose data, or is hard to reverse is also written test first" (ADR-0026 decision 13)

## Common Rationalizations

| Thought | Answer |
|---|---|
| "This `unwrap` cannot fail." | The lint refuses it outside tests (ADR-0026 decision 15). Return the error. |
| "I'll make it `pub` so the test can reach it." | ADR-0020 decision 1: no module is widened to `pub` for a test. |
| "`#[allow(dead_code)]` until the caller lands." | Issue #7: `expect`, so it fails once the caller lands. |
| "The id is an integer, so formatting it into the SQL is safe." | ADR-0026 decision 14: bound parameters only. |
| "Catch the panic so the server stays up." | ADR-0026 decision 17. A panic on the writer thread would leave a server that answers and cannot save. |
| "`#[derive(Debug)]` on the struct that holds the token is harmless." | The token goes in the wrapper type that prints `[redacted]` (issue #7). |
| "One small crate saves code." | ADR-0020 decision 4: the pull request says why the standard library or a named package cannot do it. |
| "Exclude this file from coverage." | Issue #7: no coverage exclusions are added. |

## Red Flags

- `unsafe`, or `.unwrap()` or `.expect(` outside test code.
- `#[allow(` with no `reason`, `#[allow(dead_code`, or `pub` where `pub(crate)` serves.
- `rusqlite` named outside the `storage` module, or SQL text built with `format!`, `concat!`, `push_str`, or `+`.
- A change whose transaction begins deferred: `transaction()` on a connection whose default behavior is still deferred, or `TransactionBehavior::Deferred`. A read may use one.
- `catch_unwind`, or `panic = "unwind"` in a profile.
- `std::env::var` outside `main`, or `std::env::set_var` in a test.
- A key or token held as a plain `String`, or bank text held outside `BankText`.
- An error message, hint, or log line built from bank text, a key, or a token.
- An inline `mod tests { ... }` block in new code, `#[coverage(off)]`, or a coverage ignore pattern.
- A change to a harness path of ADR-0021 decision 15 in a pull request that changes any other path.

## Verification

- The tests that ADR-0026 decisions 1 to 12 require for every area the change touches exist and pass with `cargo test --locked <filter>` ([ADR-0026](../../../docs/decisions/0026-test-strategy-and-engineering-standards.md) decision 25, item 3). Money areas follow the money-correctness skill as well.
- Light gate while implementing ([CLAUDE.md](../../../CLAUDE.md), Commands): `cargo fmt --check`, `cargo clippy --all-targets --locked -- -D warnings`, and `cargo test --locked <filter>` scoped to the new code.
- Full gate while hardening: the `run:` commands of every job of `.github/workflows/ci.yml` except `required`, with the tool versions that `ci.yml` pins, exactly as written there.
- Every question in [checklist.md](checklist.md) is answered by reading the changed code. Its searches only point at code to read: an empty result proves nothing.
