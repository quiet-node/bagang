# Money correctness examples

Each example compiles and passes its tests under this repository's `Cargo.toml` lints, `clippy.toml`, and `rust-toolchain.toml`, with `cargo clippy --all-targets -- -D warnings` and `cargo test`. Each shows a pattern, not the engine's real types: the type names, error variants, and table and column names are placeholders. The real tables are written with the storage foundation ticket ([ADR-0023](../../../docs/decisions/0023-data-model-and-money-rules.md) decision 34), and the real cents type and parsers are written test first. Rules are in [SKILL.md](SKILL.md).

## The one cents type

Checked arithmetic only: no `Add`, `Sub`, or `Neg` impl, so `+` on two amounts does not compile (ADR-0023 decision 26). A source's sign is mapped once, at the edge (ADR-0023 decision 23).

```rust
/// An amount: an `i64` count of cents. Positive means money left the account.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Cents(i64);

/// A result that does not fit in an `i64`.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Overflow;

impl Cents {
    pub(crate) const ZERO: Self = Self(0);

    pub(crate) const fn new(count: i64) -> Self {
        Self(count)
    }

    pub(crate) const fn count(self) -> i64 {
        self.0
    }

    pub(crate) fn checked_add(self, other: Self) -> Result<Self, Overflow> {
        self.0.checked_add(other.0).map(Self).ok_or(Overflow)
    }

    pub(crate) fn checked_sub(self, other: Self) -> Result<Self, Overflow> {
        self.0.checked_sub(other.0).map(Self).ok_or(Overflow)
    }

    pub(crate) fn checked_neg(self) -> Result<Self, Overflow> {
        self.0.checked_neg().map(Self).ok_or(Overflow)
    }
}

/// Totals amounts. An overflow is an error, never a wrapped value.
pub(crate) fn total(amounts: impl IntoIterator<Item = Cents>) -> Result<Cents, Overflow> {
    amounts
        .into_iter()
        .try_fold(Cents::ZERO, Cents::checked_add)
}

/// Maps an OFX amount, where positive means money entered the account, to the stored sign.
pub(crate) fn from_ofx(received: Cents) -> Result<Cents, Overflow> {
    received.checked_neg()
}

#[cfg(test)]
mod tests;
```

```rust
use super::{Cents, Overflow, from_ofx, total};

#[test]
fn total_adds_exactly() {
    let amounts = [Cents::new(1234), Cents::new(-1234), Cents::new(50000)];
    assert_eq!(total(amounts), Ok(Cents::new(50000)));
}

#[test]
fn overflow_is_an_error_not_a_wrap() {
    assert_eq!(
        Cents::new(i64::MAX).checked_add(Cents::new(1)),
        Err(Overflow)
    );
    assert_eq!(
        Cents::new(i64::MIN).checked_sub(Cents::new(1)),
        Err(Overflow)
    );
    assert_eq!(from_ofx(Cents::new(i64::MIN)), Err(Overflow));
}

#[test]
fn ofx_sign_is_reversed() {
    assert_eq!(from_ofx(Cents::new(-1234)).map(Cents::count), Ok(1234));
}
```

## Parsing an amount from decimal text

Integer steps only, never a floating-point number, and more than two decimal places refused (ADR-0023 decision 24). The record settles only those two points. This example also refuses a leading `+`, a missing whole part (`.5`), a trailing `.`, spaces, and thousands separators; the parser for each source decides its own format, in its own tests.

```rust
use crate::cents::Cents;

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ParseAmountError {
    Empty,
    Malformed,
    TooManyDecimals,
    Overflow,
}

/// Parses decimal text such as `12.34`, `-0.5`, or `12` into cents, with no floating point.
///
/// Accepts an optional leading `-`, one or more ASCII digits, and an optional `.` followed by one or two digits. Everything else is refused.
pub(crate) fn parse_cents(text: &str) -> Result<Cents, ParseAmountError> {
    if text.is_empty() {
        return Err(ParseAmountError::Empty);
    }
    let (negative, unsigned) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text),
    };
    let (whole, fraction) = match unsigned.split_once('.') {
        Some((_, "")) => return Err(ParseAmountError::Malformed),
        Some(parts) => parts,
        None => (unsigned, "0"),
    };
    if fraction.len() > 2 {
        return Err(ParseAmountError::TooManyDecimals);
    }
    let whole_cents = digits(whole)?
        .checked_mul(100)
        .ok_or(ParseAmountError::Overflow)?;
    let fraction_cents = digits(&format!("{fraction:0<2}"))?;
    let magnitude = whole_cents
        .checked_add(fraction_cents)
        .ok_or(ParseAmountError::Overflow)?;
    let count = if negative {
        magnitude.checked_neg().ok_or(ParseAmountError::Overflow)?
    } else {
        magnitude
    };
    Ok(Cents::new(count))
}

/// Reads one or more ASCII digits as an `i64`.
fn digits(text: &str) -> Result<i64, ParseAmountError> {
    if text.is_empty() {
        return Err(ParseAmountError::Malformed);
    }
    text.chars().try_fold(0_i64, |count, c| {
        let digit = c.to_digit(10).ok_or(ParseAmountError::Malformed)?;
        count
            .checked_mul(10)
            .and_then(|count| count.checked_add(i64::from(digit)))
            .ok_or(ParseAmountError::Overflow)
    })
}

#[cfg(test)]
mod tests;
```

The tests, with the two property tests of ADR-0026 decision 4, exact cents and the refusal of more than two decimal places (proptest, a dev-dependency named in [ADR-0014](../../../docs/decisions/0014-standard-building-blocks.md) decision 12):

```rust
use super::{ParseAmountError, parse_cents};
use crate::cents::Cents;
use proptest::prelude::*;

#[test]
fn parses_exact_cents() {
    for (text, count) in [
        ("12.34", 1234),
        ("-12.34", -1234),
        ("12", 1200),
        ("12.3", 1230),
        ("0.05", 5),
        ("92233720368547758.07", i64::MAX),
    ] {
        assert_eq!(parse_cents(text), Ok(Cents::new(count)), "{text}");
    }
}

#[test]
fn refuses_what_is_not_an_exact_amount() {
    assert_eq!(parse_cents(""), Err(ParseAmountError::Empty));
    assert_eq!(
        parse_cents("12.345"),
        Err(ParseAmountError::TooManyDecimals)
    );
    assert_eq!(
        parse_cents("92233720368547758.08"),
        Err(ParseAmountError::Overflow)
    );
    for text in ["-", ".5", "12.", "+12", " 12", "1,234.00", "1e3", "12.a"] {
        assert_eq!(
            parse_cents(text),
            Err(ParseAmountError::Malformed),
            "{text}"
        );
    }
}

proptest! {
    #[test]
    fn decimal_text_round_trips(count in -i64::MAX..=i64::MAX) {
        let magnitude = count.unsigned_abs();
        let sign = if count < 0 { "-" } else { "" };
        let text = format!("{sign}{}.{:02}", magnitude / 100, magnitude % 100);
        prop_assert_eq!(parse_cents(&text), Ok(Cents::new(count)));
    }

    #[test]
    fn more_than_two_decimals_is_refused(count in -i64::MAX..=i64::MAX, extra in "[0-9]{1,4}") {
        let magnitude = count.unsigned_abs();
        let sign = if count < 0 { "-" } else { "" };
        let text = format!("{sign}{}.{:02}{extra}", magnitude / 100, magnitude % 100);
        prop_assert_eq!(parse_cents(&text), Err(ParseAmountError::TooManyDecimals));
    }
}
```

## A change and its journal entry in one transaction, in `storage`

The entry is written in the same database transaction as the change, so a failed entry leaves no change (ADR-0003 decision 1). The transaction "takes the write lock when it begins" ([ADR-0011](../../../docs/decisions/0011-database-access.md) decision 4), so it opens with `TransactionBehavior::Immediate`; rusqlite's `transaction()` begins deferred, and takes the lock only at the first write, unless `set_transaction_behavior` set the connection to `Immediate`. The batch row and the ordering identifier of ADR-0003 decision 4 are left out for brevity.

```rust
use rusqlite::{Connection, TransactionBehavior, params};

/// Changes one category and writes its journal entry in the same database transaction.
pub(crate) fn set_category_journaled(
    conn: &mut Connection,
    batch_id: i64,
    transaction_id: i64,
    category_id: i64,
) -> rusqlite::Result<()> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let old: Option<i64> = tx.query_row(
        "SELECT category_id FROM transactions WHERE id = ?1",
        params![transaction_id],
        |row| row.get(0),
    )?;
    tx.execute(
        "UPDATE transactions SET category_id = ?1 WHERE id = ?2",
        params![category_id, transaction_id],
    )?;
    tx.execute(
        "INSERT INTO journal_entries (batch_id, record_id, field, old_value, new_value)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![batch_id, transaction_id, "category_id", old, category_id],
    )?;
    tx.commit()
}

#[cfg(test)]
mod tests;
```

```rust
use super::set_category_journaled;
use rusqlite::Connection;

const SCHEMA: &str = "
    CREATE TABLE transactions (id INTEGER PRIMARY KEY, category_id INTEGER) STRICT;
    CREATE TABLE journal_entries (
        batch_id INTEGER NOT NULL, record_id INTEGER NOT NULL, field TEXT NOT NULL,
        old_value INTEGER, new_value INTEGER
    ) STRICT;
    INSERT INTO transactions (id, category_id) VALUES (1, NULL);
";

#[test]
fn the_change_and_its_entry_commit_together() {
    let mut conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(SCHEMA).unwrap();
    set_category_journaled(&mut conn, 10, 1, 3).unwrap();
    let entries: i64 = conn
        .query_row(
            "SELECT count(*) FROM journal_entries WHERE batch_id = ?1",
            [10],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(entries, 1);
}

#[test]
fn a_failed_entry_leaves_no_change() {
    let mut conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(SCHEMA).unwrap();
    conn.execute_batch("DROP TABLE journal_entries").unwrap();
    assert!(set_category_journaled(&mut conn, 10, 1, 3).is_err());
    let category: Option<i64> = conn
        .query_row(
            "SELECT category_id FROM transactions WHERE id = ?1",
            [1],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(category, None);
}
```
