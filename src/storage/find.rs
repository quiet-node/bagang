//! Transactions as Find transactions reads them (ADR-0025 decisions 1, 9 and 10, open item): filtered, newest posted date first, with whether each is counted.

use super::{AccountId, CategoryId, Reader, StorageError, TransactionId};
use crate::bank_text::BankText;
use crate::money::Cents;
use jiff::civil::Date;
use rusqlite::{Row, ToSql, params_from_iter};

/// Whether a transaction is pending or posted (ADR-0023 decision 4).
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    serde::Serialize,
    serde::Deserialize,
    rmcp::schemars::JsonSchema,
)]
#[schemars(crate = "rmcp::schemars")]
#[serde(rename_all = "snake_case")]
pub(crate) enum TransactionState {
    Pending,
    Posted,
}

impl TransactionState {
    fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Posted => "posted",
        }
    }

    fn parse(text: &str) -> Result<Self, StorageError> {
        match text {
            "pending" => Ok(Self::Pending),
            "posted" => Ok(Self::Posted),
            _ => Err(StorageError::Internal(
                "a stored transaction has a state the engine does not know".into(),
            )),
        }
    }
}

/// What Find transactions matches. Every filter that is set must match, and an unset filter matches every transaction.
#[derive(Debug, Default)]
pub(crate) struct Filter {
    pub(crate) account: Option<AccountId>,
    pub(crate) category: Option<CategoryId>,
    pub(crate) state: Option<TransactionState>,
    /// The earliest posted date, included.
    pub(crate) from: Option<Date>,
    /// The latest posted date, included.
    pub(crate) to: Option<Date>,
    /// The least amount, included.
    pub(crate) min_amount: Option<Cents>,
    /// The greatest amount, included.
    pub(crate) max_amount: Option<Cents>,
    /// Text the description as received holds, ignoring the case of ASCII letters.
    pub(crate) text: Option<String>,
    /// Whether the transaction is in the counted set (ADR-0023 decision 29).
    pub(crate) counted: Option<bool>,
}

/// A transaction as Find transactions shows it. Its description is only in `bank_text`, which serializes the cleaned copy (ADR-0025 decision 9).
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct FoundTransaction {
    pub(crate) id: TransactionId,
    pub(crate) account: AccountId,
    pub(crate) amount: Cents,
    pub(crate) posted_date: Date,
    pub(crate) authorized_date: Option<Date>,
    pub(crate) state: TransactionState,
    pub(crate) category: Option<CategoryId>,
    pub(crate) duplicate_of: Option<TransactionId>,
    /// Whether the transaction is in the counted set: posted, not marked as a duplicate, and with a live link.
    pub(crate) counted: bool,
    pub(crate) bank_text: BankText,
}

/// The filter's values, bound as parameters ?1 to ?9 of the statements below.
fn bound(filter: &Filter) -> Vec<Box<dyn ToSql + '_>> {
    vec![
        Box::new(filter.account.map(|account| account.0)),
        Box::new(filter.category.map(|category| category.0)),
        Box::new(filter.state.map(TransactionState::as_str)),
        Box::new(filter.from.map(|date| date.to_string())),
        Box::new(filter.to.map(|date| date.to_string())),
        Box::new(filter.min_amount.map(Cents::count)),
        Box::new(filter.max_amount.map(Cents::count)),
        Box::new(filter.text.as_deref()),
        Box::new(filter.counted),
    ]
}

/// A stored date, YYYY-MM-DD.
fn date(text: &str) -> Result<Date, StorageError> {
    text.parse()
        .map_err(|error: jiff::Error| StorageError::Internal(Box::new(error)))
}

/// A transaction as stored, before its texts are read into their types.
struct RawFound {
    id: i64,
    account: i64,
    amount: i64,
    posted_date: String,
    authorized_date: Option<String>,
    state: String,
    category: Option<i64>,
    duplicate_of: Option<i64>,
    counted: bool,
    description: String,
}

impl RawFound {
    fn read(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            id: row.get(0)?,
            account: row.get(1)?,
            amount: row.get(2)?,
            posted_date: row.get(3)?,
            authorized_date: row.get(4)?,
            state: row.get(5)?,
            category: row.get(6)?,
            duplicate_of: row.get(7)?,
            counted: row.get(8)?,
            description: row.get(9)?,
        })
    }

    fn into_found(self) -> Result<FoundTransaction, StorageError> {
        Ok(FoundTransaction {
            id: TransactionId(self.id),
            account: AccountId(self.account),
            amount: Cents::new(self.amount),
            posted_date: date(&self.posted_date)?,
            authorized_date: self.authorized_date.as_deref().map(date).transpose()?,
            state: TransactionState::parse(&self.state)?,
            category: self.category.map(CategoryId),
            duplicate_of: self.duplicate_of.map(TransactionId),
            counted: self.counted,
            bank_text: BankText::new(self.description),
        })
    }
}

impl Reader<'_> {
    /// At most `limit` transactions that `filter` matches, newest posted date first and then the newest stored, starting at the transaction `from` when given. A `from` that names no transaction finds none.
    pub(crate) fn find_transactions(
        &self,
        filter: &Filter,
        from: Option<TransactionId>,
        limit: usize,
    ) -> Result<Vec<FoundTransaction>, StorageError> {
        let mut statement = self.conn.prepare(
            "SELECT id, account_id, amount, posted_date, authorized_date, state, category_id, duplicate_of_id,
                    EXISTS (SELECT 1 FROM counted_transactions WHERE counted_transactions.id = transactions.id),
                    description
             FROM transactions
             WHERE (?1 IS NULL OR account_id = ?1)
                AND (?2 IS NULL OR category_id = ?2)
                AND (?3 IS NULL OR state = ?3)
                AND (?4 IS NULL OR posted_date >= ?4)
                AND (?5 IS NULL OR posted_date <= ?5)
                AND (?6 IS NULL OR amount >= ?6)
                AND (?7 IS NULL OR amount <= ?7)
                AND (?8 IS NULL OR instr(lower(description), lower(?8)) > 0)
                AND (?9 IS NULL OR EXISTS (SELECT 1 FROM counted_transactions WHERE counted_transactions.id = transactions.id) = ?9)
                AND (?10 IS NULL OR (posted_date, id) <= (SELECT posted_date, id FROM transactions WHERE id = ?10))
             ORDER BY posted_date DESC, id DESC
             LIMIT ?11",
        )?;
        let limit =
            i64::try_from(limit).map_err(|error| StorageError::Internal(Box::new(error)))?;
        let mut values = bound(filter);
        values.push(Box::new(from.map(|transaction| transaction.0)));
        values.push(Box::new(limit));
        let rows = statement.query_map(params_from_iter(values), RawFound::read)?;
        rows.map(|row| row.map_err(StorageError::from)?.into_found())
            .collect()
    }

    /// How many transactions `filter` matches.
    pub(crate) fn find_total(&self, filter: &Filter) -> Result<u64, StorageError> {
        let count: i64 = self.conn.query_row(
            "SELECT count(*)
             FROM transactions
             WHERE (?1 IS NULL OR account_id = ?1)
                AND (?2 IS NULL OR category_id = ?2)
                AND (?3 IS NULL OR state = ?3)
                AND (?4 IS NULL OR posted_date >= ?4)
                AND (?5 IS NULL OR posted_date <= ?5)
                AND (?6 IS NULL OR amount >= ?6)
                AND (?7 IS NULL OR amount <= ?7)
                AND (?8 IS NULL OR instr(lower(description), lower(?8)) > 0)
                AND (?9 IS NULL OR EXISTS (SELECT 1 FROM counted_transactions WHERE counted_transactions.id = transactions.id) = ?9)",
            params_from_iter(bound(filter)),
            |row| row.get(0),
        )?;
        u64::try_from(count).map_err(|error| StorageError::Internal(Box::new(error)))
    }
}
