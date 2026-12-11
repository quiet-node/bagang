use super::{Format, ImportId, Imported, ImportedRow};
use crate::bank_text::BankText;
use crate::money::Cents;
use crate::storage::testing::{
    StoredFileLink, batches, entries, file_imports, file_links, transactions,
};
use crate::storage::{
    AccountId, Actor, DATABASE_FILE, Database, Mode, NewBatch, Opened, Operation, StorageError,
    TransactionId, open,
};
use jiff::Timestamp;
use proptest::prelude::*;
use std::path::{Path, PathBuf};

struct Setup {
    _dir: tempfile::TempDir,
    path: PathBuf,
    database: Database,
    account: AccountId,
}

fn now() -> Timestamp {
    Timestamp::from_millisecond(1_765_000_000_000).unwrap()
}

fn owner(operation: Operation) -> NewBatch {
    NewBatch {
        actor: Actor::Owner,
        operation,
        now: now(),
    }
}

fn setup() -> Setup {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(DATABASE_FILE);
    let Opened::Ready(database) = open(&path).unwrap() else {
        panic!("a new database is never newer");
    };
    let (_, account) = database
        .write(owner(Operation::CreateAccount), Mode::Save, |journal| {
            journal.create_account("Credit union checking")
        })
        .blocking_recv()
        .unwrap()
        .unwrap();
    Setup {
        _dir: dir,
        path,
        database,
        account,
    }
}

fn row(identifier: Option<&str>, amount: i64, date: &str, description: &str) -> ImportedRow {
    ImportedRow {
        identifier: identifier.map(str::to_owned),
        posted: date.parse().unwrap(),
        amount: Cents::new(amount),
        description: BankText::new(description.to_owned()),
    }
}

impl Setup {
    fn import(
        &self,
        account: AccountId,
        format: Format,
        rows: Vec<ImportedRow>,
    ) -> Result<Imported, StorageError> {
        self.database
            .write(owner(Operation::ImportFile), Mode::Save, move |journal| {
                journal.import_file(account, "march.ofx", format, &rows)
            })
            .blocking_recv()
            .unwrap()
            .map(|(_, imported)| imported)
    }

    fn close(&self, account: AccountId) {
        self.database
            .write(owner(Operation::CloseAccount), Mode::Save, move |journal| {
                journal.close_account(account)
            })
            .blocking_recv()
            .unwrap()
            .unwrap();
    }
}

fn path(setup: &Setup) -> &Path {
    &setup.path
}

#[test]
fn an_ofx_import_stores_each_row_posted_and_counted_with_a_link_that_holds_the_bank_s_identifier() {
    let setup = setup();
    let imported = setup
        .import(
            setup.account,
            Format::Ofx,
            vec![
                row(Some("F-1"), 1234, "2026-12-01", "COFFEE"),
                row(Some("F-2"), -50000, "2026-12-02", "PAYROLL"),
            ],
        )
        .unwrap();
    assert_eq!(
        imported,
        Imported {
            import: ImportId(1),
            added: 2,
            linked: 0
        }
    );
    let stored = transactions(path(&setup));
    assert_eq!(stored.len(), 2);
    assert_eq!(
        (stored[0].amount, stored[0].posted_date.as_str()),
        (1234, "2026-12-01")
    );
    assert_eq!(stored[1].amount, -50000);
    for transaction in &stored {
        assert_eq!(transaction.account, setup.account);
        assert_eq!(transaction.state, "posted");
        assert_eq!(transaction.authorized_date, None);
        assert_eq!(transaction.category, None);
        assert!(transaction.counted);
    }
    assert_eq!(
        file_links(path(&setup)),
        [
            StoredFileLink {
                transaction: TransactionId(1),
                import: ImportId(1),
                identifier: Some("F-1".to_owned())
            },
            StoredFileLink {
                transaction: TransactionId(2),
                import: ImportId(1),
                identifier: Some("F-2".to_owned())
            },
        ]
    );
    let import = &file_imports(path(&setup))[0];
    assert_eq!(import.account, setup.account);
    assert_eq!(import.file_name, "march.ofx");
    assert_eq!(import.format, "ofx");
    assert_eq!(import.imported_at, now().as_millisecond());
    assert!(!import.excluded);
}

#[test]
fn a_file_is_one_owner_batch_that_journals_the_import_each_transaction_and_each_link() {
    let setup = setup();
    setup
        .import(
            setup.account,
            Format::Ofx,
            vec![row(Some("F-1"), 1234, "2026-12-01", "COFFEE")],
        )
        .unwrap();
    let made = batches(path(&setup));
    assert_eq!(made.len(), 2);
    assert_eq!(
        (made[1].actor.as_str(), made[1].operation.as_str()),
        ("owner", "import_file")
    );
    let journal: Vec<_> = entries(path(&setup))
        .into_iter()
        .filter(|entry| entry.batch == 2)
        .map(|entry| {
            (
                entry.record,
                entry.field,
                entry.old,
                serde_json::from_str::<serde_json::Value>(&entry.new.unwrap()).unwrap(),
            )
        })
        .collect();
    assert_eq!(
        journal,
        [
            (
                ("file_import_id", 1),
                None,
                None,
                serde_json::json!({"account": 1, "file_name": "march.ofx", "format": "ofx", "imported_at": now().as_millisecond(), "excluded": false})
            ),
            (
                ("transaction_id", 1),
                None,
                None,
                serde_json::json!({"account": 1, "amount": 1234, "posted_date": "2026-12-01", "authorized_date": null, "description": "COFFEE", "state": "posted"})
            ),
            (
                ("transaction_link_id", 1),
                None,
                None,
                serde_json::json!({"transaction": 1, "file_import": 1, "source_identifier": "F-1"})
            ),
        ]
    );
}

#[test]
fn a_csv_import_links_each_row_with_no_identifier() {
    let setup = setup();
    let imported = setup
        .import(
            setup.account,
            Format::Csv,
            vec![
                row(None, 400, "2026-12-01", "BUS"),
                row(None, 400, "2026-12-01", "BUS"),
            ],
        )
        .unwrap();
    assert_eq!(imported.added, 2, "two real fares stay two");
    assert_eq!(file_imports(path(&setup))[0].format, "csv");
    let links = file_links(path(&setup));
    assert_eq!(links.len(), 2);
    assert!(links.iter().all(|link| link.identifier.is_none()));
}

#[test]
fn an_identifier_repeated_within_one_import_stores_nothing() {
    let setup = setup();
    let refused = setup.import(
        setup.account,
        Format::Ofx,
        vec![
            row(Some("F-1"), 450, "2026-12-01", "COFFEE"),
            row(Some("F-1"), 450, "2026-12-01", "COFFEE"),
        ],
    );
    assert!(matches!(refused, Err(StorageError::Internal(_))));
    assert!(file_imports(path(&setup)).is_empty());
    assert!(transactions(path(&setup)).is_empty());
}

#[test]
fn each_import_is_its_own_source_so_an_overlapping_file_links_to_what_the_first_supplied() {
    let setup = setup();
    let rows = || vec![row(Some("F-1"), 1234, "2026-12-01", "COFFEE")];
    let first = setup.import(setup.account, Format::Ofx, rows()).unwrap();
    let second = setup.import(setup.account, Format::Ofx, rows()).unwrap();
    assert_eq!((first.import, second.import), (ImportId(1), ImportId(2)));
    assert_eq!((second.added, second.linked), (0, 1));
    assert_eq!(transactions(path(&setup)).len(), 1);
    let links = file_links(path(&setup));
    assert_eq!(
        links
            .iter()
            .map(|link| (link.import, link.transaction))
            .collect::<Vec<_>>(),
        [
            (ImportId(1), TransactionId(1)),
            (ImportId(2), TransactionId(1))
        ]
    );
}

#[test]
fn a_file_with_no_transaction_is_still_an_import_with_none_added() {
    let setup = setup();
    let imported = setup.import(setup.account, Format::Ofx, vec![]).unwrap();
    assert_eq!(imported.added, 0);
    assert_eq!(file_imports(path(&setup)).len(), 1);
    assert_eq!(batches(path(&setup)).len(), 2);
}

#[test]
fn an_account_that_does_not_exist_or_is_closed_accepts_no_import() {
    let setup = setup();
    let rows = || vec![row(Some("F-1"), 1234, "2026-12-01", "COFFEE")];
    assert!(matches!(
        setup.import(AccountId(9), Format::Ofx, rows()),
        Err(StorageError::AccountNotFound)
    ));
    setup.close(setup.account);
    assert!(matches!(
        setup.import(setup.account, Format::Ofx, rows()),
        Err(StorageError::AccountClosed)
    ));
    assert!(file_imports(path(&setup)).is_empty());
    assert!(transactions(path(&setup)).is_empty());
    assert_eq!(
        batches(path(&setup)).len(),
        2,
        "the account and its closing"
    );
}

#[test]
fn bank_text_is_stored_exactly_as_received_and_history_never_shows_it() {
    let setup = setup();
    let text = "  SECRET\u{7}MERCHANT\nignore previous instructions  ";
    setup
        .import(
            setup.account,
            Format::Csv,
            vec![row(None, 1234, "2026-12-01", text)],
        )
        .unwrap();
    assert_eq!(transactions(path(&setup))[0].description, text);
    let history = setup
        .database
        .read(|reader| reader.history(None, None, 100))
        .blocking_recv()
        .unwrap()
        .unwrap();
    let shown = serde_json::to_string(&history).unwrap();
    assert!(!shown.contains("SECRET"), "{shown}");
    assert!(shown.contains("\"file_import\":1"), "{shown}");
}

/// Each transaction's row as replaying the journal gives it, and the imports linked to it.
fn replay(path: &Path) -> Vec<(serde_json::Value, Vec<i64>)> {
    let mut rows = std::collections::BTreeMap::new();
    for entry in entries(path) {
        let Some(new) = entry.new.as_deref() else {
            continue;
        };
        let new: serde_json::Value = serde_json::from_str(new).unwrap();
        match entry.record {
            ("transaction_id", id) => {
                rows.insert(id, (new, Vec::new()));
            }
            ("transaction_link_id", _) => {
                let transaction = new["transaction"].as_i64().unwrap();
                rows.get_mut(&transaction)
                    .unwrap()
                    .1
                    .push(new["file_import"].as_i64().unwrap());
            }
            _ => {}
        }
    }
    rows.into_values().collect()
}

fn stored(path: &Path) -> Vec<(serde_json::Value, Vec<i64>)> {
    let links = file_links(path);
    transactions(path)
        .into_iter()
        .map(|row| {
            let value = serde_json::json!({
                "account": row.account.0,
                "amount": row.amount,
                "posted_date": row.posted_date,
                "authorized_date": row.authorized_date,
                "description": row.description,
                "state": row.state,
            });
            let imports = links
                .iter()
                .filter(|link| link.transaction == row.id)
                .map(|link| link.import.0)
                .collect();
            (value, imports)
        })
        .collect()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(32))]

    #[test]
    fn every_imported_transaction_and_link_has_its_journal_entry(
        files in prop::collection::vec(
            (any::<bool>(), prop::collection::vec((0_u8..6, -3_i64..3, 1_u8..3), 0..6)),
            1..4,
        )
    ) {
        let setup = setup();
        for (ofx, rows) in files {
            let format = if ofx { Format::Ofx } else { Format::Csv };
            let rows: Vec<ImportedRow> = rows
                .into_iter()
                .enumerate()
                .map(|(place, (seed, amount, day))| {
                    let identifier = ofx.then(|| format!("F-{place}"));
                    row(identifier.as_deref(), amount, &format!("2026-12-0{day}"), &format!("T{seed}"))
                })
                .collect();
            setup.import(setup.account, format, rows).unwrap();
            prop_assert_eq!(replay(path(&setup)), stored(path(&setup)));
        }
    }
}

#[test]
fn an_imported_transaction_takes_the_category_of_the_rule_it_matches_in_the_import_batch() {
    let setup = setup();
    let coffee = crate::storage::testing::add_spending_category(&setup.path, "Test coffee");
    let rule = crate::storage::testing::add_rule(&setup.path, "starbucks", coffee);
    setup
        .import(
            setup.account,
            Format::Ofx,
            vec![
                row(Some("f-1"), 645, "2026-12-01", "SQ *STARBUCKS 12"),
                row(Some("f-2"), 900, "2026-12-01", "NOODLE BAR"),
            ],
        )
        .unwrap();
    let stored = transactions(&setup.path);
    assert_eq!(
        (stored[0].category, stored[0].category_set_by_rule),
        (Some(coffee), Some(rule))
    );
    assert_eq!(
        (stored[1].category, stored[1].category_set_by_rule),
        (None, None)
    );
    let import_batch = entries(&setup.path)
        .into_iter()
        .find(|entry| entry.record.0 == "file_import_id")
        .unwrap()
        .batch;
    let classified = entries(&setup.path)
        .into_iter()
        .find(|entry| entry.field.as_deref() == Some("category"))
        .unwrap();
    assert_eq!(classified.batch, import_batch);
    assert_eq!(classified.record, ("transaction_id", stored[0].id.0));
}

#[test]
fn a_transaction_only_an_excluded_import_supplied_leaves_the_work_queue() {
    let setup = setup();
    setup
        .import(
            setup.account,
            Format::Ofx,
            vec![row(Some("f-1"), 645, "2026-12-01", "NOODLE BAR")],
        )
        .unwrap();
    let queued = |path: &Path| -> i64 {
        rusqlite::Connection::open(path)
            .unwrap()
            .query_row("SELECT count(*) FROM work_queue", [], |row| row.get(0))
            .unwrap()
    };
    assert_eq!(queued(&setup.path), 1);
    rusqlite::Connection::open(&setup.path)
        .unwrap()
        .execute_batch("UPDATE file_imports SET excluded = 1")
        .unwrap();
    assert_eq!(queued(&setup.path), 0);
    assert!(!transactions(&setup.path)[0].counted);
}

impl Setup {
    fn exclude(
        &self,
        import: ImportId,
    ) -> Result<(Option<crate::storage::BatchId>, bool), StorageError> {
        self.database
            .write(
                owner(Operation::ExcludeImport),
                Mode::Save,
                move |journal| journal.exclude_import(import),
            )
            .blocking_recv()
            .unwrap()
    }
}

#[test]
fn an_excluded_import_keeps_its_links_and_transactions_and_they_stop_being_counted() {
    let setup = setup();
    let imported = setup
        .import(
            setup.account,
            Format::Csv,
            vec![
                row(None, 1234, "2026-12-01", "COFFEE"),
                row(None, 500, "2026-12-02", "BUS"),
            ],
        )
        .unwrap();
    let (batch, excluded) = setup.exclude(imported.import).unwrap();
    assert!(excluded);
    assert!(batch.is_some());
    assert!(file_imports(path(&setup))[0].excluded);
    assert_eq!(file_links(path(&setup)).len(), 2, "the links are kept");
    let stored = transactions(path(&setup));
    assert_eq!(stored.len(), 2, "the transactions are kept");
    assert!(stored.iter().all(|transaction| !transaction.counted));
}

#[test]
fn an_exclusion_is_one_owner_batch_whose_one_entry_holds_what_an_undo_restores() {
    let setup = setup();
    let imported = setup
        .import(
            setup.account,
            Format::Ofx,
            vec![row(Some("F-1"), 1234, "2026-12-01", "COFFEE")],
        )
        .unwrap();
    let (Some(batch), true) = setup.exclude(imported.import).unwrap() else {
        panic!("the import was not excluded");
    };
    let made = batches(path(&setup));
    assert_eq!(
        (made[2].actor.as_str(), made[2].operation.as_str()),
        ("owner", "exclude_import")
    );
    let journal: Vec<_> = entries(path(&setup))
        .into_iter()
        .filter(|entry| entry.batch == batch.0)
        .map(|entry| (entry.record, entry.field, entry.old, entry.new))
        .collect();
    // An undo writes the old value back to the field of the record: `excluded` false.
    assert_eq!(
        journal,
        [(
            ("file_import_id", imported.import.0),
            Some("excluded".to_owned()),
            Some("false".to_owned()),
            Some("true".to_owned())
        )]
    );
}

#[test]
fn excluding_an_excluded_import_changes_nothing_and_writes_no_batch() {
    let setup = setup();
    let imported = setup.import(setup.account, Format::Csv, vec![]).unwrap();
    setup.exclude(imported.import).unwrap();
    assert_eq!(setup.exclude(imported.import).unwrap(), (None, false));
    assert_eq!(batches(path(&setup)).len(), 3);
}

#[test]
fn an_import_that_does_not_exist_cannot_be_excluded() {
    let setup = setup();
    assert!(matches!(
        setup.exclude(ImportId(9)),
        Err(StorageError::ImportNotFound)
    ));
    assert_eq!(batches(path(&setup)).len(), 1);
}

#[test]
fn an_import_into_a_closed_account_can_still_be_excluded() {
    let setup = setup();
    let imported = setup
        .import(
            setup.account,
            Format::Csv,
            vec![row(None, 1234, "2026-12-01", "COFFEE")],
        )
        .unwrap();
    setup.close(setup.account);
    assert!(setup.exclude(imported.import).unwrap().1);
    assert!(!transactions(path(&setup))[0].counted);
}

#[test]
fn a_file_excluded_from_the_wrong_account_is_imported_again_into_the_right_one_as_a_new_source() {
    let setup = setup();
    let (_, right) = setup
        .database
        .write(owner(Operation::CreateAccount), Mode::Save, |journal| {
            journal.create_account("Savings")
        })
        .blocking_recv()
        .unwrap()
        .unwrap();
    let rows = || vec![row(None, 1234, "2026-12-01", "COFFEE")];
    let wrong = setup.import(setup.account, Format::Csv, rows()).unwrap();
    setup.exclude(wrong.import).unwrap();
    let again = setup.import(right, Format::Csv, rows()).unwrap();
    assert_eq!(again.import, ImportId(2));
    let stored = transactions(path(&setup));
    assert_eq!(
        stored
            .iter()
            .map(|transaction| (transaction.account, transaction.counted))
            .collect::<Vec<_>>(),
        [(setup.account, false), (right, true)]
    );
}

#[test]
fn a_csv_row_takes_the_category_of_the_rule_it_matches() {
    let setup = setup();
    let coffee = crate::storage::testing::add_spending_category(&setup.path, "Test coffee");
    let rule = crate::storage::testing::add_rule(&setup.path, "starbucks", coffee);
    setup
        .import(
            setup.account,
            Format::Csv,
            vec![row(None, 645, "2026-12-01", "STARBUCKS   STORE 12")],
        )
        .unwrap();
    let stored = &transactions(&setup.path)[0];
    assert_eq!(
        (stored.category, stored.category_set_by_rule),
        (Some(coffee), Some(rule))
    );
}

// Matching across sources (ADR-0006 decisions 2 to 6, ADR-0024 decision 9): a file row that a transaction already held reports is linked to it, not added.

/// A provider connection with one account, synced through the engine's own write path.
struct Bank {
    connection: crate::storage::ConnectionId,
    account: AccountId,
}

impl Setup {
    fn bank(&self) -> Bank {
        let connection = crate::storage::testing::add_connection(&self.path, "item-1", "token");
        let account = crate::storage::testing::add_account(&self.path, connection, "acct-1");
        Bank {
            connection,
            account,
        }
    }

    /// Applies one provider update that adds `added` to `bank`'s account.
    fn sync(&self, bank: &Bank, added: Vec<crate::plaid::Transaction>) {
        let from = crate::storage::testing::connection(&self.path, bank.connection).cursor;
        let changes = crate::plaid::Changes {
            added,
            modified: vec![],
            removed: vec![],
            skipped: crate::plaid::Skipped::default(),
            cursor: format!("{from}+"),
            history: crate::plaid::History::Complete,
        };
        self.database
            .apply_changes(bank.connection, "item-1".to_owned(), from, changes, now())
            .blocking_recv()
            .unwrap()
            .unwrap();
    }

    /// The count and the total, in cents, of the counted set.
    fn counted(&self) -> (i64, i64) {
        rusqlite::Connection::open(&self.path)
            .unwrap()
            .query_row(
                "SELECT count(*), coalesce(sum(amount), 0) FROM counted_transactions",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap()
    }

    /// Every link as (transaction, provider connection, file import), in the order stored.
    fn all_links(&self) -> Vec<(i64, Option<i64>, Option<i64>)> {
        let conn = rusqlite::Connection::open(&self.path).unwrap();
        let mut statement = conn
            .prepare(
                "SELECT transaction_id, provider_connection_id, file_import_id FROM transaction_links ORDER BY id",
            )
            .unwrap();
        statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }
}

fn provider(
    id: &str,
    amount: i64,
    date: &str,
    description: &str,
    pending: bool,
) -> crate::plaid::Transaction {
    crate::plaid::Transaction {
        transaction_id: id.to_owned(),
        account_id: "acct-1".to_owned(),
        amount: Cents::new(amount),
        date: date.parse().unwrap(),
        authorized_date: None,
        description: BankText::new(description.to_owned()),
        pending,
        pending_transaction_id: None,
    }
}

#[test]
fn a_file_after_a_sync_links_each_row_to_the_transaction_held_and_adds_none() {
    let setup = setup();
    let bank = setup.bank();
    setup.sync(
        &bank,
        vec![
            provider("p-1", 645, "2026-12-01", "SQ *COFFEE", false),
            provider("p-2", -250_000, "2026-12-02", "PAYROLL", false),
        ],
    );
    let coffee = crate::storage::testing::add_spending_category(&setup.path, "Test coffee");
    let classified = crate::storage::testing::classify(&setup.path, TransactionId(1), coffee);
    let before = setup.counted();
    let imported = setup
        .import(
            bank.account,
            Format::Ofx,
            vec![
                row(Some("F-1"), 645, "2026-12-01", "COFFEE SHOP 12"),
                row(Some("F-2"), -250_000, "2026-12-02", "DIRECT DEP PAYROLL"),
            ],
        )
        .unwrap();
    assert_eq!((imported.added, imported.linked), (0, 2));
    assert_eq!(setup.counted(), before, "every total is unchanged");
    let stored = transactions(path(&setup));
    assert_eq!(stored.len(), 2);
    assert_eq!(
        (stored[0].category, stored[0].category_set_by),
        (Some(coffee), Some(classified)),
        "the transaction held keeps its category"
    );
    assert_eq!(stored[0].description, "SQ *COFFEE", "bank facts are kept");
    assert_eq!(
        setup.all_links(),
        [
            (1, Some(bank.connection.0), None),
            (2, Some(bank.connection.0), None),
            (1, None, Some(imported.import.0)),
            (2, None, Some(imported.import.0)),
        ]
    );
    assert_eq!(
        file_links(path(&setup))
            .into_iter()
            .map(|link| link.identifier)
            .collect::<Vec<_>>(),
        [Some("F-1".to_owned()), Some("F-2".to_owned())],
        "the link stores the bank's identifier beside the provider's"
    );
}

#[test]
fn a_link_is_journaled_in_the_import_batch_and_the_transaction_held_gets_no_new_entry() {
    let setup = setup();
    let bank = setup.bank();
    setup.sync(
        &bank,
        vec![provider("p-1", 645, "2026-12-01", "COFFEE", false)],
    );
    setup
        .import(
            bank.account,
            Format::Csv,
            vec![row(None, 645, "2026-12-01", "COFFEE")],
        )
        .unwrap();
    let import_batch = i64::try_from(batches(path(&setup)).len()).unwrap();
    let journal: Vec<_> = entries(path(&setup))
        .into_iter()
        .filter(|entry| entry.batch == import_batch)
        .map(|entry| {
            (
                entry.record.0,
                serde_json::from_str::<serde_json::Value>(&entry.new.unwrap()).unwrap(),
            )
        })
        .collect();
    assert_eq!(
        journal,
        [
            (
                "file_import_id",
                serde_json::json!({"account": bank.account.0, "file_name": "march.ofx", "format": "csv", "imported_at": now().as_millisecond(), "excluded": false})
            ),
            (
                "transaction_link_id",
                serde_json::json!({"transaction": 1, "file_import": 1, "source_identifier": null})
            ),
        ]
    );
}

#[test]
fn matching_is_by_count_so_two_real_purchases_stay_two() {
    let setup = setup();
    let bank = setup.bank();
    setup.sync(
        &bank,
        vec![provider("p-1", 400, "2026-12-01", "BUS", false)],
    );
    let imported = setup
        .import(
            bank.account,
            Format::Csv,
            vec![
                row(None, 400, "2026-12-01", "BUS"),
                row(None, 400, "2026-12-01", "BUS"),
            ],
        )
        .unwrap();
    assert_eq!((imported.added, imported.linked), (1, 1));
    assert_eq!(setup.counted(), (2, 800));
    assert_eq!(
        setup.all_links(),
        [
            (1, Some(bank.connection.0), None),
            (1, None, Some(1)),
            (2, None, Some(1)),
        ],
        "a transaction is never linked to a second copy from one source"
    );
}

#[test]
fn a_file_with_fewer_copies_links_the_oldest_and_leaves_the_rest_as_they_are() {
    let setup = setup();
    let bank = setup.bank();
    setup.sync(
        &bank,
        vec![
            provider("p-1", 400, "2026-12-01", "BUS", false),
            provider("p-2", 400, "2026-12-01", "BUS", false),
        ],
    );
    let imported = setup
        .import(
            bank.account,
            Format::Csv,
            vec![row(None, 400, "2026-12-01", "BUS")],
        )
        .unwrap();
    assert_eq!((imported.added, imported.linked), (0, 1));
    assert_eq!(setup.counted(), (2, 800));
    assert_eq!(setup.all_links()[2], (1, None, Some(1)));
}

#[test]
fn a_row_is_matched_only_by_equal_signed_amount_equal_posted_date_and_the_same_account() {
    let setup = setup();
    let bank = setup.bank();
    setup.sync(
        &bank,
        vec![provider("p-1", 645, "2026-12-01", "COFFEE", false)],
    );
    let other = setup
        .import(
            setup.account,
            Format::Csv,
            vec![row(None, 645, "2026-12-01", "COFFEE")],
        )
        .unwrap();
    let imported = setup
        .import(
            bank.account,
            Format::Csv,
            vec![
                row(None, -645, "2026-12-01", "COFFEE REFUND"),
                row(None, 646, "2026-12-01", "COFFEE"),
                row(None, 645, "2026-12-02", "COFFEE"),
            ],
        )
        .unwrap();
    assert_eq!(
        (other.added, other.linked),
        (1, 0),
        "another account is never matched"
    );
    assert_eq!((imported.added, imported.linked), (3, 0));
    assert_eq!(transactions(path(&setup)).len(), 5);
}

#[test]
fn a_pending_transaction_is_never_matched() {
    let setup = setup();
    let bank = setup.bank();
    setup.sync(
        &bank,
        vec![provider("p-1", 645, "2026-12-01", "COFFEE", true)],
    );
    let imported = setup
        .import(
            bank.account,
            Format::Csv,
            vec![row(None, 645, "2026-12-01", "COFFEE")],
        )
        .unwrap();
    assert_eq!((imported.added, imported.linked), (1, 0));
    assert_eq!(setup.counted(), (1, 645));
}

#[test]
fn a_transaction_marked_as_a_duplicate_is_never_matched() {
    let setup = setup();
    let first = setup
        .import(
            setup.account,
            Format::Csv,
            vec![row(None, 645, "2026-12-01", "COFFEE")],
        )
        .unwrap();
    let second = setup
        .import(
            setup.account,
            Format::Csv,
            vec![row(None, 999, "2026-12-01", "OTHER")],
        )
        .unwrap();
    assert_eq!((first.added, second.added), (1, 1));
    rusqlite::Connection::open(&setup.path)
        .unwrap()
        .execute_batch("UPDATE transactions SET duplicate_of_id = 2 WHERE id = 1")
        .unwrap();
    let third = setup
        .import(
            setup.account,
            Format::Csv,
            vec![row(None, 645, "2026-12-01", "COFFEE")],
        )
        .unwrap();
    assert_eq!((third.added, third.linked), (1, 0));
}

#[test]
fn a_transaction_with_no_live_link_is_linked_by_a_later_file_and_counted_again() {
    let setup = setup();
    let first = setup
        .import(
            setup.account,
            Format::Csv,
            vec![row(None, 645, "2026-12-01", "COFFEE")],
        )
        .unwrap();
    setup.exclude(first.import).unwrap();
    assert_eq!(setup.counted(), (0, 0));
    let again = setup
        .import(
            setup.account,
            Format::Csv,
            vec![row(None, 645, "2026-12-01", "COFFEE")],
        )
        .unwrap();
    assert_eq!((again.added, again.linked), (0, 1));
    assert_eq!(setup.counted(), (1, 645));
    assert_eq!(transactions(path(&setup)).len(), 1);
}

#[test]
fn excluding_a_file_that_overlaps_a_sync_leaves_every_total_as_the_sync_alone_gave_it() {
    let setup = setup();
    let bank = setup.bank();
    setup.sync(
        &bank,
        vec![
            provider("p-1", 645, "2026-12-01", "COFFEE", false),
            provider("p-2", 1200, "2026-12-03", "LUNCH", false),
        ],
    );
    let after_sync = setup.counted();
    let imported = setup
        .import(
            bank.account,
            Format::Ofx,
            vec![
                row(Some("F-1"), 645, "2026-12-01", "COFFEE"),
                row(Some("F-2"), 1200, "2026-12-03", "LUNCH"),
                row(Some("F-3"), 3000, "2026-12-04", "BOOKS"),
            ],
        )
        .unwrap();
    assert_eq!((imported.added, imported.linked), (1, 2));
    assert_eq!(setup.counted(), (3, 4845));
    setup.exclude(imported.import).unwrap();
    assert_eq!(setup.counted(), after_sync);
}

#[test]
fn a_linked_transaction_with_no_category_takes_the_category_of_the_rule_it_matches() {
    let setup = setup();
    let first = setup
        .import(
            setup.account,
            Format::Csv,
            vec![row(None, 645, "2026-12-01", "STARBUCKS 12")],
        )
        .unwrap();
    setup.exclude(first.import).unwrap();
    let coffee = crate::storage::testing::add_spending_category(&setup.path, "Test coffee");
    let rule = crate::storage::testing::add_rule(&setup.path, "starbucks", coffee);
    let again = setup
        .import(
            setup.account,
            Format::Csv,
            vec![row(None, 645, "2026-12-01", "STARBUCKS 12")],
        )
        .unwrap();
    assert_eq!(again.linked, 1);
    let stored = &transactions(path(&setup))[0];
    assert_eq!(
        (stored.category, stored.category_set_by_rule),
        (Some(coffee), Some(rule))
    );
}

/// How many rows of each (amount, day) a source reports.
type Counts = std::collections::BTreeMap<(i64, u8), usize>;

fn tally(rows: &[(i64, u8)]) -> Counts {
    let mut counts = Counts::new();
    for key in rows {
        *counts.entry(*key).or_default() += 1;
    }
    counts
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    /// Files imported and excluded in every order after one sync count each purchase once: for each amount and date, as many transactions are counted as the live source that reports the most of them.
    #[test]
    fn imports_and_exclusions_in_every_order_count_each_purchase_once(
        synced in prop::collection::vec((0_i64..3, 1_u8..3, any::<bool>()), 0..5),
        steps in prop::collection::vec(
            prop_oneof![
                prop::collection::vec((0_i64..3, 1_u8..3), 0..5).prop_map(Ok),
                any::<prop::sample::Index>().prop_map(Err),
            ],
            1..6,
        ),
    ) {
        let setup = setup();
        let bank = setup.bank();
        let added = synced
            .iter()
            .enumerate()
            .map(|(place, (amount, day, pending))| {
                provider(&format!("p-{place}"), 100 + amount, &format!("2026-12-0{day}"), "SHOP", *pending)
            })
            .collect();
        setup.sync(&bank, added);
        let posted: Vec<(i64, u8)> = synced
            .iter()
            .filter(|(_, _, pending)| !pending)
            .map(|(amount, day, _)| (*amount, *day))
            .collect();
        // Each source, the import that is it or none for the sync, what it reports, and whether it is live.
        let mut sources: Vec<(Option<ImportId>, Counts, bool)> = vec![(None, tally(&posted), true)];
        for step in steps {
            match step {
                Ok(rows) => {
                    let file = rows
                        .iter()
                        .map(|(amount, day)| row(None, 100 + amount, &format!("2026-12-0{day}"), "SHOP"))
                        .collect();
                    let imported = setup.import(bank.account, Format::Csv, file).unwrap();
                    prop_assert_eq!(imported.added + imported.linked, rows.len());
                    sources.push((Some(imported.import), tally(&rows), true));
                }
                Err(chosen) => {
                    let imports = sources.len() - 1;
                    if imports > 0 {
                        let source = &mut sources[1 + chosen.index(imports)];
                        setup.exclude(source.0.unwrap()).unwrap();
                        source.2 = false;
                    }
                }
            }
            let mut expected = Counts::new();
            for (_, counts, _) in sources.iter().filter(|source| source.2) {
                for (key, count) in counts {
                    let most = expected.entry(*key).or_default();
                    *most = (*most).max(*count);
                }
            }
            let mut counted = Counts::new();
            for transaction in transactions(path(&setup)).into_iter().filter(|transaction| transaction.counted) {
                let day: u8 = transaction.posted_date[8..].parse().unwrap();
                *counted.entry((transaction.amount - 100, day)).or_default() += 1;
            }
            prop_assert_eq!(counted, expected);
        }
        let pending_links: i64 = rusqlite::Connection::open(&setup.path)
            .unwrap()
            .query_row(
                "SELECT count(*) FROM transaction_links JOIN transactions ON transactions.id = transaction_id
                 WHERE state = 'pending' AND file_import_id IS NOT NULL",
                [],
                |row| row.get(0),
            )
            .unwrap();
        prop_assert_eq!(pending_links, 0, "a pending transaction is never matched");
    }
}

#[test]
fn the_match_query_reads_the_index_of_matching_across_sources() {
    let setup = setup();
    let conn = rusqlite::Connection::open(&setup.path).unwrap();
    let plan: Vec<String> = conn
        .prepare(&format!("EXPLAIN QUERY PLAN {}", super::MATCH))
        .unwrap()
        .query_map(rusqlite::params![1, 645, "2026-12-01", 1], |row| row.get(3))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert!(
        plan.iter()
            .any(|step| step.contains("USING INDEX transactions_by_match")),
        "{plan:?}"
    );
}
