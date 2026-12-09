//! Reading a CSV bank file by the layout its import command states (ADR-0024 decisions 5 to 7, 11, and 18).
//!
//! The file is untrusted bytes. Every input gives rows or a refusal, and none ends the process. The engine never guesses the layout: the command states the currency, the columns, the date format, and the sign.

use crate::bank_text::BankText;
use crate::money::{Cents, ParseAmountError};
use jiff::civil::Date;

/// The layout an import command states. Every field is required, so a command that leaves one out is refused before any row is read (ADR-0024 decision 5).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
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

/// The date formats a CSV import accepts (ADR-0024 decision 18). The year always has four digits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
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
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum AmountColumns {
    /// One column, read by its sign rule.
    Signed { column: String, sign: SignRule },
    /// A debit is stored as positive and a credit as negative. A row has an amount in exactly one of them.
    DebitCredit { debit: String, credit: String },
}

/// What a positive number in a single amount column means.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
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
    /// A quote is where RFC 4180 allows none, or a quoted field does not close on its line.
    Quoting,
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
            Self::Quoting => {
                "a quote is where CSV allows none, or a quoted field does not close on its line"
            }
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
/// The currency is checked first. The first line that is not blank is the header, and each stated column is found by its exact name there. Every other line that is not blank is a row with as many fields as the header. A field may be quoted as RFC 4180 sets out, closing on its own line; a quote anywhere else, or a line end inside quotes, makes its row unreadable. A UTF-8 byte order mark before the header is skipped.
pub(crate) fn parse(bytes: &[u8], layout: &Layout) -> Result<Vec<Row>, CsvError> {
    if layout.currency != "USD" {
        return Err(CsvError::CurrencyNotUsd);
    }
    let refuse = |row, problem| CsvError::UnreadableRows(vec![Unreadable { row, problem }]);
    let mut records = Records::new(bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes));
    let Some(header) = records.next() else {
        return Err(refuse(1, Problem::NoHeader));
    };
    let Some(names) = header.fields else {
        return Err(refuse(header.line, Problem::Quoting));
    };
    let columns = Columns::find(&names, layout).map_err(|problem| refuse(header.line, problem))?;

    let mut rows = Vec::new();
    let mut unreadable = Vec::new();
    for record in records {
        let read = match record.fields {
            Some(fields) => columns.read(&fields, names.len(), layout.date_format),
            None => Err(Problem::Quoting),
        };
        match read {
            Ok(row) => rows.push(row),
            Err(problem) => unreadable.push(Unreadable {
                row: record.line,
                problem,
            }),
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
    fn find(header: &[Vec<u8>], layout: &Layout) -> Result<Self, Problem> {
        let at = |name: &str| {
            let mut found = header
                .iter()
                .enumerate()
                .filter(|(_, field)| field.as_slice() == name.as_bytes())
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
    fn read(&self, record: &[Vec<u8>], width: usize, format: DateFormat) -> Result<Row, Problem> {
        if record.len() != width {
            return Err(Problem::FieldCount);
        }
        let field = |index: usize| record.get(index).map_or(&[][..], Vec::as_slice);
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

/// A record of the file: its line, and its fields, or `None` when its quoting is broken.
struct Record {
    line: u64,
    fields: Option<Vec<Vec<u8>>>,
}

/// Splits a file into records by RFC 4180 quoting, with commas between fields, and one record to a line. A record ends at `\n`, `\r\n`, or a lone `\r`, and blank lines are skipped. A quoted field must close on its own line: a line end inside quotes breaks the record, so no quote, stray or not, can join rows. After a broken record, reading goes on from the next line.
struct Records<'a> {
    bytes: &'a [u8],
    at: usize,
    line: u64,
}

impl<'a> Records<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self {
            bytes,
            at: 0,
            line: 1,
        }
    }

    fn peek(&self, ahead: usize) -> Option<u8> {
        self.bytes.get(self.at + ahead).copied()
    }

    /// Steps past one byte, counting a line when it ends one.
    fn step(&mut self) {
        let ends_line = match self.peek(0) {
            Some(b'\n') => true,
            Some(b'\r') => self.peek(1) != Some(b'\n'),
            _ => false,
        };
        if ends_line {
            self.line += 1;
        }
        self.at += 1;
    }

    /// Reads the fields of one record, leaving `at` after its line end; `None` leaves `at` on the byte that breaks the quoting.
    fn fields(&mut self) -> Option<Vec<Vec<u8>>> {
        let mut fields = Vec::new();
        loop {
            let mut field = Vec::new();
            if self.peek(0) == Some(b'"') {
                self.step();
                loop {
                    match (self.peek(0)?, self.peek(1)) {
                        (b'"', Some(b'"')) => {
                            field.push(b'"');
                            self.step();
                            self.step();
                        }
                        (b'"', _) => {
                            self.step();
                            break;
                        }
                        (b'\r' | b'\n', _) => return None,
                        (byte, _) => {
                            field.push(byte);
                            self.step();
                        }
                    }
                }
            } else {
                while let Some(byte) = self.peek(0) {
                    match byte {
                        b',' | b'\r' | b'\n' => break,
                        b'"' => return None,
                        _ => {
                            field.push(byte);
                            self.step();
                        }
                    }
                }
            }
            fields.push(field);
            match self.peek(0) {
                None => return Some(fields),
                Some(b',') => self.step(),
                Some(b'\r' | b'\n') => {
                    self.end_line();
                    return Some(fields);
                }
                Some(_) => return None,
            }
        }
    }

    /// Steps past one line end: `\r\n` together, or a lone `\r` or `\n`.
    fn end_line(&mut self) {
        if self.peek(0) == Some(b'\r') && self.peek(1) == Some(b'\n') {
            self.step();
        }
        self.step();
    }
}

impl Iterator for Records<'_> {
    type Item = Record;

    fn next(&mut self) -> Option<Record> {
        while let Some(b'\r' | b'\n') = self.peek(0) {
            self.end_line();
        }
        self.peek(0)?;
        let line = self.line;
        let fields = self.fields();
        if fields.is_none() {
            while let Some(byte) = self.peek(0) {
                if matches!(byte, b'\r' | b'\n') {
                    self.end_line();
                    break;
                }
                self.step();
            }
        }
        Some(Record { line, fields })
    }
}

#[cfg(test)]
mod tests;
