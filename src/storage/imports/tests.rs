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
            added: 2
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
fn each_import_is_its_own_source() {
    let setup = setup();
    let rows = || vec![row(Some("F-1"), 1234, "2026-12-01", "COFFEE")];
    let first = setup.import(setup.account, Format::Ofx, rows()).unwrap();
    let second = setup.import(setup.account, Format::Ofx, rows()).unwrap();
    assert_eq!((first.import, second.import), (ImportId(1), ImportId(2)));
    let links = file_links(path(&setup));
    assert_eq!(
        links
            .iter()
            .map(|link| (link.import, link.transaction))
            .collect::<Vec<_>>(),
        [
            (ImportId(1), TransactionId(1)),
            (ImportId(2), TransactionId(2))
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

/// Each transaction's row as replaying the journal of its import gives it, and the import that supplied it.
fn replay(path: &Path) -> Vec<(serde_json::Value, i64)> {
    let mut rows = std::collections::BTreeMap::new();
    for entry in entries(path) {
        let Some(new) = entry.new.as_deref() else {
            continue;
        };
        let new: serde_json::Value = serde_json::from_str(new).unwrap();
        match entry.record {
            ("transaction_id", id) => {
                rows.insert(id, (new, 0));
            }
            ("transaction_link_id", _) => {
                let transaction = new["transaction"].as_i64().unwrap();
                rows.get_mut(&transaction).unwrap().1 = new["file_import"].as_i64().unwrap();
            }
            _ => {}
        }
    }
    rows.into_values().collect()
}

fn stored(path: &Path) -> Vec<(serde_json::Value, i64)> {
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
            let link = links
                .iter()
                .find(|link| link.transaction == row.id)
                .unwrap();
            (value, link.import.0)
        })
        .collect()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(32))]

    #[test]
    fn every_imported_transaction_and_link_has_its_journal_entry(
        files in prop::collection::vec(
            (any::<bool>(), prop::collection::vec((0_u8..6, -500_i64..500, 1_u8..9), 0..6)),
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
