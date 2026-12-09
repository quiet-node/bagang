//! Reading a CSV bank file by the layout its import command states (ADR-0024 decisions 5 to 7, 11, and 17).
//!
//! The file is untrusted bytes. Every input gives rows or a refusal, and none ends the process. The engine never guesses the layout: the command states the currency, the columns, the date format, and the sign.

use crate::bank_text::BankText;
use crate::money::{Cents, ParseAmountError};
use jiff::civil::Date;

/// The layout an import command states. Every field is required, so a command that leaves one out is refused before any row is read (ADR-0024 decision 5).
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Layout {
    /// The currency of every row of the file. Only `USD` is accepted.
    pub(crate) currency: String,
    /// The header name of the column that holds the posted date.
    pub(crate) date_column: String,
    pub(crate) date_format: DateFormat,
    /// The header name of the column that holds the description.
    pub(crate) description_column: String,
    pub(crate) amount: AmountColumns,
}

/// The date formats a CSV import accepts (ADR-0024 decision 17). The year always has four digits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
pub(crate) enum DateFormat {
    /// `2026-12-09`: two-digit month and day.
    #[serde(rename = "YYYY-MM-DD")]
    YearMonthDay,
    /// `12/09/2026` or `12/9/2026`: month and day of one or two digits.
    #[serde(rename = "MM/DD/YYYY")]
    MonthDayYear,
    /// `09/12/2026` or `9/12/2026`: day and month of one or two digits.
    #[serde(rename = "DD/MM/YYYY")]
    DayMonthYear,
}

/// Where the amount is: one column with its sign rule, or a debit column and a credit column.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum AmountColumns {
    /// One column, read by its sign rule.
    Signed { column: String, sign: SignRule },
    /// A debit is stored as positive and a credit as negative. A row has an amount in exactly one of them.
    DebitCredit { debit: String, credit: String },
}

/// What a positive number in a single amount column means.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SignRule {
    /// Positive means money left the account, the engine's own rule: the amount is stored as read.
    PositiveLeft,
    /// Positive means money entered the account: the sign is reversed.
    PositiveEntered,
}

/// One row of the file, mapped to the money rules of ADR-0023.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Row {
    /// The posted date.
    pub(crate) date: Date,
    /// The description exactly as received.
    pub(crate) description: BankText,
    /// Positive means money left the account.
    pub(crate) amount: Cents,
}

/// Why a file is refused. A message never repeats text from the file.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub(crate) enum CsvError {
    /// The stated currency is not `USD` (ADR-0024 decision 5).
    #[error("the stated currency is not USD")]
    CurrencyNotUsd,
    /// One or more rows cannot be read, so the whole file is refused (ADR-0024 decision 6). The rows are in file order.
    #[error("{} rows of the file cannot be read", .0.len())]
    UnreadableRows(Vec<Unreadable>),
}

/// A row that cannot be read: its number and the first problem found in it.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Unreadable {
    /// The line of the file on which the row starts, counted from 1; the header is line 1.
    pub(crate) row: u64,
    pub(crate) problem: Problem,
}

/// What is wrong with a row. None of these carries text from the file.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Problem {
    /// The file has no header line.
    NoHeader,
    /// The header has no column with a name the command states.
    ColumnMissing,
    /// The header has more than one column with a name the command states.
    ColumnRepeated,
    /// The row has a different number of fields from the header.
    FieldCount,
    /// The date is not a real date in the stated format.
    Date,
    /// The description is not UTF-8 text.
    DescriptionNotText,
    /// The amount is not exact decimal cents.
    Amount(ParseAmountError),
    /// Both the debit and the credit column hold an amount.
    BothAmounts,
    /// Neither the debit nor the credit column holds an amount.
    NoAmount,
    /// The debit or credit column holds a negative number.
    NegativeInColumn,
}

impl Problem {
    /// The problem in words, for the report.
    pub(crate) fn reason(&self) -> &'static str {
        match self {
            Self::NoHeader => "the file has no header line",
            Self::ColumnMissing => "the header has no column with a name the command states",
            Self::ColumnRepeated => "the header names a column the command states more than once",
            Self::FieldCount => "the row has a different number of fields from the header",
            Self::Date => "the date is not a real date in the stated format",
            Self::DescriptionNotText => "the description is not UTF-8 text",
            Self::Amount(ParseAmountError::Empty) => "the amount is empty",
            Self::Amount(ParseAmountError::Malformed) => {
                "the amount is not a plain decimal number such as 12.34 or -12.34"
            }
            Self::Amount(ParseAmountError::TooManyDecimals) => {
                "the amount has more than two decimal places"
            }
            Self::Amount(ParseAmountError::OutOfRange) => {
                "the amount is outside the range the engine can hold"
            }
            Self::BothAmounts => "both the debit and the credit column hold an amount",
            Self::NoAmount => "neither the debit nor the credit column holds an amount",
            Self::NegativeInColumn => "the debit or credit column holds a negative number",
        }
    }
}

/// Reads a CSV file by its stated layout. Either every row is read, or the file is refused.
pub(crate) fn parse(bytes: &[u8], layout: &Layout) -> Result<Vec<Row>, CsvError> {
    let _ = (bytes, layout);
    unimplemented!()
}

#[cfg(test)]
mod tests;
