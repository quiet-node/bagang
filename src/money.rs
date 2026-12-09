//! Money: the one cents type and exact parsing of an amount from its decimal text (ADR-0023 decisions 22 to 26).

use std::str::FromStr;

/// An amount: an `i64` count of cents. Positive means money left the account; negative means money entered it.
///
/// It offers only checked arithmetic and implements no arithmetic operator, so `+` on two amounts does not compile.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    serde::Serialize,
    serde::Deserialize,
    rmcp::schemars::JsonSchema,
)]
#[schemars(crate = "rmcp::schemars")]
#[serde(transparent)]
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
    #[cfg_attr(not(test), expect(dead_code, reason = "called from #19"))]
    pub(crate) const ZERO: Self = Self(0);

    pub(crate) const fn new(count: i64) -> Self {
        Self(count)
    }

    pub(crate) const fn count(self) -> i64 {
        self.0
    }

    #[cfg_attr(not(test), expect(dead_code, reason = "called from #19"))]
    pub(crate) fn checked_add(self, other: Self) -> Result<Self, Overflow> {
        self.0.checked_add(other.0).map(Self).ok_or(Overflow)
    }

    #[cfg_attr(not(test), expect(dead_code, reason = "called from #19"))]
    pub(crate) fn checked_sub(self, other: Self) -> Result<Self, Overflow> {
        self.0.checked_sub(other.0).map(Self).ok_or(Overflow)
    }

    #[cfg_attr(not(test), expect(dead_code, reason = "called from #37"))]
    pub(crate) fn checked_neg(self) -> Result<Self, Overflow> {
        self.0.checked_neg().map(Self).ok_or(Overflow)
    }
}

impl FromStr for Cents {
    type Err = ParseAmountError;

    /// Parses decimal text such as `12.34`, `-0.5`, or `12` into cents, exactly and with no floating point.
    ///
    /// Accepts an optional leading `-`, one or more ASCII digits, and an optional `.` followed by one or two ASCII digits. Everything else is refused, and more than two decimal places is refused as such.
    fn from_str(text: &str) -> Result<Self, Self::Err> {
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
            None => (unsigned, ""),
        };
        let is_digits = |part: &str| part.bytes().all(|byte| byte.is_ascii_digit());
        if whole.is_empty() || !is_digits(whole) || !is_digits(fraction) {
            return Err(ParseAmountError::Malformed);
        }
        let padding = 2_usize
            .checked_sub(fraction.len())
            .ok_or(ParseAmountError::TooManyDecimals)?;
        // Each digit is added with the amount's own sign, so the whole range of `i64` is reachable, `i64::MIN` included.
        whole
            .bytes()
            .chain(fraction.bytes())
            .chain(std::iter::repeat_n(b'0', padding))
            .try_fold(0_i64, |count, byte| {
                let digit = i64::from(byte - b'0');
                let shifted = count.checked_mul(10)?;
                if negative {
                    shifted.checked_sub(digit)
                } else {
                    shifted.checked_add(digit)
                }
            })
            .map(Self)
            .ok_or(ParseAmountError::OutOfRange)
    }
}

#[cfg(test)]
mod tests;
