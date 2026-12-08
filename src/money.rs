//! Money: the one cents type and exact parsing of an amount from its decimal text (ADR-0023 decisions 22 to 26).

use std::str::FromStr;

/// An amount: an `i64` count of cents. Positive means money left the account; negative means money entered it.
///
/// It offers only checked arithmetic and implements no arithmetic operator, so `+` on two amounts does not compile.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Cents(i64);

/// A result that does not fit in an `i64` count of cents.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
#[error("the amount is outside the range the engine can hold")]
pub(crate) struct Overflow;

/// Why decimal text is not an amount. A message never repeats the text, which can be bank text.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub(crate) enum ParseAmountError {
    #[error("the amount is empty")]
    Empty,
    #[error("the amount is not a plain decimal number")]
    Malformed,
    #[error("the amount has more than two decimal places")]
    TooManyDecimals,
    #[error("the amount is outside the range the engine can hold")]
    OutOfRange,
}

impl Cents {
    #[cfg_attr(not(test), expect(dead_code, reason = "called from #32"))]
    pub(crate) const ZERO: Self = Self(0);

    #[cfg_attr(not(test), expect(dead_code, reason = "called from #32"))]
    pub(crate) const fn new(count: i64) -> Self {
        Self(count)
    }

    #[cfg_attr(not(test), expect(dead_code, reason = "called from #32"))]
    pub(crate) const fn count(self) -> i64 {
        self.0
    }

    #[cfg_attr(not(test), expect(dead_code, reason = "called from #19"))]
    pub(crate) fn checked_add(self, other: Self) -> Result<Self, Overflow> {
        todo!("{other:?}")
    }

    #[cfg_attr(not(test), expect(dead_code, reason = "called from #19"))]
    pub(crate) fn checked_sub(self, other: Self) -> Result<Self, Overflow> {
        todo!("{other:?}")
    }

    #[cfg_attr(not(test), expect(dead_code, reason = "called from #37"))]
    pub(crate) fn checked_neg(self) -> Result<Self, Overflow> {
        todo!()
    }
}

impl FromStr for Cents {
    type Err = ParseAmountError;

    /// Parses decimal text such as `12.34`, `-0.5`, or `12` into cents, exactly and with no floating point.
    ///
    /// Accepts an optional leading `-`, one or more ASCII digits, and an optional `.` followed by one or two ASCII digits. Everything else is refused, and more than two decimal places is refused as such.
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        todo!("{text}")
    }
}

#[cfg(test)]
mod tests;
