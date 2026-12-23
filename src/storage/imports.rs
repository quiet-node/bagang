//! File imports as stored (ADR-0023 decisions 2 and 5, ADR-0024 decisions 3, 6, 8 and 9, ADR-0006): each import is its own source, and every row it supplies is linked to it, either to a transaction already held that it matches or to a new posted transaction.

use super::journal::Record;
use super::sync::{LinkId, TransactionId};
use super::{AccountId, Journal, StorageError};
use crate::bank_text::BankText;
use crate::money::Cents;
use rusqlite::{OptionalExtension, params};
use serde_json::json;

/// The transaction held that a posted row of `?1`, with amount `?2` on posted date `?3`, matches for import `?4` (ADR-0006 decisions 2, 6 and 10): a posted transaction of the account with that amount and posted date, not marked as a duplicate and not yet linked to the import, whatever its other links. The one the most file imports link, excluded or not, is taken first, because a file's link never moves, so the copies the files report stay nested; then the one the most live sources report; among those no live source reports, one that holds a category is taken before one that holds none, so a purchase sent again is counted on the copy that holds its category; then the oldest. So each source links to the same transactions, two real purchases of one amount stay two, and as many are counted as the source that reports the most.
pub(super) const MATCH: &str = "SELECT id FROM transactions
     WHERE account_id = ?1 AND amount = ?2 AND posted_date = ?3
         AND state = 'posted' AND duplicate_of_id IS NULL
         AND NOT EXISTS (
             SELECT 1 FROM transaction_links
             WHERE transaction_links.transaction_id = transactions.id AND transaction_links.file_import_id = ?4
         )
     ORDER BY (
             SELECT count(*) FROM transaction_links
             WHERE transaction_links.transaction_id = transactions.id AND transaction_links.file_import_id IS NOT NULL
         ) DESC,
         (
             SELECT count(*) FROM live_transaction_links WHERE live_transaction_links.transaction_id = transactions.id
         ) DESC,
         category_id IS NULL AND NOT EXISTS (
             SELECT 1 FROM live_transaction_links WHERE live_transaction_links.transaction_id = transactions.id
         ),
         id
     LIMIT 1";

/// A file import's identifier.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
#[serde(transparent)]
pub(crate) struct ImportId(pub(crate) i64);

/// How a file was read. An OFX or QFX file is read as OFX (ADR-0024 decision 1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Format {
    Ofx,
    Csv,
}

impl Format {
    /// The name stored in the import.
    fn name(self) -> &'static str {
        match self {
            Self::Ofx => "ofx",
            Self::Csv => "csv",
        }
    }
}

/// One row read from a file, mapped to the money rules at the edge (ADR-0023 decision 23).
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct ImportedRow {
    /// The bank's identifier, `FITID`, in an OFX file; a CSV row has none.
    pub(crate) identifier: Option<String>,
    pub(crate) posted: jiff::civil::Date,
    pub(crate) amount: Cents,
    pub(crate) description: BankText,
}

/// What an import stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Imported {
    pub(crate) import: ImportId,
    /// Transactions stored for the first time.
    pub(crate) added: usize,
    /// Rows linked to a transaction already held (ADR-0006 decisions 2 and 5).
    pub(crate) linked: usize,
}

impl Journal<'_> {
    /// Stores one file import into `account`, which must exist and be open, and links each of `rows` to it, each with its journal entry (ADR-0024 decisions 6, 8 and 9). A row that matches a transaction already held is linked to that transaction, which keeps its category; any other row is stored as a new posted transaction (ADR-0006 decisions 2 to 6). Then each transaction the import supplied that still has no category takes the category of the rule it matches (ADR-0004 decision 1), and each purchase the file reports is settled ([`Self::settle_import`]).
    ///
    /// An identifier is unique within its import: the caller refuses a file that repeats one before it gets here, and the schema refuses it again.
    pub(crate) fn import_file(
        &mut self,
        account: AccountId,
        file_name: &str,
        format: Format,
        rows: &[ImportedRow],
    ) -> Result<Imported, StorageError> {
        let closed: bool = self
            .tx
            .query_row(
                "SELECT closed FROM accounts WHERE id = ?1",
                params![account.0],
                |row| row.get(0),
            )
            .optional()?
            .ok_or(StorageError::AccountNotFound)?;
        if closed {
            return Err(StorageError::AccountClosed);
        }
        self.tx.execute(
            "INSERT INTO file_imports (account_id, file_name, format, imported_at) VALUES (?1, ?2, ?3, ?4)",
            params![account.0, file_name, format.name(), self.now],
        )?;
        let import = ImportId(self.tx.last_insert_rowid());
        let made = json!({
            "account": account.0,
            "file_name": file_name,
            "format": format.name(),
            "imported_at": self.now,
            "excluded": false,
        });
        self.record(Record::FileImport(import), None, None, Some(&made))?;
        let mut stored = Vec::with_capacity(rows.len());
        let mut linked = 0;
        for row in rows {
            let held: Option<i64> = self
                .tx
                .query_row(
                    MATCH,
                    params![
                        account.0,
                        row.amount.count(),
                        row.posted.to_string(),
                        import.0
                    ],
                    |found| found.get(0),
                )
                .optional()?;
            let transaction = match held {
                Some(held) => {
                    linked += 1;
                    TransactionId(held)
                }
                None => self.add_imported(account, row)?,
            };
            self.link_imported(transaction, import, row)?;
            stored.push(transaction);
        }
        self.apply_rules(&stored)?;
        self.settle_import(import)?;
        Ok(Imported {
            import,
            added: rows.len() - linked,
            linked,
        })
    }

    /// Marks an import excluded, and journals the change on the import. Its links and transactions are kept; its links stop being live, so a transaction no other live source supplies stops being counted (ADR-0024 decision 14). Excluding an excluded import changes nothing and returns false. The exclusion is refused, and nothing changes, when it would leave a purchase a live source reports counted nowhere: a marked transaction with a live link from another source whose marks lead to a transaction only this import keeps counted (ADR-0006 decision 15). It is refused too, with [`StorageError::ExclusionWouldCountTwice`], when it would leave a purchase of a transaction the import links, or of one its marks lead to, counted more often than the live source that reports the most of its copies (ADR-0006 decision 17).
    pub(crate) fn exclude_import(&mut self, import: ImportId) -> Result<bool, StorageError> {
        let excluded: bool = self
            .tx
            .query_row(
                "SELECT excluded FROM file_imports WHERE id = ?1",
                params![import.0],
                |row| row.get(0),
            )
            .optional()?
            .ok_or(StorageError::ImportNotFound)?;
        if excluded {
            return Ok(false);
        }
        let uncounted: Option<(i64, i64)> = self
            .tx
            .query_row(
                "WITH RECURSIVE chain(marked, at) AS (
                     SELECT id, duplicate_of_id FROM transactions
                     WHERE duplicate_of_id IS NOT NULL
                     UNION
                     SELECT chain.marked, transactions.duplicate_of_id
                     FROM chain JOIN transactions ON transactions.id = chain.at
                     WHERE transactions.duplicate_of_id IS NOT NULL
                 )
                 SELECT chain.marked, marked.duplicate_of_id
                 FROM chain JOIN transactions AS marked ON marked.id = chain.marked
                 WHERE chain.at IN (SELECT id FROM counted_transactions)
                     AND NOT EXISTS (
                         SELECT 1 FROM live_transaction_links
                         WHERE transaction_id = chain.at AND file_import_id IS NOT ?1
                     )
                     AND EXISTS (
                         SELECT 1 FROM live_transaction_links
                         WHERE transaction_id = chain.marked AND file_import_id IS NOT ?1
                     )
                 ORDER BY chain.marked
                 LIMIT 1",
                params![import.0],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        if let Some((transaction, of)) = uncounted {
            return Err(StorageError::ExclusionLeavesUncounted {
                import,
                transaction: TransactionId(transaction),
                of: TransactionId(of),
            });
        }
        let reached = self.reached_by(import)?;
        self.tx.execute(
            "UPDATE file_imports SET excluded = 1 WHERE id = ?1",
            params![import.0],
        )?;
        let transactions = self.counted_beyond_reported(&reached)?;
        if !transactions.is_empty() {
            return Err(StorageError::ExclusionWouldCountTwice {
                import,
                transactions,
            });
        }
        self.record(
            Record::FileImport(import),
            Some("excluded"),
            Some(&json!(false)),
            Some(&json!(true)),
        )?;
        Ok(true)
    }

    /// The transactions `import` links, live or not, and each transaction their marks lead to: those whose purchases its exclusion can leave counted past a live source (ADR-0006 decision 17).
    pub(super) fn reached_by(&self, import: ImportId) -> Result<Vec<TransactionId>, StorageError> {
        let mut statement = self.tx.prepare(
            "WITH RECURSIVE reached(id) AS (
                 SELECT transaction_id FROM transaction_links WHERE file_import_id = ?1
                 UNION
                 SELECT transactions.duplicate_of_id
                 FROM reached JOIN transactions ON transactions.id = reached.id
                 WHERE transactions.duplicate_of_id IS NOT NULL
             )
             SELECT id FROM reached",
        )?;
        let rows = statement.query_map(params![import.0], |row| row.get(0).map(TransactionId))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Stores one posted transaction with its journal entry, and returns it. The entry holds the same row as one a provider supplied.
    fn add_imported(
        &mut self,
        account: AccountId,
        row: &ImportedRow,
    ) -> Result<TransactionId, StorageError> {
        let posted_date = row.posted.to_string();
        let description = row.description.as_received();
        self.tx.execute(
            "INSERT INTO transactions (account_id, amount, posted_date, description, state)
             VALUES (?1, ?2, ?3, ?4, 'posted')",
            params![account.0, row.amount.count(), posted_date, description],
        )?;
        let transaction = TransactionId(self.tx.last_insert_rowid());
        let stored = json!({
            "account": account.0,
            "amount": row.amount.count(),
            "posted_date": posted_date,
            "authorized_date": null,
            "description": description,
            "state": "posted",
        });
        self.record(Record::Transaction(transaction), None, None, Some(&stored))?;
        Ok(transaction)
    }

    /// Links `transaction` to `import` with the row's identifier, and journals the link.
    fn link_imported(
        &mut self,
        transaction: TransactionId,
        import: ImportId,
        row: &ImportedRow,
    ) -> Result<(), StorageError> {
        self.tx.execute(
            "INSERT INTO transaction_links (transaction_id, file_import_id, source_identifier) VALUES (?1, ?2, ?3)",
            params![transaction.0, import.0, row.identifier],
        )?;
        let link = LinkId(self.tx.last_insert_rowid());
        let linked = json!({
            "transaction": transaction.0,
            "file_import": import.0,
            "source_identifier": row.identifier,
        });
        self.record(Record::TransactionLink(link), None, None, Some(&linked))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
