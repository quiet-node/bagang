//! File imports as stored (ADR-0023 decisions 2 and 5, ADR-0024 decisions 3, 6, 8 and 9): each import is its own source, and every row it supplies is a posted transaction with a link to it.

use super::journal::Record;
use super::sync::{LinkId, TransactionId};
use super::{AccountId, Journal, StorageError};
use crate::bank_text::BankText;
use crate::money::Cents;
use rusqlite::{OptionalExtension, params};
use serde_json::json;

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
}

impl Journal<'_> {
    /// Stores one file import into `account`, which must exist and be open, and each of `rows` as a posted transaction linked to it, each with its journal entry (ADR-0024 decisions 6 and 8). Then each new transaction takes the category of the rule it matches (ADR-0004 decision 1).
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
        let mut added = Vec::with_capacity(rows.len());
        for row in rows {
            added.push(self.add_imported(account, import, row)?);
        }
        self.apply_rules(&added)?;
        Ok(Imported {
            import,
            added: rows.len(),
        })
    }

    /// Marks an import excluded, and journals the change on the import. Its links and transactions are kept; its links stop being live, so a transaction no other live source supplies stops being counted (ADR-0024 decision 14). Excluding an excluded import changes nothing and returns false.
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
        self.tx.execute(
            "UPDATE file_imports SET excluded = 1 WHERE id = ?1",
            params![import.0],
        )?;
        self.record(
            Record::FileImport(import),
            Some("excluded"),
            Some(&json!(false)),
            Some(&json!(true)),
        )?;
        Ok(true)
    }

    /// Stores one posted transaction and its link to `import`, each with its journal entry, and returns the transaction. The transaction's entry holds the same row as one a provider supplied.
    fn add_imported(
        &mut self,
        account: AccountId,
        import: ImportId,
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
        Ok(transaction)
    }
}

#[cfg(test)]
mod tests;
