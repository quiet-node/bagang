//! The overview's totals (ADR-0025 decisions 1 and 4, ADR-0004 decision 8): for a period of posted dates, spending per category, income, transfers, and uncategorized over the counted set, and the pending line over the pending transactions that meet the rest of its predicate.

use super::{CategoryId, CategoryKind, Notices, Reader, StorageError};
use crate::money::Cents;
use jiff::Timestamp;
use jiff::civil::Date;
use rusqlite::params;
use std::collections::BTreeMap;

/// A line that has a total and a count.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct Line {
    pub(crate) total: Cents,
    pub(crate) count: u64,
}

/// What the counted transactions of one spending category add up to.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct CategorySpending {
    pub(crate) category: CategoryId,
    pub(crate) name: String,
    pub(crate) total: Cents,
}

/// Every line of the overview for one period. `spending` holds each spending category that a counted transaction of the period is in, by identifier.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Totals {
    pub(crate) spending: Vec<CategorySpending>,
    pub(crate) income: Cents,
    pub(crate) transfers: Line,
    pub(crate) pending: Line,
    pub(crate) uncategorized: Line,
}

impl Line {
    const ZERO: Self = Self {
        total: Cents::ZERO,
        count: 0,
    };

    /// The line with `amount` added to its total and one more to its count. A total beyond the range of cents is an error (ADR-0023 decision 26).
    fn with(self, amount: Cents) -> Result<Self, StorageError> {
        Ok(Self {
            total: add(self.total, amount)?,
            count: self.count + 1,
        })
    }
}

/// `total` plus `amount`, through the one cents type. An overflow is an error, never a wrapped value.
fn add(total: Cents, amount: Cents) -> Result<Cents, StorageError> {
    total
        .checked_add(amount)
        .map_err(|overflow| StorageError::Internal(Box::new(overflow)))
}

impl Reader<'_> {
    /// The overview's lines and what can leave them wrong: the connections by their state, judged at `now` and by whether Plaid keys are stored, and the refused transactions. All are read in one transaction: a load that completes, or a refusal that is resolved, during the read never leaves its earlier totals without the notice.
    pub(crate) fn overview_and_notices(
        &self,
        from: Date,
        to: Date,
        keys_stored: bool,
        now: Timestamp,
    ) -> Result<(Totals, Notices), StorageError> {
        let _snapshot = self.conn.unchecked_transaction()?;
        Ok((
            self.overview(from, to)?,
            self.notices(from, to, keys_stored, now)?,
        ))
    }

    /// The overview's lines for the transactions posted from `from` to `to`, both included. Spending, income, transfers, and uncategorized read `counted_transactions`, and pending reads `live_pending_transactions`, both built on the one predicate (ADR-0023 decision 29). A transaction goes to a line by the kind of its category, never by the sign of its amount, so a refund reduces its category.
    pub(crate) fn overview(&self, from: Date, to: Date) -> Result<Totals, StorageError> {
        let (from, to) = (from.to_string(), to.to_string());
        let mut spending: BTreeMap<i64, CategorySpending> = BTreeMap::new();
        let mut income = Cents::ZERO;
        let mut transfers = Line::ZERO;
        let mut uncategorized = Line::ZERO;
        let mut pending = Line::ZERO;
        // One statement, so both sets are read from the same snapshot: a transaction that posts during the read is in one line, never in none or two.
        let mut statement = self.conn.prepare(
            "SELECT 0, counted.amount, counted.category_id, categories.name, categories.kind
             FROM counted_transactions AS counted
             LEFT JOIN categories ON categories.id = counted.category_id
             WHERE counted.posted_date >= ?1 AND counted.posted_date <= ?2
             UNION ALL
             SELECT 1, amount, NULL, NULL, NULL
             FROM live_pending_transactions
             WHERE posted_date >= ?1 AND posted_date <= ?2",
        )?;
        let mut rows = statement.query(params![from, to])?;
        while let Some(row) = rows.next()? {
            let amount = Cents::new(row.get(1)?);
            if row.get::<_, bool>(0)? {
                pending = pending.with(amount)?;
                continue;
            }
            let category: Option<i64> = row.get(2)?;
            let Some(category) = category else {
                uncategorized = uncategorized.with(amount)?;
                continue;
            };
            let name: String = row.get(3)?;
            match CategoryKind::stored(&row.get::<_, String>(4)?)? {
                CategoryKind::Income => income = add(income, amount)?,
                CategoryKind::Transfer => transfers = transfers.with(amount)?,
                CategoryKind::Spending => {
                    let line = spending.entry(category).or_insert(CategorySpending {
                        category: CategoryId(category),
                        name,
                        total: Cents::ZERO,
                    });
                    line.total = add(line.total, amount)?;
                }
            }
        }
        Ok(Totals {
            spending: spending.into_values().collect(),
            income,
            transfers,
            pending,
            uncategorized,
        })
    }
}

#[cfg(test)]
mod tests;
