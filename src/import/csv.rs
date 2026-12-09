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
    #[error("rows of the file cannot be read: {}", .0.len())]
    UnreadableRows(Vec<Unreadable>),
}

/// A row that cannot be read: its number and the first problem found in it.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Unreadable {
    /// The line of the file on which the row starts, counted from 1. A header problem names the header's line, or line 1 when there is no header.
    pub(crate) row: u64,
    pub(crate) problem: Problem,
}

/// What is wrong with a row. None of these carries text from the file.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Problem {
    /// The file has no header line.
    NoHeader,
    /// The reader could not split the row into fields.
    NotCsv,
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
            Self::NotCsv => "the row cannot be split into fields",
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
///
/// The currency is checked first. The first line that is not blank is the header, and each stated column is found by its exact name there. Every other line that is not blank is a row with as many fields as the header. Fields follow RFC 4180 quoting, and a UTF-8 byte order mark before the header is skipped.
pub(crate) fn parse(bytes: &[u8], layout: &Layout) -> Result<Vec<Row>, CsvError> {
    if layout.currency != "USD" {
        return Err(CsvError::CurrencyNotUsd);
    }
    let refuse = |row, problem| CsvError::UnreadableRows(vec![Unreadable { row, problem }]);
    let mut reader = ::csv::ReaderBuilder::new()
        .has_headers(false)
        .flexible(true)
        .from_reader(bytes);
    let mut lines = Lines::new(bytes);
    let mut header = ::csv::ByteRecord::new();
    if !matches!(reader.read_byte_record(&mut header), Ok(true)) {
        return Err(refuse(1, Problem::NoHeader));
    }
    let columns = Columns::find(&header, layout)
        .map_err(|problem| refuse(lines.start_of(&header), problem))?;

    let mut rows = Vec::new();
    let mut unreadable = Vec::new();
    let mut record = ::csv::ByteRecord::new();
    loop {
        let more = reader.read_byte_record(&mut record);
        let row = lines.start_of(&record);
        match more {
            Ok(false) => break,
            Ok(true) => match columns.read(&record, header.len(), layout.date_format) {
                Ok(read) => rows.push(read),
                Err(problem) => unreadable.push(Unreadable { row, problem }),
            },
            // A reader over bytes in memory, with records of any length allowed, reports no error; a refusal keeps it from ending the file early.
            Err(_) => {
                unreadable.push(Unreadable {
                    row,
                    problem: Problem::NotCsv,
                });
                break;
            }
        }
    }
    if unreadable.is_empty() {
        Ok(rows)
    } else {
        Err(CsvError::UnreadableRows(unreadable))
    }
}

/// The positions of the stated columns in the header.
struct Columns {
    date: usize,
    description: usize,
    amount: AmountAt,
}

enum AmountAt {
    Signed(usize, SignRule),
    DebitCredit { debit: usize, credit: usize },
}

impl Columns {
    fn find(header: &::csv::ByteRecord, layout: &Layout) -> Result<Self, Problem> {
        let at = |name: &str| {
            let mut found = header
                .iter()
                .enumerate()
                .filter(|(_, field)| *field == name.as_bytes())
                .map(|(index, _)| index);
            match (found.next(), found.next()) {
                (Some(index), None) => Ok(index),
                (None, _) => Err(Problem::ColumnMissing),
                (Some(_), Some(_)) => Err(Problem::ColumnRepeated),
            }
        };
        Ok(Self {
            date: at(&layout.date_column)?,
            description: at(&layout.description_column)?,
            amount: match &layout.amount {
                AmountColumns::Signed { column, sign } => AmountAt::Signed(at(column)?, *sign),
                AmountColumns::DebitCredit { debit, credit } => AmountAt::DebitCredit {
                    debit: at(debit)?,
                    credit: at(credit)?,
                },
            },
        })
    }

    /// Reads one row, or names the first problem in it: its width, then the date, the description, and the amount.
    fn read(
        &self,
        record: &::csv::ByteRecord,
        width: usize,
        format: DateFormat,
    ) -> Result<Row, Problem> {
        if record.len() != width {
            return Err(Problem::FieldCount);
        }
        let field = |index| record.get(index).unwrap_or_default();
        let date = read_date(field(self.date), format).ok_or(Problem::Date)?;
        let description = String::from_utf8(field(self.description).to_vec())
            .map(BankText::new)
            .map_err(|_| Problem::DescriptionNotText)?;
        let amount = match self.amount {
            AmountAt::Signed(index, SignRule::PositiveLeft) => read_cents(field(index))?,
            AmountAt::Signed(index, SignRule::PositiveEntered) => {
                reversed(read_cents(field(index))?)?
            }
            AmountAt::DebitCredit { debit, credit } => match (field(debit), field(credit)) {
                ([], []) => return Err(Problem::NoAmount),
                (debit, []) => unsigned(debit)?,
                ([], credit) => reversed(unsigned(credit)?)?,
                _ => return Err(Problem::BothAmounts),
            },
        };
        Ok(Row {
            date,
            description,
            amount,
        })
    }
}

/// Parses an amount exactly into cents (ADR-0023 decision 24).
fn read_cents(field: &[u8]) -> Result<Cents, Problem> {
    std::str::from_utf8(field)
        .map_err(|_| Problem::Amount(ParseAmountError::Malformed))?
        .parse()
        .map_err(Problem::Amount)
}

/// Parses the amount of a debit or credit column, which states the direction, so a minus sign makes the row unreadable (ADR-0024 decision 5).
fn unsigned(field: &[u8]) -> Result<Cents, Problem> {
    if field.starts_with(b"-") {
        return Err(Problem::NegativeInColumn);
    }
    read_cents(field)
}

fn reversed(amount: Cents) -> Result<Cents, Problem> {
    amount
        .checked_neg()
        .map_err(|_| Problem::Amount(ParseAmountError::OutOfRange))
}

/// Parses a date in the stated format: digits only, a four-digit year, and a date that exists.
fn read_date(field: &[u8], format: DateFormat) -> Option<Date> {
    let text = std::str::from_utf8(field).ok()?;
    let (year, month, day) = match format {
        DateFormat::YearMonthDay => {
            let [year, month, day] = split_three(text, '-')?;
            (
                number(year, 4, 4)?,
                number(month, 2, 2)?,
                number(day, 2, 2)?,
            )
        }
        DateFormat::MonthDayYear => {
            let [month, day, year] = split_three(text, '/')?;
            (
                number(year, 4, 4)?,
                number(month, 1, 2)?,
                number(day, 1, 2)?,
            )
        }
        DateFormat::DayMonthYear => {
            let [day, month, year] = split_three(text, '/')?;
            (
                number(year, 4, 4)?,
                number(month, 1, 2)?,
                number(day, 1, 2)?,
            )
        }
    };
    Date::new(
        i16::try_from(year).ok()?,
        i8::try_from(month).ok()?,
        i8::try_from(day).ok()?,
    )
    .ok()
}

fn split_three(text: &str, separator: char) -> Option<[&str; 3]> {
    let mut parts = text.split(separator);
    let three = [parts.next()?, parts.next()?, parts.next()?];
    parts.next().is_none().then_some(three)
}

/// Reads `fewest` to `most` ASCII digits as a number.
fn number(text: &str, fewest: usize, most: usize) -> Option<u16> {
    let digits =
        (fewest..=most).contains(&text.len()) && text.bytes().all(|byte| byte.is_ascii_digit());
    digits.then(|| text.parse().ok()).flatten()
}

/// Counts the lines of the file up to each record, in one pass. A line ends at `\n`, `\r\n`, or a lone `\r`, as records do.
struct Lines<'a> {
    bytes: &'a [u8],
    offset: usize,
    line: u64,
}

impl<'a> Lines<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self {
            bytes,
            offset: 0,
            line: 1,
        }
    }

    /// The line on which the record starts: the reader places a record where the last one ended, before any blank lines and line ends it skipped.
    fn start_of(&mut self, record: &::csv::ByteRecord) -> u64 {
        let ended = record
            .position()
            .and_then(|position| usize::try_from(position.byte()).ok())
            .unwrap_or(self.offset);
        let mut start = ended.max(self.offset);
        while let Some(b'\r' | b'\n') = self.bytes.get(start) {
            start += 1;
        }
        while self.offset < start {
            let ends_line = match self.bytes.get(self.offset) {
                Some(b'\n') => true,
                Some(b'\r') => self.bytes.get(self.offset + 1) != Some(&b'\n'),
                _ => false,
            };
            if ends_line {
                self.line += 1;
            }
            self.offset += 1;
        }
        self.line
    }
}

#[cfg(test)]
mod tests;
