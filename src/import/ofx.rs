//! Reading an OFX or QFX file into typed rows (ADR-0024 decisions 4, 7, 8, and 11).
//!
//! A QFX file is an OFX file with extra elements, so both are read the same way. OFX 1 is SGML, where a leaf element has no end tag, and OFX 2 is XML, where it has one; both are read by one small reader written here (ADR-0024, parser choice). The reader treats every file as untrusted: it never recurses, holds at most [`MAX_DEPTH`] open elements, and answers any input with a result or a refusal.
//!
//! The rules it follows, each refusing rather than guessing:
//! - The file holds exactly one bank or credit card statement, because the import names one account. A file cut short, with an element still open at its end, is refused.
//! - `TRNAMT` is parsed exactly by [`Cents`] and its sign reversed, because in these files positive means money entered the account (ADR-0023 decision 23). An amount whose sign cannot be reversed is unreadable.
//! - `DTPOSTED` is the date as written, its first eight digits, with no time zone shift (ADR-0023 decision 27).
//! - The currency is the transaction's `CURRENCY` aggregate when it has one, and the statement's `CURDEF` otherwise. `ORIGCURRENCY` means the amount was already converted to `CURDEF`. A transaction not in US dollars is skipped and counted; one whose currency is unknown is unreadable.
//! - The description is `NAME`, or `MEMO` when there is no `NAME`, or empty. A `NAME` inside `PAYEE` is not the description. The text is held as received, apart from the markup: the whitespace at its ends and the entities `&amp;`, `&lt;`, `&gt;`, `&quot;`, and `&apos;`. Text that is not UTF-8 is unreadable, never decoded with a guessed encoding.
//! - A field given twice in one transaction makes it unreadable.
//! - `FITID` is at most 255 bytes of printable ASCII, the limit OFX sets; any other identifier is unreadable. An identifier that more than one transaction of the file carries makes each of them unreadable.
//! - A field of a transaction is read wherever it sits inside the transaction, unless it is inside one of the transaction's aggregates, such as `PAYEE`. So an empty OFX 1 leaf, which has no end tag and holds the elements after it, never hides a field, and an extension aggregate is read past. A field inside an extension counts as given twice, or as the field when the transaction has none of its own. A CDATA section refuses the file.

use crate::bank_text::BankText;
use crate::money::Cents;
use jiff::civil::Date;
use std::collections::{HashMap, HashSet};

/// One transaction read from the file, in US dollars. Every row from a file is posted (ADR-0024 decision 8).
#[derive(Debug, PartialEq, Eq)]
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
    /// Another transaction of the file has the same identifier. Some banks build it from the date and the amount, so two real purchases can share one; neither is guessed to be a copy.
    IdRepeated,
}

impl Problem {
    /// The problem in words, for the report. It names the field and never quotes the file.
    pub(crate) fn reason(self) -> &'static str {
        match self {
            Self::Missing(Field::Amount) => "the transaction has no amount (TRNAMT)",
            Self::Missing(Field::Date) => "the transaction has no posted date (DTPOSTED)",
            Self::Missing(Field::Id) => "the transaction has no identifier (FITID)",
            Self::Missing(Field::Description) => {
                "the transaction has no description (NAME or MEMO)"
            }
            Self::Missing(Field::Currency) => {
                "the transaction's currency is unknown: it has no CURRENCY and the statement no CURDEF"
            }
            Self::Repeated(Field::Amount) => "the transaction gives its amount (TRNAMT) twice",
            Self::Repeated(Field::Date) => "the transaction gives its posted date (DTPOSTED) twice",
            Self::Repeated(Field::Id) => "the transaction gives its identifier (FITID) twice",
            Self::Repeated(Field::Description) => {
                "the transaction gives its description (NAME or MEMO) twice"
            }
            Self::Repeated(Field::Currency) => {
                "the transaction gives its currency (CURRENCY) twice"
            }
            Self::Invalid(Field::Amount) => {
                "the amount (TRNAMT) is not a plain decimal number with at most two decimal places"
            }
            Self::Invalid(Field::Date) => "the posted date (DTPOSTED) is not a calendar date",
            Self::Invalid(Field::Id) => {
                "the identifier (FITID) is not at most 255 characters of printable ASCII"
            }
            Self::Invalid(Field::Description) => "the description (NAME or MEMO) is not UTF-8 text",
            Self::Invalid(Field::Currency) => "the currency is not a three-letter code",
            Self::IdRepeated => {
                "another transaction of the file has the same bank identifier (FITID)"
            }
        }
    }
}

/// A transaction that cannot be read, named by its place in the file and never by its content (ADR-0025 decision 9).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Unreadable {
    /// Its 1-based place among the file's transactions, skipped ones included.
    pub(crate) number: usize,
    /// The 1-based line of its `<STMTTRN>` tag.
    pub(crate) line: usize,
    pub(crate) problem: Problem,
}

/// Everything read from one file.
#[derive(Debug, Default, PartialEq, Eq)]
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

pub(crate) fn parse(bytes: &[u8]) -> Result<Parsed, Refusal> {
    let start = find(bytes, b"<OFX>").ok_or(Refusal::NotOfx)?;
    let (header, body) = bytes.split_at(start);
    let mut tokens = Tokens {
        rest: body,
        line: 1 + count_lines(header),
    };
    let mut reader = Reader::default();
    while let Some((token, line)) = tokens.next()? {
        match token {
            Token::Start(name) => reader.start(name, line)?,
            Token::End(name) => reader.end(name)?,
            Token::Text(text) => reader.text(text)?,
        }
    }
    reader.finish()
}

/// The most elements open at once. A real file nests about ten deep, and empty OFX 1 leaves, which stay open until their transaction closes, add at most about twenty.
const MAX_DEPTH: usize = 64;

/// Elements that hold other elements and never text of their own.
const AGGREGATES: &[&[u8]] = &[
    b"OFX",
    b"STMTRS",
    b"CCSTMTRS",
    b"BANKTRANLIST",
    b"STMTTRN",
    b"CURRENCY",
];

/// The aggregates a transaction can hold (OFX 2.2, `STMTTRN`). A `NAME` or other field inside one of them is not the transaction's own.
const TRANSACTION_AGGREGATES: &[&[u8]] = &[
    b"PAYEE",
    b"BANKACCTTO",
    b"CCACCTTO",
    b"IMAGEDATA",
    b"CURRENCY",
    b"ORIGCURRENCY",
];

fn is_statement(name: &[u8]) -> bool {
    name == b"STMTRS" || name == b"CCSTMTRS"
}

/// The first position of `needle` in `haystack`.
fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

fn count_lines(bytes: &[u8]) -> usize {
    bytes.iter().filter(|byte| **byte == b'\n').count()
}

/// A piece of the file's body.
enum Token<'a> {
    Start(&'a [u8]),
    End(&'a [u8]),
    Text(&'a [u8]),
}

/// Splits the body into tags and text, skipping comments, processing instructions, and declarations.
struct Tokens<'a> {
    rest: &'a [u8],
    /// The line the rest starts on.
    line: usize,
}

impl<'a> Tokens<'a> {
    /// The next token and the line it starts on, or `None` at the end of the body.
    fn next(&mut self) -> Result<Option<(Token<'a>, usize)>, Refusal> {
        loop {
            let line = self.line;
            let Some(after_open) = self.rest.strip_prefix(b"<") else {
                if self.rest.is_empty() {
                    return Ok(None);
                }
                let end = self
                    .rest
                    .iter()
                    .position(|byte| *byte == b'<')
                    .unwrap_or(self.rest.len());
                return Ok(Some((Token::Text(self.advance(end)), line)));
            };
            if after_open.starts_with(b"![CDATA[") {
                return Err(Refusal::Malformed);
            }
            if let Some(comment) = after_open.strip_prefix(b"!--") {
                let close = find(comment, b"-->").ok_or(Refusal::Malformed)?;
                self.advance(close + b"<!---->".len());
                continue;
            }
            let close = after_open
                .iter()
                .position(|byte| *byte == b'>')
                .ok_or(Refusal::Malformed)?;
            let tag = self.advance(close + 2);
            let inner = tag.get(1..=close).ok_or(Refusal::Malformed)?;
            if inner.starts_with(b"?") || inner.starts_with(b"!") || inner.ends_with(b"/") {
                continue;
            }
            let (is_end, name) = match inner.strip_prefix(b"/") {
                Some(name) => (true, name),
                None => (false, inner),
            };
            let name = name
                .split(u8::is_ascii_whitespace)
                .next()
                .unwrap_or_default();
            if name.is_empty() {
                return Err(Refusal::Malformed);
            }
            let token = if is_end {
                Token::End(name)
            } else {
                Token::Start(name)
            };
            return Ok(Some((token, line)));
        }
    }

    /// Takes the first `count` bytes of the rest, which the caller has checked are there.
    fn advance(&mut self, count: usize) -> &'a [u8] {
        let (taken, rest) = self.rest.split_at(count.min(self.rest.len()));
        self.rest = rest;
        self.line += count_lines(taken);
        taken
    }
}

/// An open element.
struct Open<'a> {
    name: &'a [u8],
    /// Whether text was read inside it, which makes it a leaf.
    has_text: bool,
}

/// A field read at most once.
#[derive(Clone, Copy, Default)]
enum Slot<'a> {
    #[default]
    Empty,
    One(&'a [u8]),
    Repeated,
}

impl<'a> Slot<'a> {
    fn put(&mut self, text: &'a [u8]) {
        *self = match self {
            Self::Empty => Self::One(text),
            Self::One(_) | Self::Repeated => Self::Repeated,
        };
    }

    /// The text, `None` when it is missing, or the problem when it was given twice.
    fn get(self, field: Field) -> Result<Option<&'a [u8]>, Problem> {
        match self {
            Self::Empty => Ok(None),
            Self::One(text) => Ok(Some(text)),
            Self::Repeated => Err(Problem::Repeated(field)),
        }
    }

    fn required(self, field: Field) -> Result<&'a [u8], Problem> {
        self.get(field)?.ok_or(Problem::Missing(field))
    }
}

/// A transaction whose fields are being read.
#[derive(Default)]
struct Pending<'a> {
    number: usize,
    line: usize,
    /// Its place in the stack of open elements.
    depth: usize,
    amount: Slot<'a>,
    posted: Slot<'a>,
    id: Slot<'a>,
    name: Slot<'a>,
    memo: Slot<'a>,
    /// How many `CURRENCY` aggregates it holds, and their `CURSYM`.
    currencies: usize,
    currency: Slot<'a>,
}

/// The one statement of the file.
struct Statement<'a> {
    depth: usize,
    curdef: Slot<'a>,
    transactions: Vec<Pending<'a>>,
}

/// The longest `FITID`, in bytes (OFX 2.2, section 3.2.1).
const MAX_ID: usize = 255;

#[derive(Default)]
struct Reader<'a> {
    stack: Vec<Open<'a>>,
    statements: usize,
    statement: Option<Statement<'a>>,
    transaction: Option<Pending<'a>>,
    transactions: usize,
    parsed: Parsed,
    /// The number and line of the first transaction read with each identifier.
    ids: HashMap<String, (usize, usize)>,
    /// The identifiers more than one transaction carries.
    repeated: HashSet<String>,
}

impl<'a> Reader<'a> {
    fn start(&mut self, name: &'a [u8], line: usize) -> Result<(), Refusal> {
        if self.stack.last().is_some_and(|open| open.has_text) {
            self.pop()?;
        }
        if self.stack.len() >= MAX_DEPTH {
            return Err(Refusal::Malformed);
        }
        let depth = self.stack.len();
        if is_statement(name) {
            self.statements += 1;
            if self.statements > 1 {
                return Err(Refusal::SeveralStatements);
            }
            self.statement = Some(Statement {
                depth,
                curdef: Slot::Empty,
                transactions: Vec::new(),
            });
        } else if name == b"STMTTRN" {
            self.start_transaction(depth, line)?;
        } else if name == b"CURRENCY"
            && let Some(transaction) = &mut self.transaction
        {
            transaction.currencies += 1;
        }
        self.stack.push(Open {
            name,
            has_text: false,
        });
        Ok(())
    }

    /// Opens a transaction, which must sit in the statement's `BANKTRANLIST`. One anywhere else inside the statement refuses the file, so that none is lost; one outside any statement, such as in an investment statement, is not read.
    fn start_transaction(&mut self, depth: usize, line: usize) -> Result<(), Refusal> {
        let Some(statement) = &self.statement else {
            return Ok(());
        };
        let in_list = depth == statement.depth + 2
            && self
                .stack
                .last()
                .is_some_and(|open| open.name == b"BANKTRANLIST");
        if !in_list || self.transaction.is_some() {
            return Err(Refusal::Malformed);
        }
        self.transactions += 1;
        self.transaction = Some(Pending {
            number: self.transactions,
            line,
            depth,
            ..Pending::default()
        });
        Ok(())
    }

    fn end(&mut self, name: &[u8]) -> Result<(), Refusal> {
        let target = self
            .stack
            .iter()
            .rposition(|open| open.name == name)
            .ok_or(Refusal::Malformed)?;
        while self.stack.len() > target {
            self.pop()?;
        }
        Ok(())
    }

    fn text(&mut self, text: &'a [u8]) -> Result<(), Refusal> {
        let text = text.trim_ascii();
        if text.is_empty() {
            return Ok(());
        }
        let Some(open) = self.stack.last_mut() else {
            return Ok(());
        };
        if open.has_text || AGGREGATES.contains(&open.name) {
            return Err(Refusal::Malformed);
        }
        open.has_text = true;
        let leaf = open.name;
        let depth = self.stack.len() - 1;
        let parent = depth.checked_sub(1).and_then(|index| self.stack.get(index));
        if let Some(transaction) = &mut self.transaction {
            let own_field = self
                .stack
                .get(transaction.depth + 1..depth)
                .is_some_and(|between| {
                    !between
                        .iter()
                        .any(|open| TRANSACTION_AGGREGATES.contains(&open.name))
                });
            if own_field {
                match leaf {
                    b"TRNAMT" => transaction.amount.put(text),
                    b"DTPOSTED" => transaction.posted.put(text),
                    b"FITID" => transaction.id.put(text),
                    b"NAME" => transaction.name.put(text),
                    b"MEMO" => transaction.memo.put(text),
                    _ => {}
                }
            } else if leaf == b"CURSYM" && parent.is_some_and(|open| open.name == b"CURRENCY") {
                transaction.currency.put(text);
            }
        } else if let Some(statement) = &mut self.statement
            && depth == statement.depth + 1
            && leaf == b"CURDEF"
        {
            statement.curdef.put(text);
        }
        Ok(())
    }

    /// Closes the innermost open element, which the caller has checked is there, and the transaction or statement it holds.
    fn pop(&mut self) -> Result<(), Refusal> {
        self.stack.pop();
        let depth = self.stack.len();
        if self
            .transaction
            .as_ref()
            .is_some_and(|transaction| transaction.depth == depth)
            && let (Some(transaction), Some(statement)) =
                (self.transaction.take(), &mut self.statement)
        {
            statement.transactions.push(transaction);
        }
        if self
            .statement
            .as_ref()
            .is_some_and(|statement| statement.depth == depth)
            && let Some(statement) = self.statement.take()
        {
            let curdef = statement
                .curdef
                .get(Field::Currency)
                .map_err(|_| Refusal::Malformed)?;
            for transaction in statement.transactions {
                self.add(&transaction, curdef);
            }
        }
        Ok(())
    }

    fn finish(mut self) -> Result<Parsed, Refusal> {
        while let Some(open) = self.stack.last() {
            if !open.has_text {
                return Err(Refusal::Malformed);
            }
            self.pop()?;
        }
        match self.statements {
            0 => Err(Refusal::NoStatement),
            _ => {
                let mut parsed = self.parsed;
                if !self.repeated.is_empty() {
                    parsed.rows.retain(|row| !self.repeated.contains(&row.id));
                    parsed
                        .unreadable
                        .sort_by_key(|unreadable| unreadable.number);
                }
                Ok(parsed)
            }
        }
    }
}

impl Reader<'_> {
    /// Adds a transaction's row, counts it as skipped, or records why it cannot be read. A second transaction with an identifier already read makes both unreadable; [`Reader::finish`] drops the first one's row.
    fn add(&mut self, transaction: &Pending<'_>, curdef: Option<&[u8]>) {
        let problem = match read(transaction, curdef) {
            Ok(Some(row)) => match self.ids.get(&row.id) {
                None => {
                    let place = (transaction.number, transaction.line);
                    self.ids.insert(row.id.clone(), place);
                    self.parsed.rows.push(row);
                    return;
                }
                Some(&(number, line)) => {
                    if self.repeated.insert(row.id) {
                        self.parsed.unreadable.push(Unreadable {
                            number,
                            line,
                            problem: Problem::IdRepeated,
                        });
                    }
                    Problem::IdRepeated
                }
            },
            Ok(None) => {
                self.parsed.skipped_not_usd += 1;
                return;
            }
            Err(problem) => problem,
        };
        self.parsed.unreadable.push(Unreadable {
            number: transaction.number,
            line: transaction.line,
            problem,
        });
    }
}

/// The row of a transaction, `None` when it is not in US dollars, or why it cannot be read.
fn read(transaction: &Pending<'_>, curdef: Option<&[u8]>) -> Result<Option<Row>, Problem> {
    let currency = match transaction.currencies {
        0 => curdef,
        1 => transaction.currency.get(Field::Currency)?,
        _ => return Err(Problem::Repeated(Field::Currency)),
    };
    if currency.ok_or(Problem::Missing(Field::Currency))? != b"USD" {
        return Ok(None);
    }
    let amount = transaction.amount.required(Field::Amount)?;
    let amount = std::str::from_utf8(amount)
        .ok()
        .and_then(|text| text.parse::<Cents>().ok())
        .and_then(|cents| cents.checked_neg().ok())
        .ok_or(Problem::Invalid(Field::Amount))?;
    let posted = transaction.posted.required(Field::Date)?;
    let posted = read_date(posted).ok_or(Problem::Invalid(Field::Date))?;
    let id = transaction.id.required(Field::Id)?;
    let id = text_of(id)
        .filter(|id| {
            id.len() <= MAX_ID
                && id
                    .bytes()
                    .all(|byte| byte == b' ' || byte.is_ascii_graphic())
        })
        .ok_or(Problem::Invalid(Field::Id))?;
    let name = transaction.name.get(Field::Description)?;
    let memo = transaction.memo.get(Field::Description)?;
    let description =
        text_of(name.or(memo).unwrap_or_default()).ok_or(Problem::Invalid(Field::Description))?;
    Ok(Some(Row {
        id,
        posted,
        amount,
        description: BankText::new(description),
    }))
}

/// The calendar date of the first eight digits, `YYYYMMDD`; the time and zone after them are not read.
fn read_date(text: &[u8]) -> Option<Date> {
    let digits = text.get(..8)?;
    if !digits.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let digits = std::str::from_utf8(digits).ok()?;
    let year = digits.get(..4)?.parse().ok()?;
    let month = digits.get(4..6)?.parse().ok()?;
    let day = digits.get(6..)?.parse().ok()?;
    Date::new(year, month, day).ok()
}

/// The entities of the markup and the text each stands for.
const ENTITIES: &[(&[u8], u8)] = &[
    (b"&amp;", b'&'),
    (b"&lt;", b'<'),
    (b"&gt;", b'>'),
    (b"&quot;", b'"'),
    (b"&apos;", b'\''),
];

/// Text with its entities replaced, or `None` when it is not UTF-8.
fn text_of(raw: &[u8]) -> Option<String> {
    let mut text = Vec::with_capacity(raw.len());
    let mut rest = raw;
    while let Some((&byte, after)) = rest.split_first() {
        let entity = ENTITIES.iter().find(|(entity, _)| rest.starts_with(entity));
        match entity {
            Some((entity, replacement)) => {
                text.push(*replacement);
                rest = rest.get(entity.len()..).unwrap_or_default();
            }
            None => {
                text.push(byte);
                rest = after;
            }
        }
    }
    String::from_utf8(text).ok()
}

#[cfg(test)]
mod tests;
