# Rust standards examples

Each example compiles and passes its tests under this repository's `Cargo.toml` lints, `clippy.toml`, and `rust-toolchain.toml`, with `cargo clippy --all-targets -- -D warnings` and `cargo test`. Each shows a pattern, not the engine's real types: table names, variant names, and the wrapper's name are placeholders until the ticket that builds the real code sets them. Rules are in [SKILL.md](SKILL.md).

## Code before its first caller

The rule is issue #7. `cargo clippy --all-targets -- -D warnings` checks the normal build and the test build, and the form depends on whether a unit test calls the item. Replace `N` with the issue that adds the caller.

- No test calls the item yet: write `#[expect(dead_code, reason = "called from #N")]`. Moving it under `cfg_attr(not(test), ...)` here fails the test build with ``function `...` is never used``.
- A unit test calls the item: the test build uses it, so the plain form fails there with `this lint expectation is unfulfilled`. Apply the expectation outside the test build, as below.

In both forms, once a non-test caller lands, the normal build fails with `this lint expectation is unfulfilled`, and the attribute comes off.

```rust
#[cfg_attr(not(test), expect(dead_code, reason = "called from #N"))]
pub(crate) fn later() -> i64 {
    1
}

#[cfg(test)]
mod tests;
```

The sibling `tests.rs` beside it. `unwrap` is allowed here, because `clippy.toml` allows it in tests:

```rust
use super::later;

#[test]
fn later_is_one() {
    let parsed: i64 = "1".parse().unwrap();
    assert_eq!(later(), parsed);
}
```

Why never `pub`: the compiler never reports an item that the crate exports with `pub` as dead. Making the item `pub` hides it from the check, so nothing fails if its caller never lands.

## An error with a stable code

One `code()` match gives every variant its code (ADR-0025 decision 8). The `internal` variant keeps its source for the log and prints no source text.

```rust
#[derive(Debug, thiserror::Error)]
pub(crate) enum OpError {
    #[error("batch {batch_id} was already undone by batch {undone_by}")]
    AlreadyUndone { batch_id: i64, undone_by: i64 },
    #[error("internal error")]
    Internal(#[source] Box<dyn std::error::Error + Send + Sync>),
}

impl OpError {
    /// The stable code the response envelope returns. A released code is never renamed.
    pub(crate) fn code(&self) -> &'static str {
        match self {
            Self::AlreadyUndone { .. } => "already_undone",
            Self::Internal(_) => "internal",
        }
    }
}

#[cfg(test)]
mod tests;
```

```rust
use super::OpError;

#[test]
fn codes_are_stable() {
    let mut codes = [
        OpError::AlreadyUndone {
            batch_id: 7,
            undone_by: 9,
        }
        .code(),
        OpError::Internal("disk full".into()).code(),
    ];
    codes.sort_unstable();
    assert_eq!(codes, ["already_undone", "internal"]);
}

#[test]
fn internal_carries_no_source_text() {
    let error = OpError::Internal("disk full at /var/data".into());
    assert_eq!(error.to_string(), "internal error");
}
```

## The secret wrapper

The standard library only, no new dependency (issue #7). It derives nothing that could print or copy the value: no `Debug`, `Clone`, or `Serialize` derive.

```rust
use std::fmt;

/// The one wrapper for a secret value: an agent key, a Plaid key, or an access token.
pub(crate) struct Secret(String);

impl Secret {
    pub(crate) fn new(value: String) -> Self {
        Self(value)
    }

    /// Reads the value. Call it only where the value is sent or hashed, never to log or format it.
    pub(crate) fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[redacted]")
    }
}

impl fmt::Display for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[redacted]")
    }
}

#[cfg(test)]
mod tests;
```

```rust
use super::Secret;

#[test]
fn formatting_never_prints_the_value() {
    let key = Secret::new(String::from("test-value"));
    assert_eq!(format!("{key}"), "[redacted]");
    assert_eq!(format!("{key:?}"), "[redacted]");
    assert_eq!(format!("{:?}", Some(&key)), "Some([redacted])");
    assert_eq!(key.expose(), "test-value");
}
```

## SQL with bound parameters, in `storage`

Every value is a parameter (ADR-0026 decision 14), and a test runs the statement against a schema (ADR-0011 decision 8). The real test runs it against the real schema; the table here is a placeholder.

```rust
use rusqlite::{Connection, params};

/// Sets a transaction's category. Every value is a bound parameter.
pub(crate) fn set_category(
    conn: &Connection,
    transaction_id: i64,
    category_id: i64,
) -> rusqlite::Result<usize> {
    conn.execute(
        "UPDATE transactions SET category_id = ?1 WHERE id = ?2",
        params![category_id, transaction_id],
    )
}

#[cfg(test)]
mod tests;
```

```rust
use super::set_category;
use rusqlite::Connection;

#[test]
fn set_category_runs_against_the_schema() {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(
        "CREATE TABLE transactions (id INTEGER PRIMARY KEY, category_id INTEGER) STRICT;
         INSERT INTO transactions (id, category_id) VALUES (1, NULL);",
    )
    .unwrap();
    assert_eq!(set_category(&conn, 1, 3).unwrap(), 1);
}
```

Never this: `conn.execute(&format!("UPDATE transactions SET category_id = {category_id} WHERE id = {transaction_id}"), [])`.
