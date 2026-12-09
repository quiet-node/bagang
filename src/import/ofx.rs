//! Reading an OFX or QFX file into typed rows (ADR-0024 decisions 4, 7, 8, and 11).

use crate::bank_text::BankText;
use crate::money::Cents;
use jiff::civil::Date;

/// One transaction read from the file, in US dollars. Every row from a file is posted (ADR-0024 decision 8).
#[derive(Debug, PartialEq, Eq)]
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "called from #37 import command")
)]
pub(crate) struct Row {
    /// The bank's identifier, `FITID`.
    pub(crate) id: String,
    /// `DTPOSTED`, as a calendar date.
    pub(crate) posted: Date,
    /// `TRNAMT` with its sign reversed.
    pub(crate) amount: Cents,
    /// `NAME`, or `MEMO` when the transaction has no `NAME`, as received.
    pub(crate) description: BankText,
}

/// A field of a transaction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Field {
    Amount,
    Date,
    Id,
    Description,
    Currency,
}

/// Why a transaction cannot be read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Problem {
    Missing(Field),
    Repeated(Field),
    Invalid(Field),
}

/// A transaction that cannot be read, named by its place in the file and never by its content (ADR-0025 decision 9).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "called from #37 import command")
)]
pub(crate) struct Unreadable {
    /// Its 1-based place among the file's transactions, skipped ones included.
    pub(crate) number: usize,
    /// The 1-based line of its `<STMTTRN>` tag.
    pub(crate) line: usize,
    pub(crate) problem: Problem,
}

/// Everything read from one file.
#[derive(Debug, Default, PartialEq, Eq)]
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "called from #37 import command")
)]
pub(crate) struct Parsed {
    /// The transactions in US dollars that were read, in file order.
    pub(crate) rows: Vec<Row>,
    /// The transactions not in US dollars, which are not stored (ADR-0023 decision 25).
    pub(crate) skipped_not_usd: usize,
    /// The transactions that cannot be read. When there is one, the whole file is refused (ADR-0024 decision 6).
    pub(crate) unreadable: Vec<Unreadable>,
}

/// Why a whole file cannot be read. A message never repeats the file's content.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub(crate) enum Refusal {
    #[error("the file is not an OFX or QFX file")]
    NotOfx,
    #[error("the file is not well formed")]
    Malformed,
    #[error("the file holds no bank or credit card statement")]
    NoStatement,
    #[error("the file holds more than one statement")]
    SeveralStatements,
}

#[cfg_attr(
    not(test),
    expect(dead_code, reason = "called from #37 import command")
)]
pub(crate) fn parse(_bytes: &[u8]) -> Result<Parsed, Refusal> {
    Err(Refusal::NotOfx)
}

#[cfg(test)]
mod tests;
