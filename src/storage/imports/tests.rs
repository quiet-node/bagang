use super::{Format, ImportId, Imported, ImportedRow};
use crate::bank_text::BankText;
use crate::money::Cents;
use crate::storage::testing::{
    StoredFileLink, batches, entries, file_imports, file_links, transactions,
};
use crate::storage::{
    AccountId, Actor, Applied, DATABASE_FILE, Database, Mode, NewBatch, Opened, Operation,
    StorageError, TransactionId, open,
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
        .read(|reader| reader.history(&crate::storage::HistoryFilter::default(), None, 100))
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
    #![proptest_config(crate::proptest_cases::config(32))]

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
    /// The provider's identifier of the connection.
    item: String,
}

impl Setup {
    fn bank(&self) -> Bank {
        let connection = crate::storage::testing::add_connection(&self.path, "item-1", "token");
        let account = crate::storage::testing::add_account(&self.path, connection, "acct-1");
        Bank {
            connection,
            account,
            item: "item-1".to_owned(),
        }
    }

    /// Removes `bank`'s connection at the owner's command, then connects the bank again as the provider's connection `item`, reopening its account (ADR-0013 decision 13).
    fn reconnect(&self, bank: &Bank, item: &str) -> Bank {
        assert!(
            self.database
                .remove_connection(bank.connection, now())
                .blocking_recv()
                .unwrap()
                .unwrap()
        );
        rusqlite::Connection::open(&self.path)
            .unwrap()
            .execute(
                "UPDATE accounts SET institution = 'Test bank', last_four = '1111' WHERE id = ?1",
                [bank.account.0],
            )
            .unwrap();
        let new = crate::storage::NewSignIn {
            kind: crate::storage::SignInKind::Connect,
            link_token: crate::secret::Secret::new("link-token".to_owned()),
            url: crate::secret::Secret::new("https://hosted.plaid.example/link".to_owned()),
            expires_at: now(),
            now: now(),
        };
        let (session, _) = self
            .database
            .start_sign_in(new)
            .blocking_recv()
            .unwrap()
            .unwrap();
        let held = crate::storage::HeldConnection {
            access_token: crate::secret::Secret::new("token".to_owned()),
            provider_item: item.to_owned(),
        };
        assert!(
            self.database
                .sign_in_answered(session.id, held)
                .blocking_recv()
                .unwrap()
                .unwrap()
        );
        let account = crate::storage::NewAccount {
            provider_account: "acct-1".to_owned(),
            name: "Checking".to_owned(),
            institution: Some("Test bank".to_owned()),
            last_four: Some("1111".to_owned()),
            reopen: Some(bank.account),
        };
        let connected = self
            .database
            .finish_connect(
                session.id,
                crate::plaid::Environment::Sandbox,
                vec![account],
                now(),
            )
            .blocking_recv()
            .unwrap()
            .unwrap();
        assert_eq!(connected.accounts, [bank.account]);
        Bank {
            connection: connected.connection,
            account: bank.account,
            item: item.to_owned(),
        }
    }

    /// Applies one provider update that adds `added` to `bank`'s account.
    fn sync(&self, bank: &Bank, added: Vec<crate::plaid::Transaction>) -> Applied {
        self.provider_update(bank, added, &[])
    }

    /// Applies one provider update that adds `added` to `bank`'s account and removes the transactions it supplied under `removed`.
    fn provider_update(
        &self,
        bank: &Bank,
        added: Vec<crate::plaid::Transaction>,
        removed: &[&str],
    ) -> Applied {
        self.provider_changes(bank, added, vec![], removed)
    }

    /// Applies one provider update that adds `added`, sends `modified` again, and removes the transactions it supplied under `removed`.
    fn provider_changes(
        &self,
        bank: &Bank,
        added: Vec<crate::plaid::Transaction>,
        modified: Vec<crate::plaid::Transaction>,
        removed: &[&str],
    ) -> Applied {
        let from = crate::storage::testing::connection(&self.path, bank.connection).cursor;
        let changes = crate::plaid::Changes {
            added,
            modified,
            removed: removed
                .iter()
                .map(|id| crate::plaid::Removed {
                    transaction_id: (*id).to_owned(),
                })
                .collect(),
            skipped: crate::plaid::Skipped::default(),
            refused: Vec::new(),
            cursor: format!("{from}+"),
            history: crate::plaid::History::Complete,
        };
        self.database
            .apply_changes(bank.connection, bank.item.clone(), from, changes, now())
            .blocking_recv()
            .unwrap()
            .unwrap()
    }

    /// Applies one provider update that sends `transaction` again as modified.
    fn resend(&self, bank: &Bank, transaction: crate::plaid::Transaction) {
        let from = crate::storage::testing::connection(&self.path, bank.connection).cursor;
        let changes = crate::plaid::Changes {
            added: vec![],
            modified: vec![transaction],
            removed: vec![],
            skipped: crate::plaid::Skipped::default(),
            refused: Vec::new(),
            cursor: format!("{from}+"),
            history: crate::plaid::History::Complete,
        };
        self.database
            .apply_changes(bank.connection, bank.item.clone(), from, changes, now())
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

// Matching a sync to what is held (ADR-0006 decisions 2 to 7 and 10): a posted transaction a provider update supplies under an identifier the connection never sent is linked to a transaction already held that it matches, not added.

/// A posted provider transaction that replaces the pending one the provider sent under `pending_id`.
fn replacing(
    id: &str,
    pending_id: &str,
    amount: i64,
    date: &str,
    description: &str,
) -> crate::plaid::Transaction {
    crate::plaid::Transaction {
        pending_transaction_id: Some(pending_id.to_owned()),
        ..provider(id, amount, date, description, false)
    }
}

/// The source identifier of each provider link, in the order stored.
fn provider_identifiers(path: &Path) -> Vec<(i64, String)> {
    let conn = rusqlite::Connection::open(path).unwrap();
    let mut statement = conn
        .prepare(
            "SELECT transaction_id, source_identifier FROM transaction_links
             WHERE provider_connection_id IS NOT NULL ORDER BY id",
        )
        .unwrap();
    statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

#[test]
fn a_sync_after_a_file_links_each_posted_transaction_to_the_one_held_and_adds_none() {
    let setup = setup();
    let bank = setup.bank();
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
    let coffee = crate::storage::testing::add_spending_category(&setup.path, "Test coffee");
    let classified = crate::storage::testing::classify(&setup.path, TransactionId(1), coffee);
    let before = setup.counted();
    let applied = setup.sync(
        &bank,
        vec![
            provider("p-1", 645, "2026-12-01", "SQ *COFFEE", false),
            provider("p-2", -250_000, "2026-12-02", "PAYROLL", false),
        ],
    );
    assert_eq!((applied.added, applied.linked), (0, 2));
    assert_eq!(setup.counted(), before, "every total is unchanged");
    let stored = transactions(path(&setup));
    assert_eq!(stored.len(), 2);
    assert_eq!(
        (stored[0].category, stored[0].category_set_by),
        (Some(coffee), Some(classified)),
        "the transaction held keeps its category"
    );
    assert_eq!(
        stored[0].description, "COFFEE SHOP 12",
        "bank facts are kept"
    );
    assert_eq!(
        setup.all_links(),
        [
            (1, None, Some(imported.import.0)),
            (2, None, Some(imported.import.0)),
            (1, Some(bank.connection.0), None),
            (2, Some(bank.connection.0), None),
        ]
    );
    assert_eq!(
        provider_identifiers(path(&setup)),
        [(1, "p-1".to_owned()), (2, "p-2".to_owned())],
        "the link stores the provider's identifier beside the bank's"
    );
    let again = setup.sync(
        &bank,
        vec![provider("p-1", 645, "2026-12-01", "SQ *COFFEE SHOP", false)],
    );
    assert_eq!(
        (again.added, again.linked, again.updated),
        (0, 0, 1),
        "a later update from the provider finds the transaction through its link"
    );
}

#[test]
fn a_transaction_the_provider_sends_first_as_modified_is_matched_like_an_added_one() {
    let setup = setup();
    let bank = setup.bank();
    setup
        .import(
            bank.account,
            Format::Csv,
            vec![row(None, 645, "2026-12-01", "COFFEE")],
        )
        .unwrap();
    let from = crate::storage::testing::connection(&setup.path, bank.connection).cursor;
    let changes = crate::plaid::Changes {
        added: vec![],
        modified: vec![provider("p-1", 645, "2026-12-01", "COFFEE", false)],
        removed: vec![],
        skipped: crate::plaid::Skipped::default(),
        refused: Vec::new(),
        cursor: format!("{from}+"),
        history: crate::plaid::History::Complete,
    };
    let applied = setup
        .database
        .apply_changes(bank.connection, "item-1".to_owned(), from, changes, now())
        .blocking_recv()
        .unwrap()
        .unwrap();
    assert_eq!((applied.added, applied.linked), (0, 1));
    assert_eq!(transactions(path(&setup)).len(), 1);
}

#[test]
fn a_sync_link_is_journaled_in_the_sync_batch_and_the_transaction_held_gets_no_new_entry() {
    let setup = setup();
    let bank = setup.bank();
    setup
        .import(
            bank.account,
            Format::Csv,
            vec![row(None, 645, "2026-12-01", "COFFEE")],
        )
        .unwrap();
    let applied = setup.sync(
        &bank,
        vec![provider("p-1", 645, "2026-12-01", "COFFEE", false)],
    );
    let batch = applied.batch.unwrap();
    let journal: Vec<_> = entries(path(&setup))
        .into_iter()
        .filter(|entry| entry.batch == batch.0)
        .map(|entry| {
            (
                entry.record.0,
                serde_json::from_str::<serde_json::Value>(&entry.new.unwrap()).unwrap(),
            )
        })
        .collect();
    assert_eq!(
        journal,
        [(
            "transaction_link_id",
            serde_json::json!({"transaction": 1, "provider_connection": bank.connection.0, "source_identifier": "p-1"})
        )]
    );
}

#[test]
fn a_sync_matches_by_count_so_two_real_purchases_stay_two() {
    let setup = setup();
    let bank = setup.bank();
    setup
        .import(
            bank.account,
            Format::Csv,
            vec![row(None, 400, "2026-12-01", "BUS")],
        )
        .unwrap();
    let applied = setup.sync(
        &bank,
        vec![
            provider("p-1", 400, "2026-12-01", "BUS", false),
            provider("p-2", 400, "2026-12-01", "BUS", false),
        ],
    );
    assert_eq!((applied.added, applied.linked), (1, 1));
    assert_eq!(setup.counted(), (2, 800));
    assert_eq!(
        setup.all_links(),
        [
            (1, None, Some(1)),
            (1, Some(bank.connection.0), None),
            (2, Some(bank.connection.0), None),
        ],
        "a transaction is never linked to a second copy from one connection"
    );
}

#[test]
fn a_sync_matches_only_a_posted_transaction_of_equal_signed_amount_and_posted_date_in_its_account()
{
    let setup = setup();
    let bank = setup.bank();
    setup
        .import(
            setup.account,
            Format::Csv,
            vec![row(None, 700, "2026-12-05", "BOOKS")],
        )
        .unwrap();
    setup
        .import(
            bank.account,
            Format::Csv,
            vec![row(None, 645, "2026-12-01", "COFFEE")],
        )
        .unwrap();
    let applied = setup.sync(
        &bank,
        vec![
            provider("p-1", -645, "2026-12-01", "COFFEE REFUND", false),
            provider("p-2", 646, "2026-12-01", "COFFEE", false),
            provider("p-3", 645, "2026-12-02", "COFFEE", false),
            provider("p-4", 645, "2026-12-01", "COFFEE", true),
            provider("p-5", 700, "2026-12-05", "BOOKS", false),
        ],
    );
    assert_eq!((applied.added, applied.linked), (5, 0));
    assert_eq!(transactions(path(&setup)).len(), 7);
    assert_eq!(
        setup
            .all_links()
            .iter()
            .filter(|link| link.1.is_some())
            .map(|link| link.0)
            .collect::<Vec<_>>(),
        [3, 4, 5, 6, 7],
        "each provider transaction is its own"
    );
}

#[test]
fn a_posted_transaction_that_replaces_a_pending_one_links_to_the_file_row_which_keeps_its_category()
{
    let setup = setup();
    let bank = setup.bank();
    setup
        .import(
            bank.account,
            Format::Csv,
            vec![row(None, 645, "2026-12-01", "COFFEE")],
        )
        .unwrap();
    let coffee = crate::storage::testing::add_spending_category(&setup.path, "Test coffee");
    let lunch = crate::storage::testing::add_spending_category(&setup.path, "Test lunch");
    let classified = crate::storage::testing::classify(&setup.path, TransactionId(1), coffee);
    setup.sync(
        &bank,
        vec![provider("p-0", 645, "2026-11-30", "COFFEE", true)],
    );
    crate::storage::testing::classify(&setup.path, TransactionId(2), lunch);
    let applied = setup.sync(
        &bank,
        vec![replacing("p-1", "p-0", 645, "2026-12-01", "COFFEE")],
    );
    assert_eq!(
        (applied.added, applied.linked, applied.replaced_pending),
        (0, 1, 1)
    );
    let stored = &transactions(path(&setup))[0];
    assert_eq!(stored.replaced_pending, Some(TransactionId(2)));
    assert_eq!(
        (stored.category, stored.category_set_by),
        (Some(coffee), Some(classified))
    );
}

#[test]
fn a_file_row_with_no_category_that_a_replacing_posted_transaction_links_takes_the_pending_category()
 {
    let setup = setup();
    let bank = setup.bank();
    setup
        .import(
            bank.account,
            Format::Csv,
            vec![row(None, 645, "2026-12-01", "COFFEE")],
        )
        .unwrap();
    setup.sync(
        &bank,
        vec![provider("p-0", 645, "2026-11-30", "COFFEE", true)],
    );
    let coffee = crate::storage::testing::add_spending_category(&setup.path, "Test coffee");
    let classified = crate::storage::testing::classify(&setup.path, TransactionId(2), coffee);
    setup.sync(
        &bank,
        vec![replacing("p-1", "p-0", 645, "2026-12-01", "COFFEE")],
    );
    let stored = &transactions(path(&setup))[0];
    assert_eq!(stored.replaced_pending, Some(TransactionId(2)));
    assert_eq!(
        (stored.category, stored.category_set_by),
        (Some(coffee), Some(classified))
    );
}

#[test]
fn a_transaction_a_sync_links_with_no_category_takes_the_category_of_the_rule_it_matches() {
    let setup = setup();
    let bank = setup.bank();
    setup
        .import(
            bank.account,
            Format::Csv,
            vec![row(None, 645, "2026-12-01", "STARBUCKS 12")],
        )
        .unwrap();
    let coffee = crate::storage::testing::add_spending_category(&setup.path, "Test coffee");
    let rule = crate::storage::testing::add_rule(&setup.path, "starbucks", coffee);
    let applied = setup.sync(
        &bank,
        vec![provider("p-1", 645, "2026-12-01", "STARBUCKS 12", false)],
    );
    assert_eq!(applied.linked, 1);
    let stored = &transactions(path(&setup))[0];
    assert_eq!(
        (stored.category, stored.category_set_by_rule),
        (Some(coffee), Some(rule))
    );
}

#[test]
fn a_sync_that_links_a_file_row_keeps_it_counted_once_the_file_is_excluded() {
    let setup = setup();
    let bank = setup.bank();
    let imported = setup
        .import(
            bank.account,
            Format::Csv,
            vec![row(None, 645, "2026-12-01", "COFFEE")],
        )
        .unwrap();
    let applied = setup.sync(
        &bank,
        vec![provider("p-1", 645, "2026-12-01", "COFFEE", false)],
    );
    assert_eq!(applied.linked, 1);
    setup.exclude(imported.import).unwrap();
    assert_eq!(
        setup.counted(),
        (1, 645),
        "the sync still reports the transaction"
    );
}

// Ranking (ADR-0006 decisions 2 and 6, ADR-0023 decision 29): among the candidates, one that a live source still reports is taken first, then the oldest.

#[test]
fn a_file_after_a_provider_removal_links_the_copy_the_provider_still_reports() {
    let setup = setup();
    let bank = setup.bank();
    setup.sync(
        &bank,
        vec![
            provider("p-1", 400, "2026-12-01", "BUS", false),
            provider("p-2", 400, "2026-12-01", "BUS", false),
        ],
    );
    setup.provider_update(&bank, vec![], &["p-1"]);
    assert_eq!(setup.counted(), (1, 400));
    let imported = setup
        .import(
            bank.account,
            Format::Csv,
            vec![row(None, 400, "2026-12-01", "BUS")],
        )
        .unwrap();
    assert_eq!((imported.added, imported.linked), (0, 1));
    assert_eq!(setup.counted(), (1, 400), "the purchase is counted once");
    assert_eq!(setup.all_links()[2], (2, None, Some(imported.import.0)));
}

#[test]
fn a_sync_links_the_copy_a_live_source_still_reports_before_an_older_one() {
    let setup = setup();
    let bank = setup.bank();
    let first = setup
        .import(
            bank.account,
            Format::Csv,
            vec![row(None, 400, "2026-12-01", "BUS")],
        )
        .unwrap();
    setup.exclude(first.import).unwrap();
    setup
        .import(
            bank.account,
            Format::Csv,
            vec![row(None, 401, "2026-12-01", "BUS")],
        )
        .unwrap();
    // No order of operations leaves an older copy with no live link beside a newer one a file still reports, so the second copy's amount is written directly to check the ranking of the sync's query.
    rusqlite::Connection::open(&setup.path)
        .unwrap()
        .execute_batch("UPDATE transactions SET amount = 400 WHERE id = 2")
        .unwrap();
    assert_eq!(setup.counted(), (1, 400));
    let applied = setup.sync(
        &bank,
        vec![provider("p-1", 400, "2026-12-01", "BUS", false)],
    );
    assert_eq!((applied.added, applied.linked), (0, 1));
    assert_eq!(setup.counted(), (1, 400), "the purchase is counted once");
    assert_eq!(setup.all_links()[2], (2, Some(bank.connection.0), None));
}

// Removals (ADR-0006 decisions 6 and 11, ADR-0023 decisions 18 and 29): the copies of one purchase that each source reports stay nested, so as many are counted as the live source that reports the most of them.

/// Each provider link as (transaction, identifier, live), in the order stored.
fn provider_links(path: &Path) -> Vec<(i64, String, bool)> {
    let conn = rusqlite::Connection::open(path).unwrap();
    let mut statement = conn
        .prepare(
            "SELECT transaction_id, source_identifier, removed_at IS NULL FROM transaction_links
             WHERE provider_connection_id IS NOT NULL ORDER BY id",
        )
        .unwrap();
    statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

#[test]
fn a_provider_removal_after_a_file_linked_its_copy_moves_the_provider_s_other_link_to_it() {
    let setup = setup();
    let bank = setup.bank();
    setup.sync(
        &bank,
        vec![
            provider("p-1", 400, "2026-12-01", "BUS", false),
            provider("p-2", 400, "2026-12-01", "BUS", false),
        ],
    );
    setup
        .import(
            bank.account,
            Format::Csv,
            vec![row(None, 400, "2026-12-01", "BUS")],
        )
        .unwrap();
    let applied = setup.provider_update(&bank, vec![], &["p-1"]);
    assert_eq!(applied.removed, 1);
    assert_eq!(setup.counted(), (1, 400), "the purchase is counted once");
    let counted: Vec<bool> = transactions(path(&setup))
        .iter()
        .map(|transaction| transaction.counted)
        .collect();
    assert_eq!(counted, [true, false], "the copy the file reports stays");
    assert_eq!(
        provider_links(path(&setup)),
        [
            (1, "p-1".to_owned(), false),
            (2, "p-2".to_owned(), false),
            (1, "p-2".to_owned(), true),
        ]
    );
}

/// A category and the batch that set it.
type SetCategory = (Option<i64>, Option<crate::storage::BatchId>);

/// Two provider copies of one purchase, a file row linked to the first, each copy classified when `first` or `second` is true, then the provider's removal of the first. Returns the category each classification set, then the category of each copy and whether it is counted.
fn classify_then_remove(first: bool, second: bool) -> (Vec<SetCategory>, Vec<(SetCategory, bool)>) {
    let setup = setup();
    let bank = setup.bank();
    setup.sync(
        &bank,
        vec![
            provider("p-1", 400, "2026-12-01", "BUS", false),
            provider("p-2", 400, "2026-12-01", "BUS", false),
        ],
    );
    setup
        .import(
            bank.account,
            Format::Csv,
            vec![row(None, 400, "2026-12-01", "BUS")],
        )
        .unwrap();
    let mut set = Vec::new();
    for (transaction, classified, name) in [(1, first, "Test taxi"), (2, second, "Test bus")] {
        if classified {
            let category = crate::storage::testing::add_spending_category(&setup.path, name);
            let batch = crate::storage::testing::classify(
                &setup.path,
                TransactionId(transaction),
                category,
            );
            set.push((Some(category), Some(batch)));
        }
    }
    setup.provider_update(&bank, vec![], &["p-1"]);
    let copies = transactions(path(&setup))
        .into_iter()
        .map(|transaction| {
            (
                (transaction.category, transaction.category_set_by),
                transaction.counted,
            )
        })
        .collect();
    (set, copies)
}

#[test]
fn a_moved_link_gives_the_copy_that_stays_the_category_of_the_other_only_when_it_has_none() {
    let (set, copies) = classify_then_remove(false, true);
    assert_eq!(
        copies,
        [(set[0], true), (set[0], false)],
        "the copy that stays takes the category with the batch that set it"
    );
    let (set, copies) = classify_then_remove(true, true);
    assert_eq!(
        copies,
        [(set[0], true), (set[1], false)],
        "the copy that stays keeps its own category"
    );
    let (_, copies) = classify_then_remove(false, false);
    assert_eq!(copies, [((None, None), true), ((None, None), false)]);
}

#[test]
fn a_new_provider_copy_after_a_file_linked_the_one_the_provider_removed_is_linked_to_it() {
    let setup = setup();
    let bank = setup.bank();
    setup.sync(
        &bank,
        vec![provider("p-1", 400, "2026-12-01", "BUS", false)],
    );
    setup.provider_update(&bank, vec![], &["p-1"]);
    setup
        .import(
            bank.account,
            Format::Csv,
            vec![row(None, 400, "2026-12-01", "BUS")],
        )
        .unwrap();
    let applied = setup.sync(
        &bank,
        vec![provider("p-2", 400, "2026-12-01", "BUS", false)],
    );
    assert_eq!((applied.added, applied.linked), (0, 1));
    assert_eq!(setup.counted(), (1, 400), "the purchase is counted once");
    assert_eq!(
        provider_links(path(&setup)),
        [(1, "p-1".to_owned(), false), (1, "p-2".to_owned(), true)]
    );
}

/// A file row that a sync then links as `p-1`, classified, and the category with the batch that set it.
fn classified_file_row_a_sync_linked(setup: &Setup, bank: &Bank) -> SetCategory {
    setup
        .import(
            bank.account,
            Format::Csv,
            vec![row(None, 400, "2026-12-01", "BUS")],
        )
        .unwrap();
    setup.sync(bank, vec![provider("p-1", 400, "2026-12-01", "BUS", false)]);
    let category = crate::storage::testing::add_spending_category(&setup.path, "Test bus");
    let batch = crate::storage::testing::classify(&setup.path, TransactionId(1), category);
    (Some(category), Some(batch))
}

#[test]
fn a_new_provider_copy_after_the_provider_removed_the_file_row_it_linked_is_linked_to_it() {
    let setup = setup();
    let bank = setup.bank();
    let set = classified_file_row_a_sync_linked(&setup, &bank);
    setup.provider_update(&bank, vec![], &["p-1"]);
    let applied = setup.sync(
        &bank,
        vec![provider("p-2", 400, "2026-12-01", "BUS", false)],
    );
    assert_eq!((applied.added, applied.linked), (0, 1));
    assert_eq!(setup.counted(), (1, 400), "the purchase is counted once");
    let stored = transactions(path(&setup));
    assert_eq!(stored.len(), 1);
    assert_eq!(
        (stored[0].category, stored[0].category_set_by),
        set,
        "it keeps its category"
    );
}

#[test]
fn a_file_row_a_sync_linked_that_the_provider_sends_again_under_a_new_identifier_in_one_update_is_counted_once_with_its_category()
 {
    let setup = setup();
    let bank = setup.bank();
    let set = classified_file_row_a_sync_linked(&setup, &bank);
    let applied = setup.provider_update(
        &bank,
        vec![provider("p-2", 400, "2026-12-01", "BUS", false)],
        &["p-1"],
    );
    assert_eq!(
        (applied.added, applied.linked, applied.removed),
        (0, 1, 1),
        "the removal ends the old link first, so the new identifier links to the row and no new transaction is added"
    );
    assert_eq!(setup.counted(), (1, 400), "the purchase is counted once");
    let copies: Vec<(SetCategory, bool)> = transactions(path(&setup))
        .into_iter()
        .map(|stored| ((stored.category, stored.category_set_by), stored.counted))
        .collect();
    assert_eq!(copies, [(set, true)], "the counted copy keeps its category");
    assert_eq!(
        provider_links(path(&setup)),
        [(1, "p-1".to_owned(), false), (1, "p-2".to_owned(), true)]
    );
}

#[test]
fn a_rule_category_given_in_the_update_that_removes_and_sends_the_purchase_again_reaches_the_counted_copy()
 {
    let setup = setup();
    let bank = setup.bank();
    setup
        .import(
            bank.account,
            Format::Csv,
            vec![row(None, 400, "2026-12-01", "BUS")],
        )
        .unwrap();
    setup.sync(
        &bank,
        vec![provider("p-1", 400, "2026-12-01", "BUS", false)],
    );
    let bus = crate::storage::testing::add_spending_category(&setup.path, "Test bus");
    let rule = crate::storage::testing::add_rule(&setup.path, "bus", bus);
    setup.provider_update(
        &bank,
        vec![provider("p-2", 400, "2026-12-01", "BUS", false)],
        &["p-1"],
    );
    assert_eq!(setup.counted(), (1, 400), "the purchase is counted once");
    let copies: Vec<_> = transactions(path(&setup))
        .into_iter()
        .map(|stored| (stored.category, stored.category_set_by_rule, stored.counted))
        .collect();
    assert_eq!(
        copies,
        [(Some(bus), Some(rule), true)],
        "the new identifier links to the row, which the rule classifies in the same update"
    );
}

#[test]
fn a_removed_copy_the_provider_sends_again_links_to_the_copy_a_live_source_still_reports() {
    let setup = setup();
    let bank = setup.bank();
    setup.sync(
        &bank,
        vec![
            provider("p-1", 400, "2026-12-01", "BUS", false),
            provider("p-2", 400, "2026-12-01", "BUS", false),
        ],
    );
    setup.provider_update(&bank, vec![], &["p-1", "p-2"]);
    setup
        .import(
            bank.account,
            Format::Csv,
            vec![row(None, 400, "2026-12-01", "BUS")],
        )
        .unwrap();
    let applied = setup.sync(
        &bank,
        vec![provider("p-2", 400, "2026-12-01", "BUS", false)],
    );
    assert_eq!((applied.added, applied.linked), (0, 1));
    assert_eq!(setup.counted(), (1, 400), "the purchase is counted once");
    assert_eq!(
        provider_links(path(&setup)),
        [
            (1, "p-1".to_owned(), false),
            (2, "p-2".to_owned(), false),
            (1, "p-2".to_owned(), true),
        ]
    );
}

#[test]
fn a_removed_copy_the_provider_sends_again_with_no_other_copy_is_live_again() {
    let setup = setup();
    let bank = setup.bank();
    setup
        .import(
            bank.account,
            Format::Csv,
            vec![row(None, 400, "2026-12-01", "BUS")],
        )
        .unwrap();
    setup.sync(
        &bank,
        vec![provider("p-1", 400, "2026-12-01", "BUS", false)],
    );
    setup.provider_update(&bank, vec![], &["p-1"]);
    let applied = setup.sync(
        &bank,
        vec![provider("p-1", 400, "2026-12-01", "BUS", false)],
    );
    assert_eq!((applied.added, applied.linked, applied.updated), (0, 0, 1));
    assert_eq!(provider_links(path(&setup)), [(1, "p-1".to_owned(), true)]);
}

#[test]
fn a_moved_link_carries_no_category_from_a_copy_another_live_source_keeps_counted() {
    let setup = setup();
    let bank = setup.bank();
    setup.sync(
        &bank,
        vec![
            provider("p-1", 400, "2026-12-01", "BUS", false),
            provider("p-2", 400, "2026-12-01", "BUS", false),
        ],
    );
    let two_rows = vec![
        row(None, 400, "2026-12-01", "BUS"),
        row(None, 400, "2026-12-01", "BUS"),
    ];
    setup.import(bank.account, Format::Csv, two_rows).unwrap();
    setup
        .import(
            bank.account,
            Format::Csv,
            vec![row(None, 400, "2026-12-01", "BUS")],
        )
        .unwrap();
    let category = crate::storage::testing::add_spending_category(&setup.path, "Test bus");
    let batch = crate::storage::testing::classify(&setup.path, TransactionId(2), category);
    setup.provider_update(&bank, vec![], &["p-1"]);
    assert_eq!(setup.counted(), (2, 800), "two real purchases stay two");
    let copies: Vec<(SetCategory, bool)> = transactions(path(&setup))
        .into_iter()
        .map(|stored| ((stored.category, stored.category_set_by), stored.counted))
        .collect();
    assert_eq!(
        copies,
        [((None, None), true), ((Some(category), Some(batch)), true)],
        "the copy the link left is still counted, so its category stays its own"
    );
}

#[test]
fn a_purchase_the_provider_removes_and_sends_again_under_a_new_identifier_in_one_update_keeps_its_category()
 {
    let setup = setup();
    let bank = setup.bank();
    setup.sync(
        &bank,
        vec![provider("p-1", 400, "2026-12-01", "BUS", false)],
    );
    let category = crate::storage::testing::add_spending_category(&setup.path, "Test bus");
    let batch = crate::storage::testing::classify(&setup.path, TransactionId(1), category);
    let applied = setup.provider_update(
        &bank,
        vec![provider("p-2", 400, "2026-12-01", "BUS", false)],
        &["p-1"],
    );
    assert_eq!((applied.added, applied.linked, applied.removed), (0, 1, 1));
    assert_eq!(setup.counted(), (1, 400), "the purchase is counted once");
    let stored = transactions(path(&setup));
    assert_eq!(stored.len(), 1, "no new transaction is added");
    assert_eq!(
        (stored[0].category, stored[0].category_set_by),
        (Some(category), Some(batch)),
        "it keeps its category, as in two separate updates"
    );
    assert_eq!(
        provider_links(path(&setup)),
        [(1, "p-1".to_owned(), false), (1, "p-2".to_owned(), true)]
    );
}

#[test]
fn a_purchase_sent_again_links_the_copy_no_live_source_reports_that_holds_a_category_before_an_older_one()
 {
    let setup = setup();
    let bank = setup.bank();
    setup.sync(
        &bank,
        vec![
            provider("p-1", 400, "2026-12-01", "BUS", false),
            provider("p-2", 400, "2026-12-01", "BUS", false),
        ],
    );
    let category = crate::storage::testing::add_spending_category(&setup.path, "Test bus");
    let batch = crate::storage::testing::classify(&setup.path, TransactionId(2), category);
    setup.provider_update(&bank, vec![], &["p-1"]);
    setup.provider_update(
        &bank,
        vec![provider("p-3", 400, "2026-12-01", "BUS", false)],
        &["p-2"],
    );
    let copies: Vec<(SetCategory, bool)> = transactions(path(&setup))
        .into_iter()
        .map(|stored| ((stored.category, stored.category_set_by), stored.counted))
        .collect();
    assert_eq!(
        copies,
        [((None, None), false), ((Some(category), Some(batch)), true)],
        "the candidate that holds a category is taken before the oldest (ADR-0006 decision 2), so the counted copy holds the category"
    );
}

#[test]
fn a_purchase_sent_again_links_the_oldest_copy_no_live_source_reports_when_none_holds_a_category() {
    let setup = setup();
    let bank = setup.bank();
    setup.sync(
        &bank,
        vec![
            provider("p-1", 400, "2026-12-01", "BUS", false),
            provider("p-2", 400, "2026-12-01", "BUS", false),
        ],
    );
    setup.provider_update(&bank, vec![], &["p-1"]);
    setup.provider_update(
        &bank,
        vec![provider("p-3", 400, "2026-12-01", "BUS", false)],
        &["p-2"],
    );
    assert_eq!(setup.counted(), (1, 400), "the purchase is counted once");
    assert_eq!(
        provider_links(path(&setup)),
        [
            (1, "p-1".to_owned(), false),
            (2, "p-2".to_owned(), false),
            (1, "p-3".to_owned(), true),
        ],
        "the oldest candidate is taken"
    );
}

#[test]
fn a_file_row_links_the_copy_no_live_source_reports_that_holds_a_category_before_an_older_one() {
    let setup = setup();
    let bank = setup.bank();
    setup.sync(
        &bank,
        vec![
            provider("p-1", 400, "2026-12-01", "BUS", false),
            provider("p-2", 400, "2026-12-01", "BUS", false),
        ],
    );
    let category = crate::storage::testing::add_spending_category(&setup.path, "Test bus");
    crate::storage::testing::classify(&setup.path, TransactionId(2), category);
    setup.provider_update(&bank, vec![], &["p-1", "p-2"]);
    let imported = setup
        .import(
            bank.account,
            Format::Csv,
            vec![row(None, 400, "2026-12-01", "BUS")],
        )
        .unwrap();
    assert_eq!((imported.added, imported.linked), (0, 1));
    let counted: Vec<bool> = transactions(path(&setup))
        .into_iter()
        .map(|stored| stored.counted)
        .collect();
    assert_eq!(
        counted,
        [false, true],
        "the row links the copy that holds the category"
    );
}

#[test]
fn an_identifier_one_update_both_adds_and_removes_is_not_stored_live() {
    let setup = setup();
    let bank = setup.bank();
    let applied = setup.provider_update(
        &bank,
        vec![
            provider("t-1", 400, "2026-12-01", "BUS", false),
            provider("t-2", 400, "2026-12-01", "BUS", false),
        ],
        &["t-1"],
    );
    assert_eq!(
        (applied.added, applied.linked, applied.removed),
        (1, 0, 0),
        "the removal wins, and no link of t-1 existed to end"
    );
    assert_eq!(setup.counted(), (1, 400), "only t-2 is counted");
}

#[test]
fn a_held_transaction_one_update_both_modifies_and_removes_ends_removed() {
    let setup = setup();
    let bank = setup.bank();
    setup.sync(
        &bank,
        vec![provider("p-1", 400, "2026-12-01", "BUS", false)],
    );
    let applied = setup.provider_changes(
        &bank,
        vec![],
        vec![provider("p-1", 450, "2026-12-01", "BUS", false)],
        &["p-1"],
    );
    assert_eq!(
        (
            applied.added,
            applied.linked,
            applied.updated,
            applied.removed
        ),
        (0, 0, 0, 1)
    );
    assert_eq!(setup.counted(), (0, 0), "the removal wins");
    assert_eq!(provider_links(path(&setup)), [(1, "p-1".to_owned(), false)]);
    assert_eq!(
        transactions(path(&setup))[0].amount,
        400,
        "the bank facts of a removed transaction are not changed"
    );
}

#[test]
fn a_pending_transaction_one_update_adds_and_removes_is_not_kept_by_its_posted_version() {
    let setup = setup();
    let bank = setup.bank();
    let mut posted = provider("p-2", 400, "2026-12-01", "BUS", false);
    posted.pending_transaction_id = Some("p-1".to_owned());
    let applied = setup.provider_update(
        &bank,
        vec![provider("p-1", 400, "2026-12-01", "BUS", true), posted],
        &["p-1"],
    );
    assert_eq!(
        (applied.added, applied.removed, applied.replaced_pending),
        (1, 0, 0)
    );
    assert_eq!(setup.counted(), (1, 400));
    assert_eq!(
        count(
            &setup.path,
            "SELECT count(*) FROM live_pending_transactions"
        ),
        0,
        "the pending line does not hold the removed pending transaction"
    );
}

/// Two provider copies, `p-1` at 400 and `p-2` at `second`, both on 2026-12-01, and a file row at 400 that links `p-1`'s copy.
fn two_provider_copies_and_a_file_row(setup: &Setup, bank: &Bank, second: i64) {
    setup.sync(
        bank,
        vec![
            provider("p-1", 400, "2026-12-01", "BUS", false),
            provider("p-2", second, "2026-12-01", "BUS", false),
        ],
    );
    setup
        .import(
            bank.account,
            Format::Csv,
            vec![row(None, 400, "2026-12-01", "BUS")],
        )
        .unwrap();
    assert_eq!(
        provider_links(path(setup)),
        [(1, "p-1".to_owned(), true), (2, "p-2".to_owned(), true)]
    );
}

#[test]
fn a_copy_one_update_modifies_to_the_purchase_it_removes_is_matched_again_and_counted_once() {
    let setup = setup();
    let bank = setup.bank();
    two_provider_copies_and_a_file_row(&setup, &bank, 450);
    setup.provider_changes(
        &bank,
        vec![],
        vec![provider("p-2", 400, "2026-12-01", "BUS", false)],
        &["p-1"],
    );
    assert_eq!(
        setup.counted(),
        (1, 400),
        "the provider and the file each report one purchase at 400"
    );
    assert_eq!(
        provider_links(path(&setup)),
        [
            (1, "p-1".to_owned(), false),
            (2, "p-2".to_owned(), false),
            (1, "p-2".to_owned(), true)
        ]
    );
}

#[test]
fn a_copy_modified_to_a_purchase_the_provider_removed_before_is_matched_again_and_keeps_its_category()
 {
    let setup = setup();
    let bank = setup.bank();
    two_provider_copies_and_a_file_row(&setup, &bank, 450);
    let category = crate::storage::testing::add_spending_category(&setup.path, "Test bus");
    let batch = crate::storage::testing::classify(&setup.path, TransactionId(2), category);
    setup.provider_update(&bank, vec![], &["p-1"]);
    assert_eq!(setup.counted(), (2, 850));
    let applied = setup.provider_changes(
        &bank,
        vec![],
        vec![provider("p-2", 400, "2026-12-01", "BUS", false)],
        &[],
    );
    assert_eq!((applied.added, applied.linked, applied.updated), (0, 0, 1));
    assert_eq!(
        setup.counted(),
        (1, 400),
        "the provider and the file each report one purchase at 400"
    );
    let copies: Vec<(i64, SetCategory, bool)> = transactions(path(&setup))
        .into_iter()
        .map(|stored| {
            (
                stored.amount,
                (stored.category, stored.category_set_by),
                stored.counted,
            )
        })
        .collect();
    assert_eq!(
        copies,
        [
            (400, (Some(category), Some(batch)), true),
            (400, (Some(category), Some(batch)), false)
        ],
        "the copy that stays counted takes the category of the copy the link left"
    );
}

#[test]
fn a_link_a_removal_would_move_onto_a_copy_the_same_update_modifies_away_stays() {
    let setup = setup();
    let bank = setup.bank();
    two_provider_copies_and_a_file_row(&setup, &bank, 400);
    setup.provider_changes(
        &bank,
        vec![],
        vec![provider("p-2", 450, "2026-12-01", "BUS", false)],
        &["p-1"],
    );
    let stored: Vec<(i64, bool)> = transactions(path(&setup))
        .into_iter()
        .map(|stored| (stored.amount, stored.counted))
        .collect();
    assert_eq!(
        stored,
        [(400, true), (450, true)],
        "the file still reports its copy at 400, and the provider reports p-2 at 450"
    );
    assert_eq!(
        provider_links(path(&setup)),
        [(1, "p-1".to_owned(), false), (2, "p-2".to_owned(), true)]
    );
}

// A provider's correction of a transaction another source also links (ADR-0006 decision 14, issue #159).

/// The bank's identifier of the row a file in `format` reports at 400: an OFX row carries one, a CSV row none.
fn identifier(format: Format) -> Option<&'static str> {
    (format == Format::Ofx).then_some("fit-1")
}

/// One purchase at 400 that the provider reports as `p-1` and a file in `format` also reports. Returns the file's import.
fn a_purchase_the_provider_and_a_file_report(
    setup: &Setup,
    bank: &Bank,
    format: Format,
) -> ImportId {
    setup.sync(bank, vec![provider("p-1", 400, "2026-12-01", "BUS", false)]);
    let imported = setup
        .import(
            bank.account,
            format,
            vec![row(identifier(format), 400, "2026-12-01", "BUS")],
        )
        .unwrap();
    assert_eq!((imported.added, imported.linked), (0, 1));
    imported.import
}

/// The provider's correction of `p-1` to 450, with the removal of the transactions it supplied under `removed`.
fn correct_p1(setup: &Setup, bank: &Bank, removed: &[&str]) -> Applied {
    setup.provider_changes(
        bank,
        vec![],
        vec![provider("p-1", 450, "2026-12-01", "BUS", false)],
        removed,
    )
}

/// Each transaction's amount and whether it is counted, in the order stored.
fn amounts(setup: &Setup) -> Vec<(i64, bool)> {
    transactions(path(setup))
        .into_iter()
        .map(|stored| (stored.amount, stored.counted))
        .collect()
}

/// The owner's mark of `transaction` as a duplicate of `of`.
fn mark(setup: &Setup, transaction: i64, of: i64) {
    setup
        .database
        .write(
            owner(Operation::MarkDuplicate),
            Mode::Save,
            move |journal| journal.mark_duplicate(TransactionId(transaction), TransactionId(of)),
        )
        .blocking_recv()
        .unwrap()
        .unwrap();
}

#[test]
fn a_provider_correction_of_a_transaction_a_file_also_reports_leaves_it_as_the_file_reports_it_and_adds_the_corrected_purchase()
 {
    let setup = setup();
    let bank = setup.bank();
    let import = a_purchase_the_provider_and_a_file_report(&setup, &bank, Format::Csv);
    let applied = correct_p1(&setup, &bank, &[]);
    assert_eq!(
        (
            applied.added,
            applied.linked,
            applied.updated,
            applied.removed
        ),
        (1, 0, 0, 1),
        "a removal of the purchase at 400 and a new report of it at 450"
    );
    assert_eq!(
        amounts(&setup),
        [(400, true), (450, true)],
        "the file's copy stays as the file reports it, and the corrected purchase is a transaction of its own"
    );
    assert_eq!(setup.counted(), (2, 850));
    assert_eq!(
        setup.all_links(),
        [
            (1, Some(bank.connection.0), None),
            (1, None, Some(import.0)),
            (2, Some(bank.connection.0), None)
        ],
        "the file's link stays on its copy"
    );
    assert_eq!(
        provider_links(path(&setup)),
        [(1, "p-1".to_owned(), false), (2, "p-1".to_owned(), true)]
    );
    let batch = applied.batch.unwrap();
    let corrected: Vec<((&str, i64), Option<String>)> = entries(path(&setup))
        .into_iter()
        .filter(|entry| entry.batch == batch.0)
        .map(|entry| (entry.record, entry.field))
        .collect();
    assert_eq!(
        corrected,
        [
            (("transaction_link_id", 1), Some("removed_at".to_owned())),
            (("transaction_id", 2), None),
            (("transaction_link_id", 3), None)
        ],
        "no fact of the file's copy changes"
    );
    let totals = setup
        .database
        .read(|reader| {
            reader.overview("2026-12-01".parse().unwrap(), "2026-12-31".parse().unwrap())
        })
        .blocking_recv()
        .unwrap()
        .unwrap();
    assert_eq!(
        (totals.uncategorized.total, totals.uncategorized.count),
        (Cents::new(850), 2),
        "the sources disagree on the amount, so the overview counts both until the owner marks one"
    );
    mark(&setup, 1, 2);
    assert_eq!(
        setup.counted(),
        (1, 450),
        "the owner's mark counts the purchase once, at the provider's amount"
    );
}

/// The provider corrects a purchase a file in `format` also reports, then the same file is imported again, still at 400.
fn a_file_imported_again_after_a_correction(format: Format) {
    let setup = setup();
    let bank = setup.bank();
    a_purchase_the_provider_and_a_file_report(&setup, &bank, format);
    correct_p1(&setup, &bank, &[]);
    let again = setup
        .import(
            bank.account,
            format,
            vec![row(identifier(format), 400, "2026-12-01", "BUS")],
        )
        .unwrap();
    assert_eq!(
        (again.added, again.linked),
        (0, 1),
        "the first file's copy is still at 400, so the row links to it"
    );
    assert_eq!(
        amounts(&setup),
        [(400, true), (450, true)],
        "a visible duplicate: the files report 400 and the provider 450"
    );
    mark(&setup, 1, 2);
    assert_eq!(
        setup.counted(),
        (1, 450),
        "the owner's mark counts the purchase once"
    );
}

#[test]
fn a_csv_file_imported_again_after_a_provider_correction_links_to_the_file_s_copy_the_owner_s_mark_counts_once()
 {
    a_file_imported_again_after_a_correction(Format::Csv);
}

#[test]
fn an_ofx_file_imported_again_after_a_provider_correction_links_to_the_file_s_copy_the_owner_s_mark_counts_once()
 {
    a_file_imported_again_after_a_correction(Format::Ofx);
}

#[test]
fn a_correction_by_a_new_connection_of_a_purchase_the_removed_connection_still_reports_counts_only_the_corrected_purchase_and_journals_each_ended_link()
 {
    let setup = setup();
    let bank = setup.bank();
    setup.sync(
        &bank,
        vec![provider("p-1", 400, "2026-12-01", "BUS", false)],
    );
    let new = setup.reconnect(&bank, "item-2");
    let applied = setup.sync(&new, vec![provider("q-1", 400, "2026-12-01", "BUS", false)]);
    assert_eq!((applied.added, applied.linked), (0, 1));
    let correction = setup.provider_changes(
        &new,
        vec![],
        vec![provider("q-1", 450, "2026-12-01", "BUS", false)],
        &[],
    );
    assert_eq!(amounts(&setup), [(400, false), (450, true)]);
    assert_eq!(setup.counted(), (1, 450));
    assert_eq!(
        provider_links(path(&setup)),
        [
            (1, "p-1".to_owned(), false),
            (1, "q-1".to_owned(), false),
            (2, "q-1".to_owned(), true)
        ],
        "the live connection's correction ends the removed connection's link to the purchase it corrected"
    );
    assert_eq!(
        ended_links(&setup, correction.batch.unwrap()),
        [2, 1],
        "each ended link is journaled in the correction's batch"
    );
}

// The live connection decides whether a purchase it reported still exists (ADR-0013 decision 13): its removal of a transaction ends a removed connection's link to it too.

/// Each journal entry of `batch` that ends a link, as the link's identifier.
fn ended_links(setup: &Setup, batch: crate::storage::BatchId) -> Vec<i64> {
    entries(path(setup))
        .into_iter()
        .filter(|entry| {
            entry.batch == batch.0
                && entry.record.0 == "transaction_link_id"
                && entry.field.as_deref() == Some("removed_at")
        })
        .map(|entry| entry.record.1)
        .collect()
}

#[test]
fn a_purchase_the_bank_deletes_after_a_reconnect_stops_being_counted_and_each_ended_link_is_journaled_in_the_update_s_batch()
 {
    let setup = setup();
    let bank = setup.bank();
    setup.sync(
        &bank,
        vec![provider("p-1", 400, "2026-12-01", "BUS", false)],
    );
    let new = setup.reconnect(&bank, "item-2");
    let applied = setup.sync(&new, vec![provider("q-1", 400, "2026-12-01", "BUS", false)]);
    assert_eq!((applied.added, applied.linked), (0, 1));
    assert_eq!(setup.counted(), (1, 400));

    let removal = setup.provider_update(&new, vec![], &["q-1"]);
    assert_eq!(removal.removed, 1);
    assert_eq!(amounts(&setup), [(400, false)], "the row is kept");
    assert_eq!(setup.counted(), (0, 0), "the bank deleted the purchase");
    assert_eq!(
        provider_links(path(&setup)),
        [(1, "p-1".to_owned(), false), (1, "q-1".to_owned(), false)],
        "both links are kept, and both end"
    );
    assert_eq!(
        ended_links(&setup, removal.batch.unwrap()),
        [2, 1],
        "the live connection's link ends, then the removed connection's, each journaled in the update's batch"
    );

    let again = setup.provider_update(&new, vec![], &["q-1"]);
    assert_eq!(
        (again.batch, again.removed),
        (None, 0),
        "a second removal changes nothing"
    );
}

#[test]
fn a_purchase_the_removed_connection_reported_and_the_live_connection_never_sent_again_stays_counted_as_history()
 {
    let setup = setup();
    let bank = setup.bank();
    setup.sync(
        &bank,
        vec![
            provider("p-1", 400, "2026-12-01", "BUS", false),
            provider("p-2", 700, "2026-11-02", "RENT", false),
        ],
    );
    let new = setup.reconnect(&bank, "item-2");
    setup.sync(&new, vec![provider("q-1", 400, "2026-12-01", "BUS", false)]);
    setup.provider_update(&new, vec![], &["q-1"]);
    assert_eq!(amounts(&setup), [(400, false), (700, true)]);
    assert_eq!(setup.counted(), (1, 700));
    assert_eq!(
        provider_links(path(&setup))[1],
        (2, "p-2".to_owned(), true),
        "the history the live connection never sent again keeps its link"
    );
}

#[test]
fn a_purchase_a_file_also_reports_stays_counted_once_the_live_connection_removes_it_after_a_reconnect()
 {
    let setup = setup();
    let bank = setup.bank();
    a_purchase_the_provider_and_a_file_report(&setup, &bank, Format::Csv);
    let new = setup.reconnect(&bank, "item-2");
    setup.sync(&new, vec![provider("q-1", 400, "2026-12-01", "BUS", false)]);
    setup.provider_update(&new, vec![], &["q-1"]);
    assert_eq!(
        provider_links(path(&setup)),
        [(1, "p-1".to_owned(), false), (1, "q-1".to_owned(), false)]
    );
    assert_eq!(setup.counted(), (1, 400), "the file's link is live");
}

#[test]
fn a_second_purchase_of_the_same_amount_and_day_keeps_its_own_link_when_the_live_connection_removes_the_first_after_a_reconnect()
 {
    let setup = setup();
    let bank = setup.bank();
    setup.sync(
        &bank,
        vec![provider("p-1", 400, "2026-12-01", "BUS", false)],
    );
    let new = setup.reconnect(&bank, "item-2");
    let applied = setup.sync(
        &new,
        vec![
            provider("q-1", 400, "2026-12-01", "BUS", false),
            provider("q-2", 400, "2026-12-01", "BUS", false),
        ],
    );
    assert_eq!((applied.added, applied.linked), (1, 1));
    assert_eq!(setup.counted(), (2, 800));

    setup.provider_update(&new, vec![], &["q-1"]);
    assert_eq!(
        amounts(&setup),
        [(400, false), (400, true)],
        "no live source reports the first purchase, so the second keeps its own transaction"
    );
    assert_eq!(
        provider_links(path(&setup)),
        [
            (1, "p-1".to_owned(), false),
            (1, "q-1".to_owned(), false),
            (2, "q-2".to_owned(), true)
        ]
    );
    assert_eq!(setup.counted(), (1, 400));
}

#[test]
fn two_purchases_of_the_same_amount_and_day_both_reconnected_count_once_after_the_live_connection_removes_one()
 {
    let setup = setup();
    let bank = setup.bank();
    setup.sync(
        &bank,
        vec![
            provider("p-1", 400, "2026-12-01", "BUS", false),
            provider("p-2", 400, "2026-12-01", "BUS", false),
        ],
    );
    let new = setup.reconnect(&bank, "item-2");
    let applied = setup.sync(
        &new,
        vec![
            provider("q-1", 400, "2026-12-01", "BUS", false),
            provider("q-2", 400, "2026-12-01", "BUS", false),
        ],
    );
    assert_eq!((applied.added, applied.linked), (0, 2));
    let removed = provider_links(path(&setup))
        .into_iter()
        .find(|link| link.1 == "q-1")
        .unwrap()
        .0;
    setup.provider_update(&new, vec![], &["q-1"]);
    assert_eq!(setup.counted(), (1, 400), "the bank reports one purchase");
    assert!(
        provider_links(path(&setup))
            .iter()
            .filter(|link| link.0 == removed)
            .all(|link| !link.2),
        "every link to the deleted purchase ends"
    );
}

#[test]
fn a_provider_update_that_corrects_a_transaction_a_file_also_reports_is_never_undone() {
    let setup = setup();
    let bank = setup.bank();
    a_purchase_the_provider_and_a_file_report(&setup, &bank, Format::Csv);
    let batch = correct_p1(&setup, &bank, &[]).batch.unwrap();
    let key = agent_key(&setup.path);
    let before = (
        entries(path(&setup)).len(),
        crate::storage::testing::batches(path(&setup)).len(),
    );
    let by_owner = setup
        .database
        .write(owner(Operation::Undo), Mode::Save, move |journal| {
            journal.owner_undo(batch)
        })
        .blocking_recv()
        .unwrap()
        .unwrap_err();
    let agent = NewBatch {
        actor: Actor::Agent(key),
        operation: Operation::Undo,
        now: now(),
    };
    let by_agent = setup
        .database
        .write(agent, Mode::Save, move |journal| journal.undo(batch))
        .blocking_recv()
        .unwrap()
        .unwrap_err();
    for error in [by_owner, by_agent] {
        assert!(
            matches!(error, StorageError::BatchNotUndoable { batch: refused, .. } if refused == batch),
            "{error:?}"
        );
    }
    assert_eq!(
        (
            entries(path(&setup)).len(),
            crate::storage::testing::batches(path(&setup)).len()
        ),
        before
    );
    assert_eq!(setup.counted(), (2, 850));
}

#[test]
fn excluding_the_file_after_a_provider_correction_of_its_row_keeps_the_purchase_counted_once_at_the_corrected_amount()
 {
    let setup = setup();
    let bank = setup.bank();
    let import = a_purchase_the_provider_and_a_file_report(&setup, &bank, Format::Csv);
    correct_p1(&setup, &bank, &[]);
    setup.exclude(import).unwrap();
    assert_eq!(amounts(&setup), [(400, false), (450, true)]);
}

#[test]
fn a_provider_removal_after_its_correction_of_a_file_s_row_counts_the_file_s_row_as_the_file_reports_it()
 {
    let setup = setup();
    let bank = setup.bank();
    a_purchase_the_provider_and_a_file_report(&setup, &bank, Format::Csv);
    correct_p1(&setup, &bank, &[]);
    setup.provider_update(&bank, vec![], &["p-1"]);
    assert_eq!(
        amounts(&setup),
        [(400, true), (450, false)],
        "the file's copy stays as the file reports it"
    );
    assert_eq!(
        provider_links(path(&setup)),
        [(1, "p-1".to_owned(), false), (2, "p-1".to_owned(), false)]
    );
}

#[test]
fn a_purchase_the_provider_removed_and_sends_again_corrected_never_rewrites_the_copy_a_file_reports()
 {
    let setup = setup();
    let bank = setup.bank();
    a_purchase_the_provider_and_a_file_report(&setup, &bank, Format::Csv);
    setup.provider_update(&bank, vec![], &["p-1"]);
    setup.resend(&bank, provider("p-1", 450, "2026-12-01", "BUS", false));
    assert_eq!(
        amounts(&setup),
        [(400, true), (450, true)],
        "the file's copy stays as the file reports it, and the corrected purchase is a transaction of its own"
    );
    assert_eq!(
        provider_links(path(&setup)),
        [(1, "p-1".to_owned(), false), (2, "p-1".to_owned(), true)]
    );
}

/// A copy at 450 that a file reports, with the file excluded. Returns the exclusion's batch.
fn an_excluded_copy_at_450(setup: &Setup, bank: &Bank) -> crate::storage::BatchId {
    let imported = setup
        .import(
            bank.account,
            Format::Csv,
            vec![row(None, 450, "2026-12-01", "BUS")],
        )
        .unwrap();
    let (Some(exclusion), true) = setup.exclude(imported.import).unwrap() else {
        panic!("the import was not excluded");
    };
    exclusion
}

#[test]
fn undoing_the_exclusion_of_a_file_whose_copy_a_correction_rewrote_another_transaction_onto_is_refused_until_the_owner_marks_it()
 {
    let setup = setup();
    let bank = setup.bank();
    setup.sync(
        &bank,
        vec![provider("p-1", 400, "2026-12-01", "BUS", false)],
    );
    let exclusion = an_excluded_copy_at_450(&setup, &bank);
    correct_p1(&setup, &bank, &[]);
    assert_eq!(
        amounts(&setup),
        [(450, true), (450, false)],
        "no other source links the provider's transaction, so the correction rewrites it, and the excluded file's copy is not counted"
    );
    let error = setup.undo_exclusion(exclusion).unwrap_err();
    assert!(
        matches!(&error, StorageError::UndoWouldCountTwice { batch, .. } if *batch == exclusion),
        "{error:?}"
    );
    assert_inclusion_hint(error);
    assert_eq!(amounts(&setup), [(450, true), (450, false)]);
    mark(&setup, 2, 1);
    setup.undo_exclusion(exclusion).unwrap();
    assert_eq!(setup.counted(), (1, 450));
}

#[test]
fn undoing_the_exclusion_of_a_file_whose_copy_a_correction_of_a_shared_transaction_matched_counts_the_purchase_once()
 {
    let setup = setup();
    let bank = setup.bank();
    a_purchase_the_provider_and_a_file_report(&setup, &bank, Format::Csv);
    let exclusion = an_excluded_copy_at_450(&setup, &bank);
    correct_p1(&setup, &bank, &[]);
    assert_eq!(
        amounts(&setup),
        [(400, true), (450, true)],
        "the first file's copy stays at 400, and the corrected purchase matches the excluded file's copy"
    );
    setup.undo_exclusion(exclusion).unwrap();
    assert_eq!(
        setup.counted(),
        (2, 850),
        "the provider and the second file report the copy at 450 once"
    );
}

#[test]
fn undoing_an_exclusion_after_a_correction_moved_the_provider_s_link_off_the_file_s_copy_is_refused_as_after_a_removal()
 {
    let setup = setup();
    let bank = setup.bank();
    setup.sync(
        &bank,
        vec![provider("p-1", 400, "2026-12-01", "BUS", false)],
    );
    let first = setup
        .import(
            bank.account,
            Format::Csv,
            vec![row(None, 400, "2026-12-01", "BUS")],
        )
        .unwrap();
    let (Some(exclusion), true) = setup.exclude(first.import).unwrap() else {
        panic!("the import was not excluded");
    };
    setup.sync(
        &bank,
        vec![provider("p-2", 400, "2026-12-01", "BUS", false)],
    );
    setup.provider_update(&bank, vec![], &["p-1"]);
    setup
        .import(
            bank.account,
            Format::Csv,
            vec![row(None, 400, "2026-12-01", "BUS")],
        )
        .unwrap();
    setup.resend(&bank, provider("p-1", 400, "2026-12-01", "BUS", false));
    assert_eq!(
        amounts(&setup),
        [(400, true), (400, true)],
        "the provider reports two purchases at 400"
    );
    setup
        .import(
            bank.account,
            Format::Csv,
            vec![row(None, 450, "2026-12-01", "BUS")],
        )
        .unwrap();
    correct_p1(&setup, &bank, &[]);
    assert_eq!(
        amounts(&setup),
        [(400, false), (400, true), (450, true)],
        "the correction moved p-1 onto the copy at 450, as a removal would end it"
    );
    let error = setup.undo_exclusion(exclusion).unwrap_err();
    assert!(
        matches!(error, StorageError::UndoWouldCountTwice { batch, .. } if batch == exclusion),
        "{error:?}"
    );
    assert_eq!(amounts(&setup), [(400, false), (400, true), (450, true)]);
}

/// The purchase at 400 that the provider and a first file report, and a copy at 450 that a second file reports, imported before the provider's correction: the sources disagree on the amount, so two are counted. Returns the first file's import.
fn a_shared_purchase_beside_a_copy_at_450(setup: &Setup, bank: &Bank) -> ImportId {
    let first = a_purchase_the_provider_and_a_file_report(setup, bank, Format::Csv);
    setup
        .import(
            bank.account,
            Format::Csv,
            vec![row(None, 450, "2026-12-01", "BUS")],
        )
        .unwrap();
    assert_eq!(amounts(setup), [(400, true), (450, true)]);
    first
}

#[test]
fn a_correction_to_the_amount_of_a_copy_another_file_reports_moves_the_provider_s_link_to_it_and_leaves_the_first_file_s_copy_as_it_reports_it()
 {
    let setup = setup();
    let bank = setup.bank();
    a_shared_purchase_beside_a_copy_at_450(&setup, &bank);
    correct_p1(&setup, &bank, &[]);
    assert_eq!(
        amounts(&setup),
        [(400, true), (450, true)],
        "two counted before the correction, and no more after it"
    );
    assert_eq!(
        provider_links(path(&setup)),
        [(1, "p-1".to_owned(), false), (2, "p-1".to_owned(), true)]
    );
}

#[test]
fn undoing_the_exclusion_of_a_file_whose_copy_the_provider_corrected_onto_another_copy_counts_the_file_s_row_as_it_reports_it()
 {
    let setup = setup();
    let bank = setup.bank();
    let first = a_purchase_the_provider_and_a_file_report(&setup, &bank, Format::Csv);
    let (Some(exclusion), true) = setup.exclude(first).unwrap() else {
        panic!("the import was not excluded");
    };
    setup
        .import(
            bank.account,
            Format::Csv,
            vec![row(None, 450, "2026-12-01", "BUS")],
        )
        .unwrap();
    correct_p1(&setup, &bank, &[]);
    assert_eq!(
        amounts(&setup),
        [(400, false), (450, true)],
        "the excluded file's copy keeps the amount the file reports"
    );
    setup.undo_exclusion(exclusion).unwrap();
    assert_eq!(
        amounts(&setup),
        [(400, true), (450, true)],
        "the first file reports 400 and the second 450, as before the correction"
    );
}

#[test]
fn a_correction_onto_a_copy_the_same_update_removes_leaves_the_file_s_copy_as_it_reports_it() {
    let setup = setup();
    let bank = setup.bank();
    setup.sync(
        &bank,
        vec![
            provider("p-1", 400, "2026-12-01", "BUS", false),
            provider("p-2", 450, "2026-12-01", "BUS", false),
        ],
    );
    for amount in [400, 450, 450] {
        setup
            .import(
                bank.account,
                Format::Csv,
                vec![row(None, amount, "2026-12-01", "BUS")],
            )
            .unwrap();
    }
    correct_p1(&setup, &bank, &["p-2"]);
    assert_eq!(
        amounts(&setup),
        [(400, true), (450, true)],
        "the first file reports 400, and the other two and the provider 450"
    );
    assert_eq!(
        provider_links(path(&setup)),
        [
            (1, "p-1".to_owned(), false),
            (2, "p-2".to_owned(), false),
            (2, "p-1".to_owned(), true)
        ]
    );
}

#[test]
fn a_removal_in_the_update_never_moves_the_link_of_a_shared_copy_the_update_corrects() {
    let setup = setup();
    let bank = setup.bank();
    setup.sync(
        &bank,
        vec![
            provider("p-2", 400, "2026-12-01", "BUS", false),
            provider("p-1", 400, "2026-12-01", "BUS", false),
        ],
    );
    for rows in [1, 1, 2] {
        setup
            .import(
                bank.account,
                Format::Csv,
                (0..rows)
                    .map(|_| row(None, 400, "2026-12-01", "BUS"))
                    .collect(),
            )
            .unwrap();
    }
    assert_eq!(
        setup.all_links()[2..],
        [
            (1, None, Some(1)),
            (1, None, Some(2)),
            (1, None, Some(3)),
            (2, None, Some(3))
        ]
    );
    correct_p1(&setup, &bank, &["p-2"]);
    assert_eq!(
        amounts(&setup),
        [(400, true), (400, true), (450, true)],
        "the third file still reports two purchases at 400, and the corrected purchase is a transaction of its own"
    );
    assert_eq!(
        provider_links(path(&setup)),
        [
            (1, "p-2".to_owned(), false),
            (2, "p-1".to_owned(), false),
            (3, "p-1".to_owned(), true)
        ]
    );
}

/// Each transaction as (identifier, amount, counted), in the order stored.
type Rows = Vec<(i64, i64, bool)>;

/// Each transaction as (identifier, amount, counted), in the order stored.
fn rows(setup: &Setup) -> Rows {
    transactions(path(setup))
        .into_iter()
        .map(|stored| (stored.id.0, stored.amount, stored.counted))
        .collect()
}

/// The counted transactions of `rows`, as (identifier, amount).
fn counted_rows(rows: &Rows) -> Vec<(i64, i64)> {
    rows.iter()
        .filter(|(_, _, counted)| *counted)
        .map(|(id, amount, _)| (*id, *amount))
        .collect()
}

/// Two provider purchases at 400 and 450, each also reported by a file of its own, then the provider's correction of the first to 450 and its removal of the second, in one update when `together`, or else in two. Returns the transactions, then the transactions once the owner marks the counted copy the provider no longer reports as a duplicate of the one it reports.
fn a_correction_then_a_removal(together: bool) -> (Rows, Rows) {
    let setup = setup();
    let bank = setup.bank();
    setup.sync(
        &bank,
        vec![
            provider("p-1", 400, "2026-12-01", "BUS", false),
            provider("p-2", 450, "2026-12-01", "BUS", false),
        ],
    );
    for amount in [400, 450] {
        setup
            .import(
                bank.account,
                Format::Csv,
                vec![row(None, amount, "2026-12-01", "BUS")],
            )
            .unwrap();
    }
    if together {
        correct_p1(&setup, &bank, &["p-2"]);
    } else {
        correct_p1(&setup, &bank, &[]);
        setup.provider_update(&bank, vec![], &["p-2"]);
    }
    let before = rows(&setup);
    mark_the_copy_not_reported_under(&setup, "p-1");
    (before, rows(&setup))
}

/// The owner's mark of the counted copy the provider does not report under `identifier` as a duplicate of the one it does.
fn mark_the_copy_not_reported_under(setup: &Setup, identifier: &str) {
    let reported = provider_links(path(setup))
        .into_iter()
        .find(|(_, held, live)| *live && held == identifier)
        .map(|(transaction, _, _)| transaction)
        .unwrap();
    let other = transactions(path(setup))
        .into_iter()
        .find(|stored| stored.counted && stored.id.0 != reported)
        .unwrap();
    mark(setup, other.id.0, reported);
}

/// A purchase at 400 that a connection reports before the owner removes it and a new connection reports again, beside a purchase at 450 the new connection and a file report, then the new connection's correction of the first to 450 and its removal of the second, in one update when `together`, or else in two. Returns the transactions.
fn a_correction_then_a_removal_beside_a_removed_connection(together: bool) -> Rows {
    let setup = setup();
    let bank = setup.bank();
    setup.sync(
        &bank,
        vec![provider("p-1", 400, "2026-12-01", "BUS", false)],
    );
    let new = setup.reconnect(&bank, "item-2");
    setup.sync(
        &new,
        vec![
            provider("q-1", 400, "2026-12-01", "BUS", false),
            provider("q-2", 450, "2026-12-01", "BUS", false),
        ],
    );
    setup
        .import(
            bank.account,
            Format::Csv,
            vec![row(None, 450, "2026-12-01", "BUS")],
        )
        .unwrap();
    let corrected = provider("q-1", 450, "2026-12-01", "BUS", false);
    if together {
        setup.provider_changes(&new, vec![], vec![corrected], &["q-2"]);
    } else {
        setup.provider_changes(&new, vec![], vec![corrected], &[]);
        setup.provider_update(&new, vec![], &["q-2"]);
    }
    rows(&setup)
}

/// Asserts that the two orders of one correction and one removal count the same transactions, before the owner's mark and after it.
fn assert_both_orders_count_the_same(
    (together, marked_together): (Rows, Rows),
    (apart, marked_apart): (Rows, Rows),
) {
    assert_eq!(
        together,
        [(1, 400, true), (2, 450, true)],
        "the source that reports 400 keeps its copy, and the corrected purchase joins the copy at 450"
    );
    assert_eq!(
        apart,
        [(1, 400, true), (2, 450, true), (3, 450, false)],
        "in two updates the corrected purchase first stands alone, and the removal moves its link to the copy at 450"
    );
    assert_eq!(
        counted_rows(&apart),
        counted_rows(&together),
        "both orders count the same transactions"
    );
    assert_eq!(
        counted_rows(&marked_together),
        [(2, 450)],
        "the owner's mark counts the purchase once"
    );
    assert_eq!(
        counted_rows(&marked_apart),
        counted_rows(&marked_together),
        "both orders end the same after the owner's mark"
    );
}

#[test]
fn a_correction_and_a_removal_beside_a_removed_connection_s_copy_count_the_same_in_one_update_or_two()
 {
    let together = a_correction_then_a_removal_beside_a_removed_connection(true);
    let apart = a_correction_then_a_removal_beside_a_removed_connection(false);
    assert_eq!(
        together,
        [(1, 400, false), (2, 450, true)],
        "the correction ends the removed connection's link to 400, and the corrected purchase joins the copy at 450"
    );
    assert_eq!(
        apart,
        [(1, 400, false), (2, 450, true), (3, 450, false)],
        "in two updates the corrected purchase first stands alone, and the removal moves its link to the copy at 450"
    );
    assert_eq!(counted_rows(&together), [(2, 450)]);
    assert_eq!(
        counted_rows(&apart),
        counted_rows(&together),
        "both orders count the same transactions"
    );
}

#[test]
fn a_correction_and_a_removal_of_the_copy_another_file_reports_count_the_same_in_one_update_or_two()
{
    assert_both_orders_count_the_same(
        a_correction_then_a_removal(true),
        a_correction_then_a_removal(false),
    );
}

#[test]
fn a_correction_that_moves_the_provider_s_link_off_a_shared_copy_moves_its_other_copy_of_the_purchase_onto_it()
 {
    let setup = setup();
    let bank = setup.bank();
    setup.sync(
        &bank,
        vec![
            provider("p-1", 400, "2026-12-01", "BUS", false),
            provider("p-2", 400, "2026-12-01", "BUS", false),
        ],
    );
    for amount in [400, 450] {
        setup
            .import(
                bank.account,
                Format::Csv,
                vec![row(None, amount, "2026-12-01", "BUS")],
            )
            .unwrap();
    }
    let category = crate::storage::testing::add_spending_category(&setup.path, "Test bus");
    let batch = crate::storage::testing::classify(&setup.path, TransactionId(2), category);
    assert_eq!(setup.counted(), (3, 1250));
    correct_p1(&setup, &bank, &[]);
    assert_eq!(
        setup.counted(),
        (2, 850),
        "the provider and the first file each report one purchase at 400, and the provider and the second file one at 450"
    );
    assert_eq!(
        provider_links(path(&setup)),
        [
            (1, "p-1".to_owned(), false),
            (2, "p-2".to_owned(), false),
            (1, "p-2".to_owned(), true),
            (3, "p-1".to_owned(), true)
        ]
    );
    let copies: Vec<(SetCategory, bool)> = transactions(path(&setup))
        .into_iter()
        .map(|stored| ((stored.category, stored.category_set_by), stored.counted))
        .collect();
    assert_eq!(
        copies,
        [
            ((Some(category), Some(batch)), true),
            ((Some(category), Some(batch)), false),
            ((None, None), true)
        ],
        "the copy that stays counted takes the category of the copy the link left"
    );
}

// The category of a corrected purchase another source also reports does not depend on the order of events (ADR-0006 decision 14, issue #172).

/// One step of the order table of a corrected purchase that a file also reports.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Turn {
    /// The provider sends `p-1` at 450 as modified.
    Correct,
    /// The provider removes `p-1`.
    Remove,
    /// The provider sends `p-1` again as modified, at the amount it last sent.
    Resend,
    /// The owner excludes the file.
    Exclude,
    /// The owner undoes that exclusion.
    Include,
    /// The owner marks the copy at 400 as a duplicate of the copy at 450.
    MarkOld,
    /// The owner marks the copy at 450 as a duplicate of the copy at 400.
    MarkNew,
}

/// Every order of the steps of `provider` and `owner` that keeps the order within each.
fn interleavings(provider: &[Turn], owner: &[Turn]) -> Vec<Vec<Turn>> {
    let (Some((first, rest)), Some((other, others))) =
        (provider.split_first(), owner.split_first())
    else {
        return vec![[provider, owner].concat()];
    };
    let mut orders = Vec::new();
    for (step, provider, owner) in [(first, rest, owner), (other, provider, others)] {
        for order in interleavings(provider, owner) {
            orders.push([&[*step], order.as_slice()].concat());
        }
    }
    orders
}

/// A transaction as (identifier, amount, counted, category and what set it).
type Ended = (i64, i64, bool, Held);

/// Each transaction after `turns`, in the order stored, from one purchase at 400 that the provider reports as `p-1` and a CSV file also reports, given a category directly or, when `by_rule`, by a rule as it arrives. Returns that category and what set it, then the transactions, or `None` when the owner's step is refused in this order: a mark whose kept copy is not counted, an exclusion that would leave a purchase a live source reports counted nowhere, or an undo of the exclusion that would count a purchase twice.
fn after_turns(by_rule: bool, turns: &[Turn]) -> Option<(Held, Vec<Ended>)> {
    let setup = setup();
    let bank = setup.bank();
    let category = crate::storage::testing::add_spending_category(&setup.path, "Test bus");
    if by_rule {
        crate::storage::testing::add_rule(&setup.path, "bus", category);
    }
    let import = a_purchase_the_provider_and_a_file_report(&setup, &bank, Format::Csv);
    if !by_rule {
        crate::storage::testing::classify(&setup.path, TransactionId(1), category);
    }
    let given = categories(&setup.path)[&1];
    assert_eq!(given.0, Some(category));
    let mut amount = 400;
    let mut exclusion = None;
    for turn in turns {
        let refused = match turn {
            Turn::Correct => {
                amount = 450;
                correct_p1(&setup, &bank, &[]);
                false
            }
            Turn::Remove => {
                setup.provider_update(&bank, vec![], &["p-1"]);
                false
            }
            Turn::Resend => {
                setup.resend(&bank, provider("p-1", amount, "2026-12-01", "BUS", false));
                false
            }
            Turn::Exclude => match setup.exclude(import) {
                Ok((batch, _)) => {
                    exclusion = batch;
                    false
                }
                Err(StorageError::ExclusionLeavesUncounted { .. }) => true,
                Err(error) => panic!("{error:?}"),
            },
            Turn::Include => match setup.undo_exclusion(exclusion.unwrap()) {
                Ok(_) => false,
                Err(StorageError::UndoWouldCountTwice { .. }) => true,
                Err(error) => panic!("{error:?}"),
            },
            Turn::MarkOld | Turn::MarkNew => {
                let (marked, kept) = if *turn == Turn::MarkOld {
                    (1, 2)
                } else {
                    (2, 1)
                };
                let written = setup
                    .database
                    .write(
                        owner(Operation::MarkDuplicate),
                        Mode::Save,
                        move |journal| {
                            journal.mark_duplicate(TransactionId(marked), TransactionId(kept))
                        },
                    )
                    .blocking_recv()
                    .unwrap();
                match written {
                    Ok(_) => false,
                    Err(StorageError::KeptNotCounted(_)) => true,
                    Err(error) => panic!("{error:?}"),
                }
            }
        };
        if refused {
            return None;
        }
    }
    let ended = transactions(path(&setup))
        .into_iter()
        .map(|stored| {
            (
                stored.id.0,
                stored.amount,
                stored.counted,
                (
                    stored.category,
                    stored.category_set_by,
                    stored.category_set_by_rule,
                ),
            )
        })
        .collect();
    Some((given, ended))
}

/// The counted transactions of `ended`.
fn counted_ends(ended: &[Ended]) -> Vec<Ended> {
    ended
        .iter()
        .filter(|(_, _, counted, _)| *counted)
        .cloned()
        .collect()
}

#[test]
fn a_corrected_purchase_takes_the_category_of_the_copy_a_file_also_reports_whether_the_file_is_excluded_before_or_after()
 {
    for by_rule in [false, true] {
        for turns in [
            [Turn::Correct, Turn::Exclude],
            [Turn::Exclude, Turn::Correct],
        ] {
            let (given, ended) = after_turns(by_rule, &turns).unwrap();
            assert_eq!(
                ended,
                [(1, 400, false, given), (2, 450, true, given)],
                "by rule {by_rule}, {turns:?}: the counted copy at 450 holds the category the purchase held at 400"
            );
        }
        for turns in [
            [Turn::Exclude, Turn::Correct, Turn::Include],
            [Turn::Exclude, Turn::Include, Turn::Correct],
            [Turn::Correct, Turn::Exclude, Turn::Include],
        ] {
            let (given, ended) = after_turns(by_rule, &turns).unwrap();
            assert_eq!(
                ended,
                [(1, 400, true, given), (2, 450, true, given)],
                "by rule {by_rule}, {turns:?}: both copies are counted, each with the category, until the owner marks one"
            );
        }
        for turns in [
            [Turn::Correct, Turn::MarkOld],
            [Turn::Correct, Turn::MarkNew],
        ] {
            let (given, ended) = after_turns(by_rule, &turns).unwrap();
            let counted = counted_ends(&ended);
            assert_eq!(counted.len(), 1, "by rule {by_rule}, {turns:?}");
            assert_eq!(
                counted[0].3, given,
                "by rule {by_rule}, {turns:?}: the copy the mark keeps holds the category"
            );
        }
    }
}

/// The owner's steps against the provider's, in every order that keeps the order within each, up to 4 steps after a purchase that the provider and a file report and that holds a category. The category is set before the steps, directly or by a rule: a classify placed among them names one transaction, so after the correction it reaches only that copy, whatever the rule.
#[test]
fn every_order_of_the_owner_s_and_the_provider_s_steps_ends_a_corrected_shared_purchase_with_the_same_counted_set_and_categories()
 {
    use Turn::{Correct, Exclude, Include, MarkNew, MarkOld, Remove, Resend};
    let providers: [&[Turn]; 7] = [
        &[Correct],
        &[Remove],
        &[Correct, Remove],
        &[Remove, Correct],
        &[Remove, Resend],
        &[Correct, Remove, Resend],
        &[Remove, Resend, Correct],
    ];
    let owners: [&[Turn]; 14] = [
        &[Exclude],
        &[MarkOld],
        &[MarkNew],
        &[Exclude, Include],
        &[Exclude, MarkOld],
        &[MarkOld, Exclude],
        &[Exclude, MarkNew],
        &[MarkNew, Exclude],
        &[Exclude, Include, MarkOld],
        &[Exclude, MarkOld, Include],
        &[MarkOld, Exclude, Include],
        &[Exclude, Include, MarkNew],
        &[Exclude, MarkNew, Include],
        &[MarkNew, Exclude, Include],
    ];
    let mut compared = 0;
    for by_rule in [false, true] {
        for provider in providers {
            for owner in owners {
                if provider.len() + owner.len() > 4 {
                    continue;
                }
                let mut first: Option<(Vec<Turn>, Vec<Ended>)> = None;
                for order in interleavings(provider, owner) {
                    // A mark before the provider's first correction names a copy at 450 that does not exist yet, so the owner's step is refused.
                    let correction = order.iter().position(|turn| *turn == Correct);
                    let mark = order
                        .iter()
                        .position(|turn| matches!(turn, MarkOld | MarkNew));
                    if mark
                        .is_some_and(|mark| correction.is_none_or(|correction| mark < correction))
                    {
                        continue;
                    }
                    let Some((_, ended)) = after_turns(by_rule, &order) else {
                        continue;
                    };
                    let counted = counted_ends(&ended);
                    match &first {
                        None => first = Some((order, counted)),
                        Some((first_order, first_counted)) => {
                            assert_eq!(
                                &counted, first_counted,
                                "by rule {by_rule}: {order:?} against {first_order:?}"
                            );
                            compared += 1;
                        }
                    }
                }
            }
        }
    }
    assert_eq!(
        compared, 96,
        "orders compared with the first order of the same steps that no step refuses"
    );
}

#[test]
fn the_category_a_corrected_purchase_takes_is_journaled_as_carried_and_undone_with_the_batch_that_set_it()
 {
    let setup = setup();
    let bank = setup.bank();
    a_purchase_the_provider_and_a_file_report(&setup, &bank, Format::Csv);
    let key = agent_key(&setup.path);
    let classify = NewBatch {
        actor: Actor::Agent(key),
        operation: Operation::Classify,
        now: now(),
    };
    let (classified, _) = setup
        .database
        .write(classify, Mode::Save, |journal| {
            journal.classify(TransactionId(1), crate::storage::CategoryId(1), None)
        })
        .blocking_recv()
        .unwrap()
        .unwrap();
    let classified = classified.unwrap();
    let correction = correct_p1(&setup, &bank, &[]).batch.unwrap();
    let carried: Vec<((&str, i64), serde_json::Value)> = entries(path(&setup))
        .into_iter()
        .filter(|entry| entry.batch == correction.0 && entry.field.as_deref() == Some("category"))
        .map(|entry| {
            (
                entry.record,
                serde_json::from_str(&entry.new.unwrap()).unwrap(),
            )
        })
        .collect();
    assert_eq!(
        carried,
        [(
            ("transaction_id", 2),
            serde_json::json!({"category": 1, "set_by": {"batch": classified.0}, "carried_from": 1})
        )],
        "the copy at 450 takes the category while the copy at 400 stays counted, carried with the batch that set it"
    );
    let (_, undone) = agent_undo(&setup, key, classified);
    assert!(undone.left.is_empty(), "{:?}", undone.left);
    let categories = categories(&setup.path);
    assert_eq!(
        (categories[&1], categories[&2]),
        ((None, None, None), (None, None, None)),
        "the undo of the classify reaches the copy the category was carried to"
    );
}

// An update that lists one identifier twice applies it once, from its later copy (ADR-0006 decision 14, issue #172).

#[test]
fn an_update_that_sends_a_corrected_shared_purchase_twice_applies_it_once_from_the_later_copy() {
    for (added, modified) in [
        (
            vec![provider("p-1", 440, "2026-12-01", "BUS", false)],
            vec![provider("p-1", 450, "2026-12-01", "BUS", false)],
        ),
        (
            vec![],
            vec![
                provider("p-1", 440, "2026-12-01", "BUS", false),
                provider("p-1", 450, "2026-12-01", "BUS", false),
            ],
        ),
        (
            vec![],
            vec![
                provider("p-1", 450, "2026-12-01", "BUS", false),
                provider("p-1", 450, "2026-12-01", "BUS", false),
            ],
        ),
    ] {
        let setup = setup();
        let bank = setup.bank();
        a_purchase_the_provider_and_a_file_report(&setup, &bank, Format::Csv);
        let applied = setup.provider_changes(&bank, added, modified, &[]);
        assert_eq!(
            (
                applied.added,
                applied.linked,
                applied.updated,
                applied.removed
            ),
            (1, 0, 0, 1),
            "one removal of the purchase at 400 and one new report of it at 450"
        );
        assert_eq!(amounts(&setup), [(400, true), (450, true)]);
        assert_eq!(
            provider_links(path(&setup)),
            [(1, "p-1".to_owned(), false), (2, "p-1".to_owned(), true)]
        );
        let applied = correct_p1(&setup, &bank, &[]);
        assert_eq!(
            applied.batch, None,
            "the next update that sends the same purchase changes nothing"
        );
    }
}

#[test]
fn an_update_that_sends_a_purchase_only_the_provider_reports_twice_applies_it_once_from_the_later_copy()
 {
    let setup = setup();
    let bank = setup.bank();
    setup.sync(
        &bank,
        vec![provider("p-1", 400, "2026-12-01", "BUS", false)],
    );
    let applied = setup.provider_changes(
        &bank,
        vec![provider("p-1", 440, "2026-12-01", "BUS", false)],
        vec![provider("p-1", 450, "2026-12-01", "BUS", false)],
        &[],
    );
    assert_eq!(
        (
            applied.added,
            applied.linked,
            applied.updated,
            applied.removed
        ),
        (0, 0, 1, 0)
    );
    assert_eq!(amounts(&setup), [(450, true)]);
    let batch = applied.batch.unwrap();
    let changed: Vec<(Option<String>, Option<String>, Option<String>)> = entries(path(&setup))
        .into_iter()
        .filter(|entry| entry.batch == batch.0)
        .map(|entry| (entry.field, entry.old, entry.new))
        .collect();
    assert_eq!(
        changed,
        [(
            Some("amount".to_owned()),
            Some("400".to_owned()),
            Some("450".to_owned())
        )],
        "one change of the amount, from the later copy"
    );
    let applied = setup.provider_changes(
        &bank,
        vec![provider("p-1", 460, "2026-12-01", "BUS", false)],
        vec![provider("p-1", 470, "2026-12-01", "BUS", false)],
        &["p-1"],
    );
    assert_eq!(
        (applied.updated, applied.removed),
        (0, 1),
        "a removal still wins over both copies"
    );
    assert_eq!(amounts(&setup), [(450, false)]);
}

impl Setup {
    /// The owner's undo of `target`, an exclusion, and the batch it wrote.
    fn undo_exclusion(
        &self,
        target: crate::storage::BatchId,
    ) -> Result<Option<crate::storage::BatchId>, StorageError> {
        let (batch, undone) = self
            .database
            .write(owner(Operation::Undo), Mode::Save, move |journal| {
                journal.owner_undo(target)
            })
            .blocking_recv()
            .unwrap()?;
        assert!(undone.left.is_empty(), "{:?}", undone.left);
        Ok(batch)
    }
}

/// A file row, excluded, then two provider copies of the same purchase, the first linked to the row, the second categorized, and the provider's removal of that first copy. Returns the exclusion's batch, and the category and the batch that set it.
fn excluded_row_then_a_provider_removal(
    setup: &Setup,
    bank: &Bank,
) -> (crate::storage::BatchId, SetCategory) {
    let imported = setup
        .import(
            bank.account,
            Format::Csv,
            vec![row(None, 400, "2026-12-01", "BUS")],
        )
        .unwrap();
    let (Some(exclusion), true) = setup.exclude(imported.import).unwrap() else {
        panic!("the import was not excluded");
    };
    setup.sync(
        bank,
        vec![
            provider("p-1", 400, "2026-12-01", "BUS", false),
            provider("p-2", 400, "2026-12-01", "BUS", false),
        ],
    );
    let category = crate::storage::testing::add_spending_category(&setup.path, "Test bus");
    let batch = crate::storage::testing::classify(&setup.path, TransactionId(2), category);
    setup.provider_update(bank, vec![], &["p-1"]);
    assert_eq!(setup.counted(), (1, 400));
    (exclusion, (Some(category), Some(batch)))
}

#[test]
fn undoing_an_exclusion_after_the_provider_removed_the_copy_the_file_reports_moves_the_provider_s_link_to_it()
 {
    let setup = setup();
    let bank = setup.bank();
    let (exclusion, category) = excluded_row_then_a_provider_removal(&setup, &bank);
    setup.undo_exclusion(exclusion).unwrap();
    assert_eq!(
        setup.counted(),
        (1, 400),
        "the file and the provider each report the purchase once"
    );
    assert_eq!(
        provider_links(path(&setup)),
        [
            (1, "p-1".to_owned(), false),
            (2, "p-2".to_owned(), false),
            (1, "p-2".to_owned(), true)
        ]
    );
    let copies: Vec<(SetCategory, bool)> = transactions(path(&setup))
        .into_iter()
        .map(|stored| ((stored.category, stored.category_set_by), stored.counted))
        .collect();
    assert_eq!(
        copies,
        [(category, true), (category, false)],
        "the counted copy holds the category"
    );
}

#[test]
fn undoing_an_exclusion_that_would_count_a_purchase_twice_is_refused_and_changes_nothing() {
    let setup = setup();
    let bank = setup.bank();
    let (exclusion, _) = excluded_row_then_a_provider_removal(&setup, &bank);
    let other = setup
        .import(
            bank.account,
            Format::Csv,
            vec![row(None, 400, "2026-12-01", "BUS")],
        )
        .unwrap();
    let before = stored(&setup.path);
    let links = setup.all_links();

    let refused = setup.undo_exclusion(exclusion).unwrap_err();

    assert!(
        matches!(
            &refused,
            StorageError::UndoWouldCountTwice { batch, transactions, .. }
                if *batch == exclusion && *transactions == [TransactionId(1), TransactionId(2)]
        ),
        "{refused:?}"
    );
    assert_inclusion_hint(refused);
    assert_eq!(setup.counted(), (1, 400));
    assert_eq!(stored(&setup.path), before, "nothing changes");
    assert_eq!(setup.all_links(), links);
    assert_eq!(
        count(
            &setup.path,
            "SELECT count(*) FROM batches WHERE undone_by_batch_id IS NOT NULL OR operation = 'undo'"
        ),
        0,
        "no batch is written and the exclusion stays standing"
    );

    // Once the other file no longer reports the copy, the same undo repairs by the link move.
    setup.exclude(other.import).unwrap();
    setup.undo_exclusion(exclusion).unwrap();
    assert_eq!(setup.counted(), (1, 400));
}

// The owner's undo of a duplicate mark whose kept transaction a sync left with no live link (ADR-0006 decisions 9 and 11).

impl Setup {
    /// The owner's mark of `transaction` as a duplicate of `of`, and its batch.
    fn mark(&self, transaction: TransactionId, of: TransactionId) -> crate::storage::BatchId {
        self.database
            .write(
                owner(Operation::MarkDuplicate),
                Mode::Save,
                move |journal| journal.mark_duplicate(transaction, of),
            )
            .blocking_recv()
            .unwrap()
            .unwrap()
            .0
            .unwrap()
    }

    /// The owner's undo of `target`, a duplicate mark, and how many records it restored.
    fn undo_mark(&self, target: crate::storage::BatchId) -> Result<u64, StorageError> {
        let (_, undone) = self
            .database
            .write(owner(Operation::Undo), Mode::Save, move |journal| {
                journal.owner_undo(target)
            })
            .blocking_recv()
            .unwrap()?;
        assert!(undone.left.is_empty(), "{:?}", undone.left);
        Ok(undone.restored)
    }

    /// What an owner undo that changes nothing must leave as it is: every transaction, every duplicate mark, every link, and the count of journal entries and batches.
    #[expect(clippy::type_complexity, reason = "a snapshot compared whole, once")]
    fn snapshot(
        &self,
    ) -> (
        Vec<crate::storage::testing::StoredTransaction>,
        Vec<Option<TransactionId>>,
        Vec<(i64, String, bool)>,
        usize,
        usize,
    ) {
        (
            transactions(path(self)),
            crate::storage::testing::duplicates(path(self)),
            provider_links(path(self)),
            entries(path(self)).len(),
            batches(path(self)).len(),
        )
    }
}

/// Two provider copies of one purchase at 400 on 2026-12-01, T1 under p-1 and T2 under p-2; a file row the match links to T1; T3, a row of another account's file at 400, marked by the owner as a duplicate of T2; then the provider's removal of p-1, which moves its p-2 link from T2 to T1, so T2 is no longer counted. Returns the mark's batch.
fn a_mark_whose_kept_transaction_s_link_moved(
    setup: &Setup,
    bank: &Bank,
) -> crate::storage::BatchId {
    setup.sync(
        bank,
        vec![
            provider("p-1", 400, "2026-12-01", "BUS", false),
            provider("p-2", 400, "2026-12-01", "BUS", false),
        ],
    );
    setup
        .import(
            bank.account,
            Format::Csv,
            vec![row(None, 400, "2026-12-01", "BUS")],
        )
        .unwrap();
    setup
        .import(
            setup.account,
            Format::Csv,
            vec![row(None, 400, "2026-12-01", "BUS")],
        )
        .unwrap();
    let mark = setup.mark(TransactionId(3), TransactionId(2));
    assert_eq!(setup.counted(), (2, 800));
    setup.provider_update(bank, vec![], &["p-1"]);
    assert_eq!(
        provider_links(path(setup)),
        [
            (1, "p-1".to_owned(), false),
            (2, "p-2".to_owned(), false),
            (1, "p-2".to_owned(), true),
        ],
        "the provider's p-2 link moved from T2 to T1"
    );
    assert_eq!(
        setup.counted(),
        (1, 400),
        "T1 counts the purchase, T2 has no live link, and T3 is marked"
    );
    mark
}

#[test]
fn the_undo_of_a_mark_whose_kept_transaction_s_link_moved_to_another_copy_is_refused_naming_it_and_changes_nothing()
 {
    let setup = setup();
    let bank = setup.bank();
    let mark = a_mark_whose_kept_transaction_s_link_moved(&setup, &bank);
    let before = setup.snapshot();

    let refused = setup.undo_mark(mark).unwrap_err();

    assert!(
        matches!(
            &refused,
            StorageError::UndoWouldCountTwice { batch, transactions, .. }
                if *batch == mark && *transactions == [TransactionId(3), TransactionId(1)]
        ),
        "{refused:?}"
    );
    assert_eq!(setup.counted(), (1, 400), "T3 never counts beside T1");
    assert_eq!(setup.snapshot(), before, "nothing changes");
    assert_eq!(
        count(
            &setup.path,
            "SELECT count(*) FROM batches WHERE undone_by_batch_id IS NOT NULL OR operation = 'undo'"
        ),
        0,
        "no batch is written and the mark stays standing"
    );
}

#[test]
fn a_refused_undo_of_a_mark_whose_kept_transaction_s_link_moved_counts_the_purchase_once_and_its_hint_offers_no_import()
 {
    let setup = setup();
    let bank = setup.bank();
    let mark = a_mark_whose_kept_transaction_s_link_moved(&setup, &bank);

    let refused = setup.undo_mark(mark).unwrap_err();

    assert_eq!(setup.counted(), (1, 400), "T1 counts the purchase once");
    let hint = crate::ops::OpError::from(refused).hint();
    let skill = include_str!("../../../skills/bagang/SKILL.md")
        .lines()
        .find(|line| line.starts_with("- `undo_would_count_twice`"))
        .unwrap();
    for text in [hint, skill] {
        assert!(!text.contains("file again"), "{text}");
        assert!(!text.contains("new copy"), "{text}");
        assert!(!text.contains("imports its file"), "{text}");
    }
}

#[test]
fn the_undo_of_a_mark_whose_kept_transaction_s_link_moved_stays_refused_once_the_provider_removes_that_identifier_while_a_file_keeps_the_copy_counted()
 {
    let setup = setup();
    let bank = setup.bank();
    let mark = a_mark_whose_kept_transaction_s_link_moved(&setup, &bank);
    setup.provider_update(&bank, vec![], &["p-2"]);
    assert_eq!(
        setup.counted(),
        (1, 400),
        "the file still reports the purchase on T1"
    );
    let before = setup.snapshot();

    let refused = setup.undo_mark(mark).unwrap_err();

    assert!(
        matches!(
            &refused,
            StorageError::UndoWouldCountTwice { batch, transactions, .. }
                if *batch == mark && *transactions == [TransactionId(3), TransactionId(1)]
        ),
        "{refused:?}"
    );
    assert_eq!(setup.snapshot(), before, "nothing changes");
}

#[test]
fn the_undo_of_a_mark_whose_kept_transaction_s_link_moved_is_accepted_once_the_kept_transaction_is_counted_again()
 {
    let setup = setup();
    let bank = setup.bank();
    let mark = a_mark_whose_kept_transaction_s_link_moved(&setup, &bank);
    setup.undo_mark(mark).unwrap_err();
    setup.sync(
        &bank,
        vec![provider("p-3", 400, "2026-12-01", "BUS", false)],
    );
    assert_eq!(
        provider_links(path(&setup)),
        [
            (1, "p-1".to_owned(), false),
            (2, "p-2".to_owned(), false),
            (1, "p-2".to_owned(), true),
            (2, "p-3".to_owned(), true),
        ],
        "the provider's new copy links T2, so T2 is counted again"
    );

    assert_eq!(setup.undo_mark(mark).unwrap(), 1);

    assert_eq!(
        crate::storage::testing::duplicates(path(&setup)),
        [None, None, None]
    );
    assert_eq!(
        setup.counted(),
        (3, 1200),
        "the provider reports two purchases, on T1 and T2, and T3 is the owner's own"
    );
}

#[test]
fn the_undo_of_a_mark_whose_kept_transaction_s_link_moved_to_a_copy_marked_since_is_refused_naming_the_transaction_those_lead_to()
 {
    let setup = setup();
    let bank = setup.bank();
    let mark = a_mark_whose_kept_transaction_s_link_moved(&setup, &bank);
    setup
        .import(
            setup.account,
            Format::Csv,
            vec![row(None, 400, "2026-12-05", "BUS")],
        )
        .unwrap();
    setup.mark(TransactionId(1), TransactionId(4));
    let before = setup.snapshot();

    let refused = setup.undo_mark(mark).unwrap_err();

    assert!(
        matches!(
            &refused,
            StorageError::UndoWouldCountTwice { batch, transactions, .. }
                if *batch == mark && *transactions == [TransactionId(3), TransactionId(4)]
        ),
        "{refused:?}"
    );
    assert_eq!(setup.snapshot(), before, "nothing changes");
}

/// T1 holds p-1 and a file row, T2 holds p-2, and T3 is a row of another account's file, all at 400 on 2026-12-01. The provider's removal of p-1 moves its p-2 link from T2 to T1, then the provider's new copy p-3 links T2, so each is counted again, before any mark.
fn a_move_then_a_new_copy(setup: &Setup, bank: &Bank) {
    setup.sync(
        bank,
        vec![
            provider("p-1", 400, "2026-12-01", "BUS", false),
            provider("p-2", 400, "2026-12-01", "BUS", false),
        ],
    );
    setup
        .import(
            bank.account,
            Format::Csv,
            vec![row(None, 400, "2026-12-01", "BUS")],
        )
        .unwrap();
    setup
        .import(
            setup.account,
            Format::Csv,
            vec![row(None, 400, "2026-12-01", "BUS")],
        )
        .unwrap();
    setup.provider_update(bank, vec![], &["p-1"]);
    setup.sync(bank, vec![provider("p-3", 400, "2026-12-01", "BUS", false)]);
    assert_eq!(
        provider_links(path(setup)),
        [
            (1, "p-1".to_owned(), false),
            (2, "p-2".to_owned(), false),
            (1, "p-2".to_owned(), true),
            (2, "p-3".to_owned(), true),
        ]
    );
    assert_eq!(setup.counted(), (3, 1200));
}

/// One sequence that ends in the owner's undo of a duplicate mark, and returns the mark's batch.
type Sequence = fn(&Setup, &Bank) -> crate::storage::BatchId;

/// How the undo answers: accepted, with the count and the total of the counted set after it, or refused naming the transaction it would count again and the transaction the kept one leads to.
type Answer = Result<(i64, i64), [TransactionId; 2]>;

#[test]
fn the_undo_of_a_mark_follows_only_the_link_moves_made_after_the_mark() {
    let cases: [(&str, Sequence, Answer); 7] = [
        (
            "a move before the mark",
            |setup, bank| {
                a_move_then_a_new_copy(setup, bank);
                let mark = setup.mark(TransactionId(3), TransactionId(2));
                setup.provider_update(bank, vec![], &["p-3"]);
                mark
            },
            Ok((2, 800)),
        ),
        (
            "a plain removal with no other copy",
            |setup, bank| {
                setup.sync(bank, vec![provider("p-1", 400, "2026-12-01", "BUS", false)]);
                setup
                    .import(
                        setup.account,
                        Format::Csv,
                        vec![row(None, 400, "2026-12-01", "BUS")],
                    )
                    .unwrap();
                let mark = setup.mark(TransactionId(2), TransactionId(1));
                setup.provider_update(bank, vec![], &["p-1"]);
                mark
            },
            Ok((1, 400)),
        ),
        (
            "a move after the mark",
            a_mark_whose_kept_transaction_s_link_moved,
            Err([TransactionId(3), TransactionId(1)]),
        ),
        (
            "a move before the mark that leads back to the marked transaction",
            |setup, bank| {
                a_move_then_a_new_copy(setup, bank);
                let mark = setup.mark(TransactionId(1), TransactionId(2));
                setup.provider_update(bank, vec![], &["p-3"]);
                mark
            },
            Ok((2, 800)),
        ),
        (
            "a move after the mark to a transaction no longer counted",
            |setup, bank| {
                let mark = a_mark_whose_kept_transaction_s_link_moved(setup, bank);
                setup.provider_update(bank, vec![], &["p-2"]);
                let file = crate::storage::testing::file_imports(path(setup))[0].id;
                setup.exclude(file).unwrap();
                assert_eq!(setup.counted(), (0, 0));
                mark
            },
            Err([TransactionId(3), TransactionId(1)]),
        ),
        (
            "a move before the mark, then one after it",
            |setup, bank| {
                a_move_then_a_new_copy(setup, bank);
                let mark = setup.mark(TransactionId(3), TransactionId(2));
                setup.provider_update(bank, vec![], &["p-2"]);
                assert_eq!(
                    provider_links(path(setup))[4..],
                    [(1, "p-3".to_owned(), true)],
                    "the removal of p-2 moved p-3 from T2 to T1"
                );
                mark
            },
            Err([TransactionId(3), TransactionId(1)]),
        ),
        (
            "a correction after the mark, which moves a link as a removal does",
            |setup, bank| {
                setup.sync(
                    bank,
                    vec![
                        provider("p-1", 400, "2026-12-01", "BUS", false),
                        provider("p-2", 400, "2026-12-01", "BUS", false),
                    ],
                );
                setup
                    .import(
                        bank.account,
                        Format::Csv,
                        vec![row(None, 400, "2026-12-01", "BUS")],
                    )
                    .unwrap();
                setup
                    .import(
                        setup.account,
                        Format::Csv,
                        vec![row(None, 400, "2026-12-01", "BUS")],
                    )
                    .unwrap();
                let mark = setup.mark(TransactionId(3), TransactionId(2));
                setup.provider_changes(
                    bank,
                    vec![],
                    vec![provider("p-1", 500, "2026-12-01", "BUS", false)],
                    &[],
                );
                assert!(
                    provider_links(path(setup)).contains(&(1, "p-2".to_owned(), true)),
                    "the correction of p-1 on T1, which the file also links, moved p-2 from T2 to T1"
                );
                mark
            },
            Err([TransactionId(3), TransactionId(1)]),
        ),
    ];
    let mut wrong = Vec::new();
    for (case, sequence, answer) in cases {
        let setup = setup();
        let bank = setup.bank();
        let mark = sequence(&setup, &bank);
        let before = setup.snapshot();
        let got = match setup.undo_mark(mark) {
            Ok(restored) => {
                assert_eq!(restored, 1, "{case}");
                Ok(setup.counted())
            }
            Err(StorageError::UndoWouldCountTwice {
                batch,
                transactions,
                ..
            }) => {
                assert_eq!(batch, mark, "{case}");
                assert_eq!(setup.snapshot(), before, "{case}: nothing changes");
                Err(transactions)
            }
            Err(other) => panic!("{case}: {other:?}"),
        };
        if got != answer.map_err(|named| named.to_vec()) {
            wrong.push(format!("{case}: expected {answer:?}, got {got:?}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The state of the row "a move after the mark to a transaction no longer counted" above: T1, which the moved link reached, has lost p-2 and its file is excluded, so nothing is counted. Returns the mark's batch and the exclusion's batch.
fn a_mark_whose_moved_link_reached_a_transaction_no_longer_counted(
    setup: &Setup,
    bank: &Bank,
) -> (crate::storage::BatchId, crate::storage::BatchId) {
    let mark = a_mark_whose_kept_transaction_s_link_moved(setup, bank);
    setup.provider_update(bank, vec![], &["p-2"]);
    let file = crate::storage::testing::file_imports(path(setup))[0].id;
    let (Some(exclusion), true) = setup.exclude(file).unwrap() else {
        panic!("the import was not excluded");
    };
    assert_eq!(setup.counted(), (0, 0));
    (mark, exclusion)
}

/// A step that counts the purchase again after the exclusion named, given its batch.
type FollowUp = fn(&Setup, &Bank, crate::storage::BatchId);

#[test]
fn the_undo_of_a_mark_whose_moved_link_reached_a_transaction_no_longer_counted_stays_refused_whatever_counts_the_purchase_again()
 {
    let follow_ups: [(&str, FollowUp); 4] = [
        ("the owner undoes the exclusion", |setup, _, exclusion| {
            setup.undo_exclusion(exclusion).unwrap();
        }),
        ("the provider sends p-2 again", |setup, bank, _| {
            setup.sync(bank, vec![provider("p-2", 400, "2026-12-01", "BUS", false)]);
        }),
        (
            "the provider sends the purchase under a new identifier",
            |setup, bank, _| {
                setup.sync(bank, vec![provider("p-9", 400, "2026-12-01", "BUS", false)]);
            },
        ),
        (
            "the owner imports the bank's file again",
            |setup, bank, _| {
                setup
                    .import(
                        bank.account,
                        Format::Csv,
                        vec![row(None, 400, "2026-12-01", "BUS")],
                    )
                    .unwrap();
            },
        ),
    ];
    for (case, follow_up) in follow_ups {
        let setup = setup();
        let bank = setup.bank();
        let (mark, exclusion) =
            a_mark_whose_moved_link_reached_a_transaction_no_longer_counted(&setup, &bank);
        assert!(
            matches!(
                setup.undo_mark(mark),
                Err(StorageError::UndoWouldCountTwice { .. })
            ),
            "{case}: nothing counts the purchase, and the undo is refused"
        );
        follow_up(&setup, &bank, exclusion);
        assert_eq!(
            setup.counted(),
            (1, 400),
            "{case}: the purchase counts again once"
        );
        let before = setup.snapshot();
        assert!(
            matches!(
                setup.undo_mark(mark),
                Err(StorageError::UndoWouldCountTwice { .. })
            ),
            "{case}: T3 never counts beside the copy that counts the purchase again"
        );
        assert_eq!(setup.snapshot(), before, "{case}: nothing changes");
    }
}

#[test]
fn the_hint_of_a_refused_undo_of_a_mark_says_the_purchase_is_counted_through_the_transaction_named_only_while_it_is_counted()
 {
    let setup = setup();
    let bank = setup.bank();
    let (mark, _) = a_mark_whose_moved_link_reached_a_transaction_no_longer_counted(&setup, &bank);

    let refused = setup.undo_mark(mark).unwrap_err();

    let hint = crate::ops::OpError::from(refused).hint();
    let skill = include_str!("../../../skills/bagang/SKILL.md")
        .lines()
        .find(|line| line.starts_with("- `undo_would_count_twice`"))
        .unwrap();
    for text in [hint, skill] {
        assert!(
            !text.contains(
                "on the path the purchase is counted through the second transaction named"
            ) && !text.contains(
                "on the path, the purchase is counted through the second transaction named"
            ),
            "no claim that holds only while that transaction is counted is made in every state: {text}"
        );
        assert!(
            text.contains(
                "while the second transaction named is counted, the purchase is counted through it"
            ),
            "{text}"
        );
        assert!(
            text.contains("while it is not, nothing counts the purchase"),
            "{text}"
        );
        assert!(text.contains("undo that exclusion"), "{text}");
    }
}

// The owner's undo of a mark whose marked transaction an import reports again (ADR-0006 decisions 2, 9 and 13).

/// T1, the provider's p-1 at 400 on 2026-12-01; T2, the same purchase as a row of another account's file, marked by the owner as a duplicate of T1; then that file imported again, whose row no match links to marked T2, so it is stored as T3. Returns the mark's batch and the second import.
fn a_mark_then_the_marked_row_s_file_imported_again(
    setup: &Setup,
    bank: &Bank,
) -> (crate::storage::BatchId, ImportId) {
    setup.sync(bank, vec![provider("p-1", 400, "2026-12-01", "BUS", false)]);
    setup
        .import(
            setup.account,
            Format::Csv,
            vec![row(None, 400, "2026-12-01", "BUS")],
        )
        .unwrap();
    let mark = setup.mark(TransactionId(2), TransactionId(1));
    let again = setup
        .import(
            setup.account,
            Format::Csv,
            vec![row(None, 400, "2026-12-01", "BUS")],
        )
        .unwrap();
    assert_eq!(
        (again.added, again.linked),
        (1, 0),
        "a marked transaction is never matched"
    );
    assert_eq!(
        setup.counted(),
        (2, 800),
        "T1 and the file row's new copy T3"
    );
    (mark, again.import)
}

#[test]
fn the_undo_of_a_mark_whose_marked_row_s_file_was_imported_again_is_refused_naming_both_copies_of_the_row_and_changes_nothing()
 {
    let setup = setup();
    let bank = setup.bank();
    let (mark, _) = a_mark_then_the_marked_row_s_file_imported_again(&setup, &bank);
    let before = setup.snapshot();

    let refused = setup.undo_mark(mark).unwrap_err();

    assert!(
        matches!(
            &refused,
            StorageError::UndoWouldCountTwice { batch, transactions, .. }
                if *batch == mark && *transactions == [TransactionId(2), TransactionId(3)]
        ),
        "{refused:?}"
    );
    assert_eq!(
        setup.counted(),
        (2, 800),
        "the file's row never counts twice"
    );
    assert_eq!(setup.snapshot(), before, "nothing changes");
    assert_counted_copies_hint(refused);

    // T3 is one more copy of the purchase the mark kept on T1, so the owner marks it as a duplicate of T1 too.
    setup.mark(TransactionId(3), TransactionId(1));
    assert_eq!(setup.counted(), (1, 400), "the purchase counts once, on T1");
}

/// What the hint and the Skill line say of a refused undo of a mark whose marked transaction would count beside copies a source reported while the mark stood: the copies named count the marked transaction's row already, so the mark stays, and a copy named that is also a copy of the purchase the mark kept can be marked as a duplicate of the kept transaction too. They never say the count is right, and name no step that could stop another purchase from counting, such as an exclusion.
fn assert_counted_copies_hint(refused: StorageError) {
    const SAID: &str = "already count the marked transaction's row as often as any live source reports it, so the mark stays";
    const STEP: &str = "is also a copy of the purchase the mark kept";
    let hint = crate::ops::OpError::from(refused).hint();
    assert!(hint.contains(SAID), "{hint}");
    assert!(hint.contains(STEP), "{hint}");
    assert!(
        hint.contains("as a duplicate of the kept transaction too"),
        "{hint}"
    );
    assert!(!hint.contains("nothing is left"), "{hint}");
    assert!(!hint.contains("exclude"), "{hint}");
    assert!(!hint.contains("later mark"), "{hint}");
    let skill = skill_line();
    let sentence = skill
        .split(". ")
        .find(|sentence| sentence.contains(SAID))
        .unwrap_or_else(|| panic!("{skill}"));
    assert!(sentence.contains(STEP), "{sentence}");
    assert!(
        sentence.contains("as a duplicate of the kept transaction too"),
        "{sentence}"
    );
    assert!(!sentence.contains("nothing is left"), "{sentence}");
    assert!(!sentence.contains("exclude"), "{sentence}");
}

/// The Skill line for `undo_would_count_twice`.
fn skill_line() -> &'static str {
    include_str!("../../../skills/bagang/SKILL.md")
        .lines()
        .find(|line| line.starts_with("- `undo_would_count_twice`"))
        .unwrap()
}

/// The hint's step when no other import reports a copy named, and the Skill line's (ADR-0006 decision 13).
const MARK_ONE_AND_REPEAT: &str = "mark one copy the import reports as a duplicate of a copy named of the same amount and posted date that another live source reports, then undo again, and repeat only while the undo is refused";
const MARKS_ONE_AND_REPEATS: &str = "marks one copy the import reports as a duplicate of a copy named of the same amount and posted date that another live source reports, then undoes again, and repeats only while the undo is refused";

/// What the hint and the Skill line say of a refused undo of an exclusion: exclude the other import that reports a copy named, never the one being included again, or, when no other import reports one, mark one copy the import reports as a duplicate of a copy named of the same amount and posted date that another live source reports, undo again, and repeat only while the undo is refused (ADR-0006 decision 13).
fn assert_inclusion_hint(refused: StorageError) {
    assert!(
        matches!(
            &refused,
            StorageError::UndoWouldCountTwice {
                cause: crate::storage::CountedTwice::Copies,
                ..
            }
        ),
        "{refused:?}"
    );
    let hint = crate::ops::OpError::from(refused).hint();
    for said in [
        "exclude the other import that reports one of them, then undo again",
        &format!("when no other import reports one of them, {MARK_ONE_AND_REPEAT}"),
    ] {
        assert!(hint.contains(said), "{hint}");
    }
    let skill = skill_line();
    for said in [
        "the owner excludes the other import that reports one of them, then undoes again",
        &format!("when no other import reports one of them, the owner {MARKS_ONE_AND_REPEATS}"),
    ] {
        assert!(skill.contains(said), "{skill}");
    }
    let record = include_str!("../../../docs/decisions/0006-duplicate-removal.md");
    assert!(record.contains(MARKS_ONE_AND_REPEATS), "decision 13");
}

#[test]
fn the_undo_of_a_mark_refused_beside_a_provider_copy_names_no_step_that_stops_another_row_of_the_marked_row_s_file_from_counting()
 {
    let setup = setup();
    let bank = setup.bank();
    setup.sync(
        &bank,
        vec![provider("p-1", 400, "2026-12-01", "BUS", false)],
    );
    setup
        .import(
            bank.account,
            Format::Csv,
            vec![
                row(None, 400, "2026-12-05", "BUS"),
                row(None, 70, "2026-12-05", "CAFE"),
            ],
        )
        .unwrap();
    let mark = setup.mark(TransactionId(2), TransactionId(1));
    setup.sync(
        &bank,
        vec![provider("p-2", 400, "2026-12-05", "BUS", false)],
    );
    assert_eq!(setup.counted(), (3, 870), "T1, CAFE on T3, and p-2 on T4");
    let before = setup.snapshot();

    let refused = setup.undo_mark(mark).unwrap_err();

    assert!(
        matches!(
            &refused,
            StorageError::UndoWouldCountTwice { batch, transactions, .. }
                if *batch == mark && *transactions == [TransactionId(2), TransactionId(4)]
        ),
        "{refused:?}"
    );
    assert_eq!(setup.snapshot(), before, "nothing changes");
    assert_eq!(setup.counted(), (3, 870), "each purchase counts once");
    assert_counted_copies_hint(refused);
}

#[test]
fn the_undo_of_a_mark_whose_marked_row_the_provider_reported_in_its_account_while_the_mark_stood_is_refused_naming_both_copies()
 {
    let setup = setup();
    let bank = setup.bank();
    setup.sync(
        &bank,
        vec![provider("p-1", 400, "2026-12-01", "BUS", false)],
    );
    let file = setup
        .import(
            bank.account,
            Format::Csv,
            vec![row(None, 400, "2026-12-05", "BUS")],
        )
        .unwrap();
    assert_eq!(file.added, 1, "the file's row is T2, on another date");
    let mark = setup.mark(TransactionId(2), TransactionId(1));
    setup.sync(
        &bank,
        vec![provider("p-2", 400, "2026-12-05", "BUS", false)],
    );
    assert_eq!(
        setup.counted(),
        (2, 800),
        "no match links marked T2, so p-2 is T3"
    );
    let before = setup.snapshot();

    let refused = setup.undo_mark(mark).unwrap_err();

    assert!(
        matches!(
            &refused,
            StorageError::UndoWouldCountTwice { batch, transactions, .. }
                if *batch == mark && *transactions == [TransactionId(2), TransactionId(3)]
        ),
        "{refused:?}"
    );
    assert_eq!(setup.snapshot(), before, "nothing changes");
    assert_counted_copies_hint(refused);
    setup.exclude(file.import).unwrap();
    assert_eq!(
        setup.undo_mark(mark).unwrap(),
        1,
        "once the file is excluded, T2 counts nothing"
    );
    assert_eq!(setup.counted(), (2, 800));
}

#[test]
fn the_hint_of_a_refused_undo_of_a_mark_whose_kept_transaction_was_marked_since_names_the_later_mark_even_when_both_named_are_copies_of_one_purchase()
 {
    let setup = setup();
    let bank = setup.bank();
    setup.sync(
        &bank,
        vec![
            provider("p-1", 400, "2026-12-01", "BUS", false),
            provider("p-2", 400, "2026-12-01", "BUS", false),
            provider("p-3", 400, "2026-12-01", "BUS", false),
        ],
    );
    let first = setup.mark(TransactionId(1), TransactionId(2));
    setup.mark(TransactionId(2), TransactionId(3));
    let before = setup.snapshot();

    let refused = setup.undo_mark(first).unwrap_err();

    assert!(
        matches!(
            &refused,
            StorageError::UndoWouldCountTwice { batch, transactions, .. }
                if *batch == first && *transactions == [TransactionId(1), TransactionId(3)]
        ),
        "{refused:?}"
    );
    assert_eq!(setup.snapshot(), before, "nothing changes");
    let hint = crate::ops::OpError::from(refused).hint();
    assert!(hint.contains("undo each later mark on that path"), "{hint}");
    assert!(!hint.contains("exclude an import"), "{hint}");
}

#[test]
fn the_undo_of_a_mark_whose_marked_row_s_file_was_imported_again_is_accepted_once_that_import_is_excluded()
 {
    let setup = setup();
    let bank = setup.bank();
    let (mark, again) = a_mark_then_the_marked_row_s_file_imported_again(&setup, &bank);
    setup.exclude(again).unwrap();

    assert_eq!(setup.undo_mark(mark).unwrap(), 1);

    assert_eq!(
        setup.counted(),
        (2, 800),
        "T1 and the file's row, once, on T2"
    );
}

#[test]
fn the_undo_of_a_mark_by_mistake_of_one_of_two_real_purchases_a_file_reports_is_accepted() {
    let setup = setup();
    let bank = setup.bank();
    setup.sync(
        &bank,
        vec![provider("p-1", 400, "2026-12-01", "BUS", false)],
    );
    setup
        .import(
            setup.account,
            Format::Csv,
            vec![
                row(None, 400, "2026-12-01", "BUS"),
                row(None, 400, "2026-12-01", "BUS"),
            ],
        )
        .unwrap();
    let mark = setup.mark(TransactionId(2), TransactionId(1));
    assert_eq!(setup.counted(), (2, 800));

    assert_eq!(setup.undo_mark(mark).unwrap(), 1);

    assert_eq!(
        setup.counted(),
        (3, 1200),
        "the file reports two purchases, and they stay two"
    );
}

#[test]
fn the_undo_of_a_mark_whose_kept_transaction_s_link_moved_and_whose_marked_row_s_file_was_imported_again_stays_refused_once_the_kept_transaction_is_counted_again()
 {
    let setup = setup();
    let bank = setup.bank();
    let mark = a_mark_whose_kept_transaction_s_link_moved(&setup, &bank);
    setup.undo_mark(mark).unwrap_err();
    let again = setup
        .import(
            setup.account,
            Format::Csv,
            vec![row(None, 400, "2026-12-01", "BUS")],
        )
        .unwrap();
    assert_eq!(again.added, 1, "the marked row's copy is stored as T4");
    setup.sync(
        &bank,
        vec![provider("p-3", 400, "2026-12-01", "BUS", false)],
    );
    assert_eq!(
        setup.counted(),
        (3, 1200),
        "T1 and T2 from the provider, and T4"
    );
    let before = setup.snapshot();

    let refused = setup.undo_mark(mark).unwrap_err();

    assert!(
        matches!(
            &refused,
            StorageError::UndoWouldCountTwice { batch, transactions, .. }
                if *batch == mark && *transactions == [TransactionId(3), TransactionId(4)]
        ),
        "{refused:?}"
    );
    assert_eq!(setup.snapshot(), before, "nothing changes");
}

/// An import of the file whose row a mark covers: the first, or the same file imported again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MarkedFile {
    First,
    Again,
}

/// One step of the owner's work around the mark of a file row as a duplicate of the provider's copy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MarkStep {
    Mark,
    ImportAgain,
    Exclude(MarkedFile),
    UndoMark,
    UndoExclusion(MarkedFile),
}

/// What the owner has done, as far as the count of the file's row depends on it.
#[derive(Clone, Copy, Default)]
struct MarkModel {
    marked: bool,
    /// Whether the file was imported again, and whether that import stored a new transaction, T3, because T2 was marked then (ADR-0006 decision 2).
    again: Option<bool>,
    excluded: [bool; 2],
}

impl MarkModel {
    /// How many transactions count the file's row: T2 while it is not marked and an import links it live, and T3 while its import is live.
    fn row_counted(self) -> usize {
        let again_live = self.again.is_some() && !self.excluded[1];
        let t2 = !self.marked && (!self.excluded[0] || (self.again == Some(false) && again_live));
        let t3 = self.again == Some(true) && again_live;
        usize::from(t2) + usize::from(t3)
    }

    fn apply(mut self, step: MarkStep) -> Self {
        match step {
            MarkStep::Mark => self.marked = true,
            MarkStep::UndoMark => self.marked = false,
            MarkStep::ImportAgain => self.again = Some(self.marked),
            MarkStep::Exclude(file) => self.excluded[file as usize] = true,
            MarkStep::UndoExclusion(file) => self.excluded[file as usize] = false,
        }
        self
    }
}

/// Every order of the steps, each once, where a mark is made before its undo, the file is imported again before that import is excluded, and an import is excluded before the undo of its exclusion.
fn every_mark_order() -> Vec<Vec<MarkStep>> {
    const STEPS: [MarkStep; 7] = [
        MarkStep::Mark,
        MarkStep::ImportAgain,
        MarkStep::Exclude(MarkedFile::First),
        MarkStep::Exclude(MarkedFile::Again),
        MarkStep::UndoMark,
        MarkStep::UndoExclusion(MarkedFile::First),
        MarkStep::UndoExclusion(MarkedFile::Again),
    ];
    let after = |step: MarkStep| match step {
        MarkStep::UndoMark => Some(MarkStep::Mark),
        MarkStep::Exclude(MarkedFile::Again) => Some(MarkStep::ImportAgain),
        MarkStep::UndoExclusion(file) => Some(MarkStep::Exclude(file)),
        _ => None,
    };
    let mut orders: Vec<Vec<MarkStep>> = vec![vec![]];
    for _ in STEPS {
        let mut longer = Vec::new();
        for order in &orders {
            for step in STEPS {
                if !order.contains(&step) && after(step).is_none_or(|first| order.contains(&first))
                {
                    longer.push([order.as_slice(), &[step]].concat());
                }
            }
        }
        orders = longer;
    }
    orders
}

#[test]
fn a_mark_the_marked_row_s_file_imported_again_their_exclusions_and_their_undo_count_the_row_at_most_once_in_every_order()
 {
    let orders = every_mark_order();
    assert_eq!(orders.len(), 210);
    let mut wrong = Vec::new();
    for order in orders {
        let setup = setup();
        let bank = setup.bank();
        setup.sync(
            &bank,
            vec![provider("p-1", 400, "2026-12-01", "BUS", false)],
        );
        let first = setup
            .import(
                setup.account,
                Format::Csv,
                vec![row(None, 400, "2026-12-01", "BUS")],
            )
            .unwrap()
            .import;
        let mut imports = [first, first];
        let mut exclusions = [None; 2];
        let mut mark = None;
        let mut model = MarkModel::default();
        for (done, &step) in order.iter().enumerate() {
            let next = model.apply(step);
            let before = setup.snapshot();
            let answer = match step {
                MarkStep::Mark => {
                    mark = Some(setup.mark(TransactionId(2), TransactionId(1)));
                    Ok(())
                }
                MarkStep::ImportAgain => {
                    imports[1] = setup
                        .import(
                            setup.account,
                            Format::Csv,
                            vec![row(None, 400, "2026-12-01", "BUS")],
                        )
                        .unwrap()
                        .import;
                    Ok(())
                }
                MarkStep::Exclude(file) => {
                    exclusions[file as usize] = setup.exclude(imports[file as usize]).unwrap().0;
                    Ok(())
                }
                MarkStep::UndoMark => setup.undo_mark(mark.unwrap()).map(|_| ()),
                MarkStep::UndoExclusion(file) => setup
                    .undo_exclusion(exclusions[file as usize].unwrap())
                    .map(|_| ()),
            };
            let steps = &order[..=done];
            match answer {
                Ok(()) => model = next,
                Err(StorageError::UndoWouldCountTwice { .. }) => {
                    if next.row_counted() < 2 {
                        wrong.push(format!(
                            "{steps:?}: refused an undo that counts the row once"
                        ));
                    }
                    if setup.snapshot() != before {
                        wrong.push(format!("{steps:?}: a refusal changed the data"));
                    }
                }
                Err(other) => panic!("{steps:?}: {other:?}"),
            }
            let stored = transactions(path(&setup));
            let counted_in = |account: AccountId| {
                stored
                    .iter()
                    .filter(|transaction| transaction.account == account && transaction.counted)
                    .count()
            };
            if counted_in(bank.account) != 1 {
                wrong.push(format!(
                    "{steps:?}: the provider's purchase counted {} times",
                    counted_in(bank.account)
                ));
            }
            if model.row_counted() > 1 {
                wrong.push(format!(
                    "{steps:?}: accepted a step that counts the file's row twice"
                ));
            } else if counted_in(setup.account) != model.row_counted() {
                wrong.push(format!(
                    "{steps:?}: the file's row counted {} times, {} expected",
                    counted_in(setup.account),
                    model.row_counted()
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

// A file's two equal purchases beside a provider copy a correction rewrote onto their amount and posted date (ADR-0006 decisions 6, 9 and 13, issue #179).

/// The provider's `p-1` at 400 as T1, then a file in the same account with two real purchases of 450 on 2026-12-01 as T2 and T3, then the file excluded and `p-1` corrected to 450, which rewrites T1 since only the connection links it. Returns the file's import and the exclusion's batch.
fn two_file_purchases_excluded_then_the_provider_copy_corrected_onto_them(
    setup: &Setup,
    bank: &Bank,
) -> (ImportId, crate::storage::BatchId) {
    setup.sync(bank, vec![provider("p-1", 400, "2026-12-01", "BUS", false)]);
    let file = two_file_purchases_at_450(setup, bank);
    let (Some(exclusion), true) = setup.exclude(file).unwrap() else {
        panic!("the import was not excluded");
    };
    correct_p1(setup, bank, &[]);
    assert_eq!(
        amounts(setup),
        [(450, true), (450, false), (450, false)],
        "the correction rewrites T1, and the excluded file's copies are not counted"
    );
    (file, exclusion)
}

/// A file in the bank's account with two real purchases of 450 on 2026-12-01.
fn two_file_purchases_at_450(setup: &Setup, bank: &Bank) -> ImportId {
    setup
        .import(
            bank.account,
            Format::Csv,
            vec![
                row(None, 450, "2026-12-01", "BUS"),
                row(None, 450, "2026-12-01", "BUS"),
            ],
        )
        .unwrap()
        .import
}

#[test]
fn undoing_the_exclusion_of_a_file_s_two_equal_purchases_beside_a_corrected_provider_copy_is_accepted_after_one_mark()
 {
    let setup = setup();
    let bank = setup.bank();
    let (_, exclusion) =
        two_file_purchases_excluded_then_the_provider_copy_corrected_onto_them(&setup, &bank);
    let before = setup.snapshot();

    let refused = setup.undo_exclusion(exclusion).unwrap_err();

    assert!(
        matches!(
            &refused,
            StorageError::UndoWouldCountTwice { batch, transactions, .. }
                if *batch == exclusion
                    && *transactions == [TransactionId(1), TransactionId(2), TransactionId(3)]
        ),
        "3 counted against the 2 the file reports: {refused:?}"
    );
    assert_inclusion_hint(refused);
    assert_eq!(setup.snapshot(), before, "nothing changes");

    mark(&setup, 2, 1);
    setup.undo_exclusion(exclusion).unwrap();

    assert_eq!(
        setup.counted(),
        (2, 900),
        "the file reports two purchases, the provider one of them"
    );
}

#[test]
fn following_the_hint_of_a_refused_undo_of_an_exclusion_literally_ends_at_the_file_s_two_purchases()
{
    let setup = setup();
    let bank = setup.bank();
    let (file, exclusion) =
        two_file_purchases_excluded_then_the_provider_copy_corrected_onto_them(&setup, &bank);

    let marks = follow_the_inclusion_hint(&setup, file, exclusion);

    assert_eq!(marks, [(2, 1)], "one mark, as many as needed and no more");
    assert_eq!(setup.counted(), (2, 900));
}

/// Follows the hint of a refused undo of the exclusion `exclusion` of `file` literally, when no other import reports a copy named: marks one copy the import reports as a duplicate of a copy named of the same amount and posted date that another live source reports, then undoes again, and repeats only while the undo is refused. Returns each mark made, as (marked, kept), in order.
fn follow_the_inclusion_hint(
    setup: &Setup,
    file: ImportId,
    exclusion: crate::storage::BatchId,
) -> Vec<(i64, i64)> {
    let file_links: Vec<i64> = setup
        .all_links()
        .into_iter()
        .filter(|&(_, _, import)| import == Some(file.0))
        .map(|(transaction, _, _)| transaction)
        .collect();
    let mut marks = Vec::new();
    loop {
        let refused = match setup.undo_exclusion(exclusion) {
            Ok(_) => return marks,
            Err(refused) => refused,
        };
        let StorageError::UndoWouldCountTwice {
            transactions: names,
            ..
        } = &refused
        else {
            panic!("{refused:?}");
        };
        let named: Vec<_> = transactions(path(setup))
            .into_iter()
            .filter(|stored| names.contains(&stored.id))
            .collect();
        assert_inclusion_hint(refused);
        let (copy, kept) = named
            .iter()
            .filter(|copy| file_links.contains(&copy.id.0))
            .find_map(|copy| {
                named
                    .iter()
                    .find(|kept| {
                        !file_links.contains(&kept.id.0)
                            && (kept.account, kept.amount, &kept.posted_date)
                                == (copy.account, copy.amount, &copy.posted_date)
                    })
                    .map(|kept| (copy.id.0, kept.id.0))
            })
            .unwrap();
        mark(setup, copy, kept);
        marks.push((copy, kept));
        assert!(
            marks.len() <= 4,
            "the undo is still refused after {marks:?}"
        );
    }
}

#[test]
fn following_the_hint_of_a_refused_undo_of_an_exclusion_pairs_the_copies_of_each_amount_and_ends_at_the_purchases_each_source_reports()
 {
    let setup = setup();
    let bank = setup.bank();
    setup.sync(
        &bank,
        vec![
            provider("p-1", 400, "2026-12-01", "BUS", false),
            provider("p-2", 300, "2026-12-01", "BUS", false),
        ],
    );
    let file = setup
        .import(
            bank.account,
            Format::Csv,
            vec![
                row(None, 450, "2026-12-01", "BUS"),
                row(None, 500, "2026-12-01", "BUS"),
            ],
        )
        .unwrap()
        .import;
    let (Some(exclusion), true) = setup.exclude(file).unwrap() else {
        panic!("the import was not excluded");
    };
    setup.provider_changes(
        &bank,
        vec![],
        vec![
            provider("p-1", 500, "2026-12-01", "BUS", false),
            provider("p-2", 450, "2026-12-01", "BUS", false),
        ],
        &[],
    );
    assert_eq!(
        amounts(&setup),
        [(500, true), (450, true), (450, false), (500, false)],
        "no other source links T1 or T2, so the corrections rewrite them"
    );
    let before = setup.snapshot();

    let refused = setup.undo_exclusion(exclusion).unwrap_err();

    assert!(
        matches!(
            &refused,
            StorageError::UndoWouldCountTwice { batch, transactions, .. }
                if *batch == exclusion
                    && *transactions
                        == [TransactionId(1), TransactionId(2), TransactionId(3), TransactionId(4)]
        ),
        "{refused:?}"
    );
    assert_eq!(setup.snapshot(), before, "nothing changes");
    // The step names the amount and posted date, so T3 at 450 is never marked as a duplicate of T1 at 500, which would count T2 and T4 beside T1: (3, 1450).
    let hint = crate::ops::OpError::from(refused).hint();
    assert!(
        hint.contains("of the same amount and posted date"),
        "{hint}"
    );
    assert!(
        skill_line().contains("of the same amount and posted date"),
        "{}",
        skill_line()
    );

    let marks = follow_the_inclusion_hint(&setup, file, exclusion);

    assert_eq!(
        marks,
        [(3, 2), (4, 1)],
        "one mark for each amount: the undo is refused again naming T1 and T4 after the first"
    );
    assert_eq!(
        setup.counted(),
        (2, 950),
        "the file and the provider each report one purchase at 450 and one at 500"
    );
}

#[test]
fn the_count_of_an_owner_undo_reads_each_transaction_and_link_at_most_once() {
    let setup = setup();
    let conn = rusqlite::Connection::open(&setup.path).unwrap();
    let plan: Vec<String> = conn
        .prepare(&format!(
            "EXPLAIN QUERY PLAN {}",
            crate::storage::owner_undo::COUNTED_BEYOND_REPORTED
        ))
        .unwrap()
        .query_map(rusqlite::params!["[1]"], |row| row.get(3))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert!(
        !plan
            .iter()
            .any(|step| step.starts_with("SCAN transactions") || step.starts_with("SCAN marked")),
        "{plan:#?}"
    );
    assert_eq!(
        plan.iter()
            .filter(|step| step.starts_with("SCAN transaction_links"))
            .count(),
        1,
        "the rows marked as a duplicate of a copy are found in one pass over the links: {plan:#?}"
    );
}

#[test]
fn undoing_an_exclusion_stays_refused_when_a_file_row_is_marked_onto_a_purchase_outside_the_copies()
{
    let setup = setup();
    let bank = setup.bank();
    setup.sync(
        &bank,
        vec![
            provider("p-1", 400, "2026-12-01", "BUS", false),
            provider("p-2", 500, "2026-12-01", "BUS", false),
        ],
    );
    let file = two_file_purchases_at_450(&setup, &bank);
    // The owner says T3, a row at 450, is the provider's purchase at 500 (decision 9 allows another amount).
    mark(&setup, 3, 2);
    let (Some(exclusion), true) = setup.exclude(file).unwrap() else {
        panic!("the import was not excluded");
    };
    correct_p1(&setup, &bank, &[]);
    assert_eq!(setup.counted(), (2, 950), "T1 at 450 and T2 at 500");
    let before = setup.snapshot();

    let refused = setup.undo_exclusion(exclusion).unwrap_err();

    // The file's other row at 450, T4, is the one purchase at 450 the file reports, since T3 is counted through T2 at 500; the provider reports one at 450 too, T1. Accepting would count T1 and T4 against a most of 1, the purchase twice; counting every row the file links, marked or not, would see 2 and accept.
    assert!(
        matches!(
            &refused,
            StorageError::UndoWouldCountTwice { batch, transactions, .. }
                if *batch == exclusion && *transactions == [TransactionId(1), TransactionId(4)]
        ),
        "{refused:?}"
    );
    assert_eq!(setup.snapshot(), before, "nothing changes");
}

#[test]
fn undoing_the_mark_by_mistake_of_one_of_a_file_s_two_purchases_beside_a_corrected_provider_copy_is_accepted()
 {
    let setup = setup();
    let bank = setup.bank();
    let (_, exclusion) =
        two_file_purchases_excluded_then_the_provider_copy_corrected_onto_them(&setup, &bank);
    let second = setup.mark(TransactionId(2), TransactionId(1));
    let third = setup.mark(TransactionId(3), TransactionId(1));
    setup.undo_exclusion(exclusion).unwrap();
    assert_eq!(setup.counted(), (1, 450));

    setup.undo_mark(third).unwrap();

    assert_eq!(
        setup.counted(),
        (2, 900),
        "two purchases one source reports stay two, so the undo of a mark made by mistake on one of them is accepted"
    );

    let before = setup.snapshot();
    let refused = setup.undo_mark(second).unwrap_err();
    assert!(
        matches!(
            &refused,
            StorageError::UndoWouldCountTwice { batch, transactions, cause: crate::storage::CountedTwice::Reported }
                if *batch == second
                    && *transactions == [TransactionId(1), TransactionId(2), TransactionId(3)]
        ),
        "3 counted against the 2 the file reports: {refused:?}"
    );
    assert_eq!(setup.snapshot(), before, "nothing changes");
    assert_eq!(setup.counted(), (2, 900));
}

#[test]
fn undoing_the_exclusions_of_two_imports_of_the_same_two_purchases_beside_a_corrected_provider_copy_counts_them_as_two()
 {
    let setup = setup();
    let bank = setup.bank();
    setup.sync(
        &bank,
        vec![provider("p-1", 400, "2026-12-01", "BUS", false)],
    );
    let first = two_file_purchases_at_450(&setup, &bank);
    let again = two_file_purchases_at_450(&setup, &bank);
    assert_eq!(
        setup.counted(),
        (3, 1300),
        "the second import links T2 and T3"
    );
    let (Some(first_exclusion), true) = setup.exclude(first).unwrap() else {
        panic!("the import was not excluded");
    };
    let (Some(again_exclusion), true) = setup.exclude(again).unwrap() else {
        panic!("the import was not excluded");
    };
    correct_p1(&setup, &bank, &[]);
    assert_eq!(setup.counted(), (1, 450));

    let refused = setup.undo_exclusion(first_exclusion).unwrap_err();
    assert!(
        matches!(&refused, StorageError::UndoWouldCountTwice { transactions, .. }
            if *transactions == [TransactionId(1), TransactionId(2), TransactionId(3)]),
        "{refused:?}"
    );
    mark(&setup, 2, 1);
    setup.undo_exclusion(first_exclusion).unwrap();
    assert_eq!(setup.counted(), (2, 900));

    setup.undo_exclusion(again_exclusion).unwrap();
    assert_eq!(
        setup.counted(),
        (2, 900),
        "the second import reports the same two purchases"
    );
}

#[test]
fn undoing_the_exclusion_of_a_file_s_two_purchases_a_provider_reports_both_of_counts_them_as_two() {
    let setup = setup();
    let bank = setup.bank();
    setup.sync(
        &bank,
        vec![
            provider("p-1", 400, "2026-12-01", "BUS", false),
            provider("p-2", 450, "2026-12-01", "BUS", false),
        ],
    );
    let file = two_file_purchases_at_450(&setup, &bank);
    assert_eq!(
        setup.counted(),
        (3, 1300),
        "the first row links T2, the second is T3"
    );
    let (Some(exclusion), true) = setup.exclude(file).unwrap() else {
        panic!("the import was not excluded");
    };
    correct_p1(&setup, &bank, &[]);
    assert_eq!(
        setup.counted(),
        (2, 900),
        "the provider reports both purchases"
    );

    let refused = setup.undo_exclusion(exclusion).unwrap_err();
    assert!(
        matches!(&refused, StorageError::UndoWouldCountTwice { transactions, .. }
            if *transactions == [TransactionId(1), TransactionId(2), TransactionId(3)]),
        "3 counted against the 2 each source reports: {refused:?}"
    );
    mark(&setup, 3, 1);
    setup.undo_exclusion(exclusion).unwrap();
    assert_eq!(setup.counted(), (2, 900));

    let plain = self::setup();
    let bank = plain.bank();
    plain.sync(
        &bank,
        vec![
            provider("p-1", 450, "2026-12-01", "BUS", false),
            provider("p-2", 450, "2026-12-01", "BUS", false),
        ],
    );
    let file = two_file_purchases_at_450(&plain, &bank);
    let (Some(exclusion), true) = plain.exclude(file).unwrap() else {
        panic!("the import was not excluded");
    };
    plain.undo_exclusion(exclusion).unwrap();
    assert_eq!(plain.counted(), (2, 900), "each row links a provider copy");
}

#[test]
fn a_correction_after_a_mark_across_amounts_keeps_counting_a_live_file_s_two_purchases() {
    let setup = setup();
    let bank = setup.bank();
    setup.sync(
        &bank,
        vec![provider("p-1", 400, "2026-12-01", "BUS", false)],
    );
    two_file_purchases_at_450(&setup, &bank);
    let marked = setup.mark(TransactionId(2), TransactionId(1));
    assert_eq!(setup.counted(), (2, 850));

    correct_p1(&setup, &bank, &[]);
    assert_eq!(
        setup.counted(),
        (2, 900),
        "the file reports two purchases, and T2 is the provider's"
    );
    assert_eq!(
        amounts(&setup),
        [(450, true), (450, false), (450, true)],
        "the provider's link stays on T1, where the mark joined T2"
    );

    let refused = setup.undo_mark(marked).unwrap_err();
    assert!(
        matches!(
            &refused,
            StorageError::UndoWouldCountTwice {
                cause: crate::storage::CountedTwice::Reported,
                ..
            }
        ),
        "counting T2 again would count 3 against the 2 the file reports: {refused:?}"
    );
    assert_eq!(setup.counted(), (2, 900));
}

#[test]
fn a_correction_keeps_the_provider_s_link_where_a_file_row_of_another_amount_is_marked_onto_it() {
    let setup = setup();
    let bank = setup.bank();
    setup.sync(
        &bank,
        vec![provider("p-1", 400, "2026-12-01", "BUS", false)],
    );
    setup
        .import(
            bank.account,
            Format::Csv,
            vec![
                row(None, 470, "2026-12-01", "BUS"),
                row(None, 450, "2026-12-01", "BUS"),
            ],
        )
        .unwrap();
    setup.mark(TransactionId(2), TransactionId(1));
    assert_eq!(setup.counted(), (2, 850));

    correct_p1(&setup, &bank, &[]);
    assert_eq!(
        amounts(&setup),
        [(450, true), (470, false), (450, true)],
        "the file reports a purchase at 470 the owner said is the provider's, and one at 450"
    );
    assert_eq!(setup.counted(), (2, 900));
}

#[test]
fn a_correction_joins_another_file_s_copy_when_the_file_whose_row_is_marked_onto_it_does_not_report_that_copy()
 {
    let setup = setup();
    let bank = setup.bank();
    setup.sync(
        &bank,
        vec![provider("p-1", 400, "2026-12-01", "BUS", false)],
    );
    for amount in [450, 500] {
        setup
            .import(
                bank.account,
                Format::Csv,
                vec![row(None, amount, "2026-12-01", "BUS")],
            )
            .unwrap();
    }
    setup.mark(TransactionId(2), TransactionId(1));
    assert_eq!(setup.counted(), (2, 900));

    setup.provider_changes(
        &bank,
        vec![],
        vec![provider("p-1", 500, "2026-12-01", "BUS", false)],
        &[],
    );
    assert_eq!(
        amounts(&setup),
        [(500, false), (450, false), (500, true)],
        "the provider's purchase at 500 is the second file's, and the first file's row is the provider's"
    );
    assert_eq!(setup.counted(), (1, 500));
}

#[test]
fn a_correction_keeps_the_provider_s_link_when_the_file_whose_row_is_marked_onto_it_also_reports_the_other_copy()
 {
    let setup = setup();
    let bank = setup.bank();
    setup.sync(
        &bank,
        vec![provider("p-1", 400, "2026-12-01", "BUS", false)],
    );
    two_file_purchases_at_450(&setup, &bank);
    setup
        .import(
            bank.account,
            Format::Csv,
            vec![row(None, 450, "2026-12-01", "BUS")],
        )
        .unwrap();
    setup.mark(TransactionId(2), TransactionId(1));
    assert_eq!(setup.counted(), (2, 850));

    correct_p1(&setup, &bank, &[]);
    assert_eq!(
        amounts(&setup),
        [(450, true), (450, false), (450, true)],
        "the first file reports two purchases at 450, the second file one, the provider one"
    );
    assert_eq!(setup.counted(), (2, 900));
}

#[test]
fn a_correction_joins_a_copy_when_keeping_the_link_would_count_more_copies_than_any_source_reports()
{
    let setup = setup();
    let bank = setup.bank();
    setup.sync(
        &bank,
        vec![provider("p-1", 400, "2026-12-01", "BUS", false)],
    );
    two_file_purchases_at_450(&setup, &bank);
    setup.mark(TransactionId(2), TransactionId(1));
    two_file_purchases_at_450(&setup, &bank);
    assert_eq!(
        amounts(&setup),
        [(400, true), (450, false), (450, true), (450, true)],
        "the second file's first row joins T3, its second is T4"
    );

    correct_p1(&setup, &bank, &[]);
    assert_eq!(
        setup.counted(),
        (2, 900),
        "each file reports two purchases at 450, the provider one"
    );
}

#[test]
fn undoing_a_mark_across_amounts_after_a_correction_onto_the_file_s_other_purchase_is_refused_and_changes_nothing()
 {
    let setup = setup();
    let bank = setup.bank();
    setup.sync(
        &bank,
        vec![provider("p-1", 400, "2026-12-01", "BUS", false)],
    );
    setup
        .import(
            bank.account,
            Format::Csv,
            vec![
                row(None, 470, "2026-12-01", "BUS"),
                row(None, 450, "2026-12-01", "BUS"),
            ],
        )
        .unwrap();
    let marked = setup.mark(TransactionId(2), TransactionId(1));
    correct_p1(&setup, &bank, &[]);
    assert_eq!(setup.counted(), (2, 900));

    let before = setup.snapshot();
    let refused = setup.undo_mark(marked).unwrap_err();
    assert!(
        matches!(
            &refused,
            StorageError::UndoWouldCountTwice {
                transactions,
                cause: crate::storage::CountedTwice::KeptCopies,
                ..
            } if *transactions == [TransactionId(1), TransactionId(3)]
        ),
        "counting T2 again would count T1 and T3 at 450, which each source reports once: {refused:?}"
    );
    assert!(setup.snapshot() == before, "the refusal changes nothing");
    assert_eq!(setup.counted(), (2, 900));
    assert_kept_copies_hint(refused);
}

#[test]
fn a_separation_of_a_mark_across_amounts_after_a_correction_onto_the_file_s_other_purchase_is_refused_until_the_owner_marks_the_other_copy()
 {
    let setup = setup();
    let bank = setup.bank();
    setup.sync(
        &bank,
        vec![provider("p-1", 400, "2026-12-01", "BUS", false)],
    );
    setup
        .import(
            bank.account,
            Format::Csv,
            vec![
                row(None, 470, "2026-12-01", "BUS"),
                row(None, 450, "2026-12-01", "BUS"),
            ],
        )
        .unwrap();
    setup.mark(TransactionId(2), TransactionId(1));
    correct_p1(&setup, &bank, &[]);
    let separate = || {
        setup
            .database
            .write(
                owner(Operation::SeparatePurchases),
                Mode::Save,
                move |journal| journal.separate_purchases(TransactionId(2), TransactionId(1)),
            )
            .blocking_recv()
            .unwrap()
    };

    let before = setup.snapshot();
    let refused = separate().unwrap_err();
    assert!(
        matches!(
            &refused,
            StorageError::SeparationWouldCountTwice {
                transaction: TransactionId(2),
                from: TransactionId(1),
                transactions,
                cause: crate::storage::CountedTwice::KeptCopies,
            } if *transactions == [TransactionId(1), TransactionId(3)]
        ),
        "counting T2 again would count T1 and T3 at 450, which each source reports once: {refused:?}"
    );
    assert!(setup.snapshot() == before, "the refusal changes nothing");
    let hint = crate::ops::OpError::from(refused).hint();
    assert!(hint.contains("the mark stays"), "{hint}");
    assert!(
        hint.contains("mark one copy named, never the transaction the mark kept, as a duplicate of another copy named, with bagang duplicate <copy> --of <other>, then separate again"),
        "{hint}"
    );
    assert!(
        !hint.contains("is among them"),
        "after a link move the kept transaction may not be counted: {hint}"
    );

    setup.mark(TransactionId(3), TransactionId(1));
    let (_, separated) = separate().unwrap();
    assert!(
        separated,
        "the hint's step lets the separation end the mark"
    );
    assert_eq!(
        setup.counted(),
        (2, 920),
        "the file's 470 counts once and its 450 once, through T1"
    );
}

/// What the hint and the Skill line say of a refused undo of a mark whose copies named are of the purchase the mark kept, the marked transaction not among them: mark one copy named, never the kept transaction, as a duplicate of the kept transaction, undo again, and repeat only while the undo is refused. They never say the mark stays, that nothing is left to do, or to exclude an import.
fn assert_kept_copies_hint(refused: StorageError) {
    const SKILL_STEP: &str = "marks one copy named, never the kept transaction, as a duplicate of the kept transaction, then undoes again, and repeats only while the undo is refused";
    let hint = crate::ops::OpError::from(refused).hint();
    assert!(hint.contains(KEPT_STEP), "{hint}");
    assert!(
        hint.contains("the kept transaction is among them and the marked transaction is not"),
        "{hint}"
    );
    for text in [hint, skill_line()] {
        assert!(!text.contains("nothing is left"), "{text}");
        assert!(!text.contains("exclude an import"), "{text}");
    }
    assert!(!hint.contains("the mark stays"), "{hint}");
    assert!(!hint.contains("exclude"), "{hint}");
    let skill = skill_line();
    let sentence = skill
        .split(". ")
        .find(|sentence| sentence.contains(SKILL_STEP))
        .unwrap_or_else(|| panic!("{skill}"));
    assert!(
        sentence.contains("the kept transaction among them and the marked transaction not"),
        "{sentence}"
    );
    assert!(!sentence.contains("the mark stays"), "{sentence}");
    assert!(!sentence.contains("exclude"), "{sentence}");
}

#[test]
fn following_the_hint_of_a_refused_undo_of_a_mark_across_amounts_after_a_correction_counts_each_purchase_the_file_reports_once()
 {
    for (rows, marks, expected) in [
        (
            vec![470, 450],
            vec![(3, 1)],
            vec![(450, true), (470, true), (450, false)],
        ),
        (
            vec![470, 450, 450],
            vec![(3, 1)],
            vec![(450, true), (470, true), (450, false), (450, true)],
        ),
    ] {
        let setup = setup();
        let bank = setup.bank();
        setup.sync(
            &bank,
            vec![provider("p-1", 400, "2026-12-01", "BUS", false)],
        );
        setup
            .import(
                bank.account,
                Format::Csv,
                rows.iter()
                    .map(|&amount| row(None, amount, "2026-12-01", "BUS"))
                    .collect(),
            )
            .unwrap();
        let marked = setup.mark(TransactionId(2), TransactionId(1));
        correct_p1(&setup, &bank, &[]);

        let made = follow_the_mark_undo_hint(&setup, marked, TransactionId(2), TransactionId(1));

        assert_eq!(made, marks, "one mark, as many as needed and no more");
        assert_eq!(
            amounts(&setup),
            expected,
            "the file's 470 counts on T2, and each purchase at 450 once: {rows:?}"
        );
    }
}

/// Follows the hint of each refused undo of `marked`, the mark of `transaction` as a duplicate of `kept`, literally, as a careful agent would, picking only what the hint and the transactions named allow. While the hint says the mark stays, it marks each transaction named other than `transaction` and `kept`, each a copy of the marked row and so of the purchase the mark kept, as a duplicate of `kept`, and stops. Otherwise it checks that `kept` is named, `transaction` is not, and every copy named holds the amount and posted date of `kept`, marks one copy named other than `kept` as a duplicate of `kept`, undoes again, and repeats only while the undo is refused. Returns each mark made, as (marked, kept), in order.
fn follow_the_mark_undo_hint(
    setup: &Setup,
    marked: crate::storage::BatchId,
    transaction: TransactionId,
    kept: TransactionId,
) -> Vec<(i64, i64)> {
    let mut marks = Vec::new();
    loop {
        let refused = match setup.undo_mark(marked) {
            Ok(_) => return marks,
            Err(refused) => refused,
        };
        let StorageError::UndoWouldCountTwice {
            transactions: names,
            ..
        } = &refused
        else {
            panic!("{refused:?}");
        };
        let names = names.clone();
        let copies: Vec<i64> = names
            .iter()
            .filter(|&&named| named != kept && named != transaction)
            .map(|named| named.0)
            .collect();
        let hint = crate::ops::OpError::from(refused).hint();
        if hint.contains("so the mark stays") {
            for copy in copies {
                mark(setup, copy, kept.0);
                marks.push((copy, kept.0));
            }
            return marks;
        }
        assert!(hint.contains(KEPT_STEP), "{hint}");
        assert!(names.contains(&kept), "{names:?}");
        assert!(!names.contains(&transaction), "{names:?}");
        let stored = transactions(path(setup));
        let held = stored.iter().find(|stored| stored.id == kept).unwrap();
        assert!(
            stored
                .iter()
                .filter(|stored| names.contains(&stored.id))
                .all(|copy| (copy.account, copy.amount, &copy.posted_date)
                    == (held.account, held.amount, &held.posted_date)),
            "{names:?}"
        );
        let copy = copies[0];
        mark(setup, copy, kept.0);
        marks.push((copy, kept.0));
        assert!(
            marks.len() <= 4,
            "the undo is still refused after {marks:?}"
        );
    }
}

#[test]
fn following_the_hint_of_a_refused_undo_of_a_mark_whose_marked_row_s_file_was_imported_again_counts_the_row_once()
 {
    let setup = setup();
    let bank = setup.bank();
    let (marked, _) = a_mark_then_the_marked_row_s_file_imported_again(&setup, &bank);

    let made = follow_the_mark_undo_hint(&setup, marked, TransactionId(2), TransactionId(1));

    assert_eq!(
        made,
        [(3, 1)],
        "T3 is one more copy of the purchase T1 holds"
    );
    assert_eq!(setup.counted(), (1, 400), "the purchase counts once, on T1");
}

/// The hint's step when the copies named are of the purchase the mark kept and not of the marked transaction's (ADR-0006 decision 9).
const KEPT_STEP: &str = "mark one copy named, never the kept transaction, as a duplicate of the kept transaction, then undo again, and repeat only while the undo is refused";

#[test]
fn a_correction_of_the_provider_s_copy_marked_onto_a_file_row_joins_that_row_and_the_undo_of_the_mark_is_accepted()
 {
    let setup = setup();
    let bank = setup.bank();
    setup.sync(
        &bank,
        vec![provider("p-1", 400, "2026-12-01", "BUS", false)],
    );
    setup
        .import(
            bank.account,
            Format::Csv,
            vec![row(None, 450, "2026-12-01", "BUS")],
        )
        .unwrap();
    let marked = setup.mark(TransactionId(1), TransactionId(2));
    assert_eq!(setup.counted(), (1, 450));

    correct_p1(&setup, &bank, &[]);
    assert_eq!(
        provider_links(path(&setup)),
        [(1, "p-1".to_string(), false), (2, "p-1".to_string(), true)],
        "the marked T1 is counted nowhere, so the link joins the file's copy"
    );
    assert_eq!(setup.counted(), (1, 450));

    setup.undo_mark(marked).unwrap();
    assert_eq!(setup.counted(), (1, 450), "T1 has no live link left");
}

#[test]
fn a_correction_of_the_provider_s_copy_marked_onto_one_of_a_file_s_two_purchases_counts_them_as_two()
 {
    let setup = setup();
    let bank = setup.bank();
    setup.sync(
        &bank,
        vec![provider("p-1", 400, "2026-12-01", "BUS", false)],
    );
    two_file_purchases_at_450(&setup, &bank);
    let marked = setup.mark(TransactionId(1), TransactionId(2));
    assert_eq!(setup.counted(), (2, 900));

    correct_p1(&setup, &bank, &[]);
    assert_eq!(
        provider_links(path(&setup)),
        [(1, "p-1".to_string(), false), (2, "p-1".to_string(), true)]
    );
    assert_eq!(setup.counted(), (2, 900));

    setup.undo_mark(marked).unwrap();
    assert_eq!(setup.counted(), (2, 900));
}

/// The provider's `p-1` at 400 (T1), a file's two purchases at 450 (T2 and T3), and the owner's mark of T2 as a duplicate of T1. Returns the file and the mark's batch.
fn a_file_s_row_marked_onto_the_provider_s_copy(
    setup: &Setup,
    bank: &Bank,
) -> (ImportId, crate::storage::BatchId) {
    setup.sync(bank, vec![provider("p-1", 400, "2026-12-01", "BUS", false)]);
    let file = two_file_purchases_at_450(setup, bank);
    let mark = setup.mark(TransactionId(2), TransactionId(1));
    assert_eq!(setup.counted(), (2, 850));
    (file, mark)
}

/// After the owner's accepted undo of `mark`, which left the file's two purchases counted once each: undoing that undo is refused, marking T2 as a duplicate of T1 again is refused, and neither changes anything.
fn assert_the_accepted_undo_stays(setup: &Setup, mark: crate::storage::BatchId) {
    let before = setup.snapshot();
    let undo = setup
        .database
        .write(owner(Operation::Undo), Mode::Save, move |journal| {
            journal.owner_undo(mark)
        })
        .blocking_recv()
        .unwrap();
    assert!(
        matches!(undo, Err(StorageError::AlreadyUndone { batch, .. }) if batch == mark),
        "{undo:?}"
    );
    let undo_batch = crate::storage::BatchId(count(&setup.path, "SELECT max(id) FROM batches"));
    let redo = setup.undo_mark(undo_batch).unwrap_err();
    assert!(
        matches!(redo, StorageError::BatchNotUndoable { batch, .. } if batch == undo_batch),
        "an undo is not undone: {redo:?}"
    );
    let again = setup
        .database
        .write(owner(Operation::MarkDuplicate), Mode::Save, |journal| {
            journal.mark_duplicate(TransactionId(2), TransactionId(1))
        })
        .blocking_recv()
        .unwrap();
    assert!(
        matches!(again, Err(StorageError::KeptNotCounted(kept)) if kept == TransactionId(1)),
        "T1 is no longer counted, so there is nothing to mark T2 onto: {again:?}"
    );
    assert!(setup.snapshot() == before, "the refusals change nothing");
    assert_eq!(setup.counted(), (2, 900));
}

#[test]
fn a_file_s_row_marked_onto_a_provider_copy_the_provider_replaces_under_a_new_identifier_is_counted_once_the_mark_is_undone()
 {
    let setup = setup();
    let bank = setup.bank();
    let (_, mark) = a_file_s_row_marked_onto_the_provider_s_copy(&setup, &bank);

    setup.provider_update(
        &bank,
        vec![provider("p-9", 450, "2026-12-01", "BUS", false)],
        &["p-1"],
    );
    assert_eq!(
        provider_links(path(&setup)),
        [(1, "p-1".to_owned(), false), (3, "p-9".to_owned(), true)],
        "the new copy joins T3, the file's row not marked"
    );
    assert_eq!(setup.counted(), (1, 450));

    assert_eq!(setup.undo_mark(mark).unwrap(), 1);
    assert_eq!(
        provider_links(path(&setup)),
        [(1, "p-1".to_owned(), false), (3, "p-9".to_owned(), true)]
    );
    assert_eq!(
        amounts(&setup),
        [(400, false), (450, true), (450, true)],
        "the file's two purchases, once each"
    );
}

#[test]
fn a_file_s_row_marked_onto_a_provider_copy_the_provider_removes_and_sends_again_is_counted_once_the_mark_is_undone()
 {
    let setup = setup();
    let bank = setup.bank();
    let (_, mark) = a_file_s_row_marked_onto_the_provider_s_copy(&setup, &bank);

    setup.provider_update(&bank, vec![], &["p-1"]);
    setup.sync(
        &bank,
        vec![provider("p-1", 450, "2026-12-01", "BUS", false)],
    );
    assert_eq!(
        provider_links(path(&setup)),
        [(1, "p-1".to_owned(), false), (3, "p-1".to_owned(), true)],
        "p-1 comes back on T3, the file's row not marked"
    );
    assert_eq!(setup.counted(), (1, 450));

    assert_eq!(
        setup.undo_mark(mark).unwrap(),
        1,
        "T3 is the file's other purchase, so counting T2 again counts the 2 the file reports"
    );
    assert_eq!(
        provider_links(path(&setup)),
        [(1, "p-1".to_owned(), false), (3, "p-1".to_owned(), true)]
    );
    assert_eq!(amounts(&setup), [(400, false), (450, true), (450, true)]);
    assert_the_accepted_undo_stays(&setup, mark);
}

#[test]
fn a_file_s_row_marked_onto_a_provider_copy_corrected_while_the_file_was_excluded_is_counted_once_the_mark_is_undone()
 {
    let setup = setup();
    let bank = setup.bank();
    let (file, mark) = a_file_s_row_marked_onto_the_provider_s_copy(&setup, &bank);
    setup
        .import(
            bank.account,
            Format::Csv,
            vec![row(None, 450, "2026-12-01", "BUS")],
        )
        .unwrap();
    assert_eq!(
        setup.all_links().last(),
        Some(&(3, None, Some(2))),
        "the second file's row joins T3"
    );
    let (Some(exclusion), true) = setup.exclude(file).unwrap() else {
        panic!("the import was not excluded");
    };
    correct_p1(&setup, &bank, &[]);
    setup.undo_exclusion(exclusion).unwrap();
    assert_eq!(
        provider_links(path(&setup)),
        [(1, "p-1".to_owned(), false), (3, "p-1".to_owned(), true)],
        "the correction joined T3 while the file was excluded"
    );
    assert_eq!(setup.counted(), (1, 450));

    assert_eq!(setup.undo_mark(mark).unwrap(), 1);
    assert_eq!(
        provider_links(path(&setup)),
        [(1, "p-1".to_owned(), false), (3, "p-1".to_owned(), true)]
    );
    assert_eq!(
        amounts(&setup),
        [(450, false), (450, true), (450, true)],
        "the first file's two purchases, once each; the second file's and the provider's copies are T3"
    );
    assert_the_accepted_undo_stays(&setup, mark);
}

#[test]
fn a_file_s_row_marked_onto_a_provider_copy_corrected_onto_another_file_s_amount_stays_counted_through_that_copy()
 {
    let setup = setup();
    let bank = setup.bank();
    setup.sync(
        &bank,
        vec![provider("p-1", 400, "2026-12-01", "BUS", false)],
    );
    for amount in [450, 500] {
        setup
            .import(
                bank.account,
                Format::Csv,
                vec![row(None, amount, "2026-12-01", "BUS")],
            )
            .unwrap();
    }
    let mark = setup.mark(TransactionId(2), TransactionId(1));
    setup.provider_changes(
        &bank,
        vec![],
        vec![provider("p-1", 500, "2026-12-01", "BUS", false)],
        &[],
    );
    assert_eq!(
        provider_links(path(&setup)),
        [(1, "p-1".to_owned(), false), (3, "p-1".to_owned(), true)]
    );
    assert_eq!(setup.counted(), (1, 500));
    let before = setup.snapshot();

    let refused = setup.undo_mark(mark).unwrap_err();

    assert!(
        matches!(
            &refused,
            StorageError::UndoWouldCountTwice {
                transactions,
                cause: crate::storage::CountedTwice::Moved,
                ..
            } if *transactions == [TransactionId(2), TransactionId(3)]
        ),
        "the mark says T2 is the provider's purchase, which T3 counts now: {refused:?}"
    );
    assert!(setup.snapshot() == before, "the refusal changes nothing");
}

#[test]
fn the_undo_of_a_mark_from_another_account_stays_refused_after_the_provider_removes_and_sends_again_the_kept_copy_onto_a_file_s_copy()
 {
    let setup = setup();
    let bank = setup.bank();
    setup.sync(
        &bank,
        vec![provider("p-1", 400, "2026-12-01", "BUS", false)],
    );
    setup
        .import(
            setup.account,
            Format::Csv,
            vec![row(None, 450, "2026-12-01", "BUS")],
        )
        .unwrap();
    let mark = setup.mark(TransactionId(2), TransactionId(1));
    setup
        .import(
            bank.account,
            Format::Csv,
            vec![row(None, 450, "2026-12-01", "BUS")],
        )
        .unwrap();
    setup.provider_update(&bank, vec![], &["p-1"]);
    setup.sync(
        &bank,
        vec![provider("p-1", 450, "2026-12-01", "BUS", false)],
    );
    assert_eq!(
        provider_links(path(&setup)),
        [(1, "p-1".to_owned(), false), (3, "p-1".to_owned(), true)],
        "p-1 comes back on T3, the bank account's file row"
    );
    assert_eq!(setup.counted(), (1, 450));
    let before = setup.snapshot();

    let refused = setup.undo_mark(mark).unwrap_err();

    assert!(
        matches!(
            &refused,
            StorageError::UndoWouldCountTwice {
                transactions,
                cause: crate::storage::CountedTwice::Moved,
                ..
            } if *transactions == [TransactionId(2), TransactionId(3)]
        ),
        "the mark says the other account's row is the provider's purchase, which T3 counts now: {refused:?}"
    );
    assert!(setup.snapshot() == before, "the refusal changes nothing");
    assert_eq!(setup.counted(), (1, 450));
}

/// One step of the owner's and the provider's work around a file's two purchases of 450 and the provider's `p-1`, at 400 until a provider step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TwoRowsStep {
    Exclude,
    /// The provider's step of the run: see [`ProviderStep`].
    Provider,
    /// T2 marked as a duplicate of T1.
    Mark,
    UndoExclusion,
    UndoMark,
}

/// The provider's `p-1` at 400 (T1), a file's one purchase at 450 (T2) marked as a duplicate of T1, a second file's row at 450 imported after the mark (T3), and the provider's removal of `p-1` and its return at 450, which joins T3. Returns the first file and the mark's batch.
fn a_file_s_one_purchase_marked_onto_a_provider_copy_that_comes_back_on_another_file_s_copy(
    setup: &Setup,
    bank: &Bank,
) -> (ImportId, crate::storage::BatchId) {
    setup.sync(bank, vec![provider("p-1", 400, "2026-12-01", "BUS", false)]);
    let file = setup
        .import(
            bank.account,
            Format::Csv,
            vec![row(None, 450, "2026-12-01", "BUS")],
        )
        .unwrap()
        .import;
    let mark = setup.mark(TransactionId(2), TransactionId(1));
    setup
        .import(
            bank.account,
            Format::Csv,
            vec![row(None, 450, "2026-12-01", "BUS")],
        )
        .unwrap();
    setup.provider_update(bank, vec![], &["p-1"]);
    setup.sync(bank, vec![provider("p-1", 450, "2026-12-01", "BUS", false)]);
    assert_eq!(
        provider_links(path(setup)),
        [(1, "p-1".to_owned(), false), (3, "p-1".to_owned(), true)],
        "p-1 comes back on T3, the second file's row"
    );
    assert_eq!(setup.counted(), (1, 450));
    (file, mark)
}

#[test]
fn the_undo_of_a_mark_whose_kept_copy_came_back_on_another_file_s_copy_of_the_same_purchase_stays_refused()
 {
    let setup = setup();
    let bank = setup.bank();
    let (_, mark) =
        a_file_s_one_purchase_marked_onto_a_provider_copy_that_comes_back_on_another_file_s_copy(
            &setup, &bank,
        );
    let before = setup.snapshot();

    let refused = setup.undo_mark(mark).unwrap_err();

    assert!(
        matches!(
            &refused,
            StorageError::UndoWouldCountTwice {
                transactions,
                cause: crate::storage::CountedTwice::Moved,
                ..
            } if *transactions == [TransactionId(2), TransactionId(3)]
        ),
        "each file reports one purchase at 450, which T3 counts: {refused:?}"
    );
    assert!(setup.snapshot() == before, "the refusal changes nothing");
    assert_eq!(setup.counted(), (1, 450));
}

#[test]
fn the_undo_of_a_mark_whose_kept_copy_came_back_on_another_file_s_copy_while_the_marked_row_s_file_is_excluded_leaves_the_inclusion_to_the_count()
 {
    let setup = setup();
    let bank = setup.bank();
    let (file, mark) =
        a_file_s_one_purchase_marked_onto_a_provider_copy_that_comes_back_on_another_file_s_copy(
            &setup, &bank,
        );
    let (Some(exclusion), true) = setup.exclude(file).unwrap() else {
        panic!("the import was not excluded");
    };

    assert_eq!(
        setup.undo_mark(mark).unwrap(),
        1,
        "T2 has no live link, so counting it again counts nothing yet"
    );
    assert_eq!(setup.counted(), (1, 450));
    let before = setup.snapshot();
    let refused = setup.undo_exclusion(exclusion).unwrap_err();
    assert!(
        matches!(
            &refused,
            StorageError::UndoWouldCountTwice {
                transactions,
                cause: crate::storage::CountedTwice::Copies,
                ..
            } if *transactions == [TransactionId(2), TransactionId(3)]
        ),
        "including the file again would count T2 beside T3, where each source reports one: {refused:?}"
    );
    assert!(setup.snapshot() == before, "the refusal changes nothing");
    assert_eq!(setup.counted(), (1, 450));
}

/// What the provider does in a run's provider step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ProviderStep {
    /// `p-1` corrected to 450.
    Corrects,
    /// A new `p-2` at 450 arrives.
    Arrives,
    /// One update removes `p-1`, and the next sends it again at 450.
    Resends,
}

/// Where the provider's copy at 450 sits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ProviderCopy {
    /// No provider step yet: T1 at 400, a purchase of its own as far as the engine can know.
    At400,
    /// T1 rewritten to 450 while the file was excluded or while T2 was marked as a duplicate of it, a transaction of its own (decision 6): the file reaches T1 through the mark, so the re-match keeps the link on T1.
    Apart,
    /// The correction's link moved from T1 to T2, which the live file reports (decision 6); T1 is no longer counted.
    MovedToT2,
    /// `p-2` arrived and matched T2 (decision 2); T1 stays at 400.
    ArrivedOnT2,
    /// `p-2` arrived while T2 was marked, and matched T3, the file's row not marked (decision 2); T1 stays at 400.
    ArrivedOnT3,
    /// `p-1` was removed and sent again while T2 was marked, and matched T3, the file's row not marked (decisions 2 and 6); T1 is no longer counted.
    ResentOnT3,
}

/// The model, by ADR-0006 decisions 6, 9 and 13. The file reports two real purchases of 450, T2 and T3, and once the provider reports its copy at 450 it is one of them. A mark of T2 as a duplicate of T1 is the owner saying T2 is the provider's purchase, whether it is made before or after the provider's step. So, after the provider's correction, every accepted step leaves the file's two purchases counted once each, (2, 900), while the file is live, and the provider's copy alone, (1, 450), while it is excluded. Before the correction the engine cannot know that T1 at 400 is one of them: T1 counts beside the file's copies. An arrival of `p-2` at 450 is the provider reporting one of the file's purchases while T1 stays a purchase at 400, and it nests on a file row not marked; a mark of T2 in that run is the owner saying T2 is the purchase at 400, so T1 and T3 count. A removal of `p-1` that sends it again at 450 leaves T1 counted nowhere, as a new copy would, and the copy joins T2 unless T2 is marked, then T3; while T2 is marked onto T1 the file's purchase T2 is counted nowhere until the owner undoes the mark, which is accepted, since T3 is the file's other purchase. The one state that counts a purchase twice is T1 apart and counted beside T2 and T3, 3 copies against the 2 the file reports: the undo that would reach it is refused and changes nothing.
#[derive(Clone, Copy, Debug)]
struct TwoRowsModel {
    excluded: bool,
    marked: bool,
    copy: ProviderCopy,
}

impl TwoRowsModel {
    fn twice(self) -> bool {
        self.copy == ProviderCopy::Apart && !self.excluded && !self.marked
    }

    /// The count and the total of the counted set.
    fn counted(self) -> (i64, i64) {
        let t1 = match self.copy {
            ProviderCopy::At400 | ProviderCopy::ArrivedOnT2 | ProviderCopy::ArrivedOnT3 => {
                Some(400)
            }
            ProviderCopy::Apart => Some(450),
            ProviderCopy::MovedToT2 | ProviderCopy::ResentOnT3 => None,
        };
        let on_t2 = matches!(
            self.copy,
            ProviderCopy::MovedToT2 | ProviderCopy::ArrivedOnT2
        );
        let t2 = !self.marked && (!self.excluded || on_t2);
        let t3 = !self.excluded
            || matches!(
                self.copy,
                ProviderCopy::ArrivedOnT3 | ProviderCopy::ResentOnT3
            );
        let amounts = [t1, t2.then_some(450), t3.then_some(450)];
        (
            amounts.iter().flatten().count().try_into().unwrap(),
            amounts.iter().flatten().sum(),
        )
    }
}

/// Every order of the five steps, each once, where the undo of the exclusion and the mark follow them. The mark comes before or after the provider step: before it, the owner marks a file row as a duplicate of T1 at 400, across amounts (ADR-0006 decision 9).
fn every_two_rows_order() -> Vec<Vec<TwoRowsStep>> {
    use TwoRowsStep::*;
    const STEPS: [TwoRowsStep; 5] = [Exclude, Provider, Mark, UndoExclusion, UndoMark];
    let after = |step: TwoRowsStep| match step {
        UndoMark => Some(Mark),
        UndoExclusion => Some(Exclude),
        _ => None,
    };
    let mut orders: Vec<Vec<TwoRowsStep>> = vec![vec![]];
    for _ in STEPS {
        let mut longer = Vec::new();
        for order in &orders {
            for step in STEPS {
                if !order.contains(&step) && after(step).is_none_or(|first| order.contains(&first))
                {
                    longer.push([order.as_slice(), &[step]].concat());
                }
            }
        }
        orders = longer;
    }
    orders
}

#[test]
fn a_file_s_two_equal_purchases_its_exclusion_a_provider_copy_onto_them_a_mark_and_their_undos_count_each_purchase_once_in_every_order()
 {
    let orders = every_two_rows_order();
    assert_eq!(orders.len(), 30);
    let mut wrong = Vec::new();
    for provider_step in [
        ProviderStep::Corrects,
        ProviderStep::Arrives,
        ProviderStep::Resends,
    ] {
        let mut marks = 0;
        for order in &orders {
            let setup = setup();
            let bank = setup.bank();
            setup.sync(
                &bank,
                vec![provider("p-1", 400, "2026-12-01", "BUS", false)],
            );
            let file = two_file_purchases_at_450(&setup, &bank);
            let mut model = TwoRowsModel {
                excluded: false,
                marked: false,
                copy: ProviderCopy::At400,
            };
            let (mut exclusion, mut mark) = (None, None);
            for (done, &step) in order.iter().enumerate() {
                let steps = (provider_step, &order[..=done]);
                let before = setup.snapshot();
                let answer = match step {
                    TwoRowsStep::Exclude => {
                        exclusion = setup.exclude(file).unwrap().0;
                        model.excluded = true;
                        Ok(())
                    }
                    TwoRowsStep::Provider => {
                        match provider_step {
                            ProviderStep::Corrects => {
                                correct_p1(&setup, &bank, &[]);
                            }
                            ProviderStep::Arrives => {
                                setup.sync(
                                    &bank,
                                    vec![provider("p-2", 450, "2026-12-01", "BUS", false)],
                                );
                            }
                            ProviderStep::Resends => {
                                setup.provider_update(&bank, vec![], &["p-1"]);
                                setup.sync(
                                    &bank,
                                    vec![provider("p-1", 450, "2026-12-01", "BUS", false)],
                                );
                            }
                        }
                        model.copy = match (provider_step, model.excluded || model.marked) {
                            (ProviderStep::Corrects, true) => ProviderCopy::Apart,
                            (ProviderStep::Corrects, false) => ProviderCopy::MovedToT2,
                            (ProviderStep::Arrives, _) if model.marked => ProviderCopy::ArrivedOnT3,
                            (ProviderStep::Arrives, _) => ProviderCopy::ArrivedOnT2,
                            (ProviderStep::Resends, _) if model.marked => ProviderCopy::ResentOnT3,
                            (ProviderStep::Resends, _) => ProviderCopy::MovedToT2,
                        };
                        Ok(())
                    }
                    TwoRowsStep::Mark => setup
                        .database
                        .write(owner(Operation::MarkDuplicate), Mode::Save, |journal| {
                            journal.mark_duplicate(TransactionId(2), TransactionId(1))
                        })
                        .blocking_recv()
                        .unwrap()
                        .map(|(batch, _)| {
                            mark = batch;
                            model.marked = true;
                            marks += 1;
                        }),
                    TwoRowsStep::UndoExclusion => {
                        let next = TwoRowsModel {
                            excluded: false,
                            ..model
                        };
                        setup
                            .undo_exclusion(exclusion.unwrap())
                            .map(|_| model = next)
                    }
                    TwoRowsStep::UndoMark => match mark {
                        Some(batch) => {
                            let next = TwoRowsModel {
                                marked: false,
                                ..model
                            };
                            setup.undo_mark(batch).map(|_| model = next)
                        }
                        None => Ok(()),
                    },
                };
                match answer {
                    Ok(()) => {}
                    Err(StorageError::UndoWouldCountTwice { .. }) => {
                        let next = match step {
                            TwoRowsStep::UndoExclusion => TwoRowsModel {
                                excluded: false,
                                ..model
                            },
                            _ => TwoRowsModel {
                                marked: false,
                                ..model
                            },
                        };
                        if !next.twice() {
                            wrong.push(format!(
                                "{steps:?}: refused an undo that counts each purchase once"
                            ));
                        }
                        if setup.snapshot() != before {
                            wrong.push(format!("{steps:?}: a refusal changed the data"));
                        }
                    }
                    // While the correction's link is on T2, T1 is not counted, so the mark is refused: there is no copy apart to mark.
                    Err(StorageError::KeptNotCounted(kept))
                        if step == TwoRowsStep::Mark
                            && kept == TransactionId(1)
                            && model.copy == ProviderCopy::MovedToT2 =>
                    {
                        if setup.snapshot() != before {
                            wrong.push(format!("{steps:?}: a refusal changed the data"));
                        }
                    }
                    Err(other) => panic!("{steps:?}: {other:?}"),
                }
                if model.twice() {
                    wrong.push(format!(
                        "{steps:?}: accepted a step that counts a purchase twice"
                    ));
                } else if setup.counted() != model.counted() {
                    wrong.push(format!(
                        "{steps:?}: counted {:?}, {:?} expected",
                        setup.counted(),
                        model.counted()
                    ));
                }
            }
        }
        assert!(
            marks > 0,
            "the mark is exercised when the provider step is {provider_step:?}"
        );
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// A file row at 400 on 2026-12-01 and the provider's copy of the same purchase on 2026-12-02, which no match links, with the copy `marked` marked by the owner as a duplicate of the other, and then the file excluded. Returns the exclusion's batch.
fn a_marked_pair_then_the_file_excluded(
    setup: &Setup,
    bank: &Bank,
    marked: TransactionId,
) -> crate::storage::BatchId {
    let imported = setup
        .import(
            bank.account,
            Format::Csv,
            vec![row(None, 400, "2026-12-01", "BUS")],
        )
        .unwrap();
    setup.sync(bank, vec![provider("p-1", 400, "2026-12-02", "BUS", false)]);
    let of = if marked == TransactionId(1) {
        TransactionId(2)
    } else {
        TransactionId(1)
    };
    setup
        .database
        .write(
            owner(Operation::MarkDuplicate),
            Mode::Save,
            move |journal| journal.mark_duplicate(marked, of),
        )
        .blocking_recv()
        .unwrap()
        .unwrap();
    assert_eq!(setup.counted(), (1, 400));
    let (Some(exclusion), true) = setup.exclude(imported.import).unwrap() else {
        panic!("the import was not excluded");
    };
    exclusion
}

#[test]
fn undoing_the_exclusion_of_a_file_whose_row_is_marked_as_a_duplicate_counts_the_purchase_once() {
    let setup = setup();
    let bank = setup.bank();
    let exclusion = a_marked_pair_then_the_file_excluded(&setup, &bank, TransactionId(1));
    assert_eq!(setup.counted(), (1, 400));
    setup.undo_exclusion(exclusion).unwrap();
    assert_eq!(
        setup.counted(),
        (1, 400),
        "the marked row stays out of the count"
    );
}

// The owner's exclusion of an import that would leave a purchase a live source reports counted nowhere through a duplicate mark (ADR-0006 decision 15, issue #250).

impl Setup {
    /// The owner's exclusion of `import`, which must be refused with `exclusion_leaves_uncounted` naming `transaction` and `of`, and must change nothing: no transaction, mark, link, journal entry, or batch, and the import stays live.
    fn exclusion_refused(&self, import: ImportId, transaction: i64, of: i64) {
        let before = self.snapshot();
        let counted = self.counted();
        let refused = self.exclude(import);
        assert!(
            matches!(
                refused,
                Err(StorageError::ExclusionLeavesUncounted { import: named, transaction: marked, of: kept })
                    if named == import && marked == TransactionId(transaction) && kept == TransactionId(of)
            ),
            "{refused:?}"
        );
        assert_eq!(self.snapshot(), before, "a refusal changes nothing");
        assert_eq!(self.counted(), counted);
        assert!(
            file_imports(path(self))
                .iter()
                .any(|stored| stored.id == import && !stored.excluded),
            "the import stays live"
        );
    }
}

#[test]
fn excluding_the_only_source_of_the_transaction_a_live_file_row_is_marked_onto_is_refused_and_changes_nothing()
 {
    let setup = setup();
    let first = setup
        .import(
            setup.account,
            Format::Csv,
            vec![row(None, 400, "2026-12-01", "K")],
        )
        .unwrap();
    setup
        .import(
            setup.account,
            Format::Csv,
            vec![row(None, 450, "2026-12-02", "A")],
        )
        .unwrap();
    mark(&setup, 2, 1);
    assert_eq!(setup.counted(), (1, 400));
    setup.exclusion_refused(first.import, 2, 1);
    assert_eq!(setup.counted(), (1, 400), "the purchase stays counted once");
}

#[test]
fn excluding_a_file_whose_row_a_mark_of_the_provider_s_copy_keeps_is_refused_and_changes_nothing() {
    let setup = setup();
    let bank = setup.bank();
    let imported = setup
        .import(
            bank.account,
            Format::Csv,
            vec![row(None, 400, "2026-12-01", "BUS")],
        )
        .unwrap();
    setup.sync(
        &bank,
        vec![provider("p-1", 400, "2026-12-02", "BUS", false)],
    );
    mark(&setup, 2, 1);
    assert_eq!(setup.counted(), (1, 400));
    setup.exclusion_refused(imported.import, 2, 1);
}

#[test]
fn excluding_the_source_a_chain_of_marks_ends_at_is_refused_while_any_row_of_the_chain_is_live() {
    let setup = setup();
    let imports: Vec<ImportId> = [400, 450, 500]
        .into_iter()
        .map(|amount| {
            setup
                .import(
                    setup.account,
                    Format::Csv,
                    vec![row(None, amount, "2026-12-01", "SHOP")],
                )
                .unwrap()
                .import
        })
        .collect();
    mark(&setup, 3, 2);
    mark(&setup, 2, 1);
    assert_eq!(setup.counted(), (1, 400));
    setup.exclusion_refused(imports[0], 2, 1);
    let (Some(_), true) = setup.exclude(imports[1]).unwrap() else {
        panic!("the import was not excluded");
    };
    assert_eq!(
        setup.counted(),
        (1, 400),
        "T3 reaches T1 through T2, which stays a duplicate"
    );
    setup.exclusion_refused(imports[0], 3, 2);
    assert_eq!(setup.counted(), (1, 400));
}

/// A file's two equal purchases, each marked as a duplicate of its own row of the first file, and one of them reported again by a third: the copy added holds one purchase, not both, so it does not let the first file be excluded. The hint leaves both purchases of the second file counted: mark the copy as a duplicate of the kept row, undo the mark, and mark the kept row as a duplicate of the row that counts again (ADR-0006 decision 15, issue #316).
#[test]
fn excluding_a_file_that_keeps_two_marked_purchases_is_refused_while_one_copy_reported_again_counts()
 {
    let setup = setup();
    let import = |amounts: &[i64]| {
        let rows = amounts
            .iter()
            .map(|amount| row(None, *amount, "2026-12-01", "COFFEE"))
            .collect();
        setup
            .import(setup.account, Format::Csv, rows)
            .unwrap()
            .import
    };
    let first = import(&[400, 400]);
    import(&[450, 450]);
    let first_mark = setup.mark(TransactionId(3), TransactionId(1));
    let second_mark = setup.mark(TransactionId(4), TransactionId(2));
    import(&[450]);
    assert_eq!(setup.counted(), (3, 1250));
    setup.exclusion_refused(first, 3, 1);
    mark(&setup, 5, 1);
    setup.undo_mark(first_mark).unwrap();
    mark(&setup, 1, 3);
    assert_eq!(setup.counted(), (2, 850));
    setup.exclusion_refused(first, 4, 2);
    setup.undo_mark(second_mark).unwrap();
    let (Some(_), true) = setup.exclude(first).unwrap() else {
        panic!("the import was not excluded");
    };
    assert_eq!(
        setup.counted(),
        (2, 900),
        "the second file reports two purchases"
    );
}

/// A file reports two equal purchases, the first marked as a duplicate of the first file's row, and a third file reports both again: the copy it adds is the one no source of the marked row reports, and joining that one, not the row both files report, leaves both purchases counted once the first file is excluded (ADR-0006 decision 15, issue #316).
#[test]
fn excluding_a_file_after_joining_the_copy_the_marked_row_s_file_does_not_report_counts_both_purchases()
 {
    let setup = setup();
    let import = |amounts: &[i64]| {
        let rows = amounts
            .iter()
            .map(|amount| row(None, *amount, "2026-12-01", "COFFEE"))
            .collect();
        setup
            .import(setup.account, Format::Csv, rows)
            .unwrap()
            .import
    };
    let first = import(&[400]);
    import(&[450, 450]);
    let marked = setup.mark(TransactionId(2), TransactionId(1));
    import(&[450, 450]);
    assert_eq!(setup.counted(), (3, 1300));
    setup.exclusion_refused(first, 2, 1);
    mark(&setup, 4, 1);
    setup.undo_mark(marked).unwrap();
    mark(&setup, 1, 2);
    let (Some(_), true) = setup.exclude(first).unwrap() else {
        panic!("the import was not excluded");
    };
    assert_eq!(setup.counted(), (2, 900));
}

/// Once the first file is excluded by the hint's route, the copy a third file added is still marked onto the first file's row, which counts nowhere, and the second file is the only source of the row that counts. Excluding the second file is refused; the undo of the copy's mark asks for the undo of the later mark first, then is refused for the two rows that would count, and no row can be marked onto the first file's row while its file is excluded. The way on is to undo that exclusion, exclude the second file, then exclude the first file again: the purchase is counted at every step (ADR-0006 decision 15, issue #316).
#[test]
fn excluding_a_second_file_after_the_first_one_the_marks_lead_to_counts_the_purchase_at_every_step()
{
    let setup = setup();
    let import = |amount: i64| {
        setup
            .import(
                setup.account,
                Format::Csv,
                vec![row(None, amount, "2026-12-01", "COFFEE")],
            )
            .unwrap()
            .import
    };
    let first = import(400);
    let second = import(450);
    let marked = setup.mark(TransactionId(2), TransactionId(1));
    import(450);
    setup.exclusion_refused(first, 2, 1);
    let copy_marked = setup.mark(TransactionId(3), TransactionId(1));
    setup.undo_mark(marked).unwrap();
    let kept_marked = setup.mark(TransactionId(1), TransactionId(2));
    let (Some(exclusion), true) = setup.exclude(first).unwrap() else {
        panic!("the import was not excluded");
    };
    assert_eq!(setup.counted(), (1, 450));

    setup.exclusion_refused(second, 3, 1);
    let refused = setup.undo_mark(copy_marked);
    assert!(
        matches!(
            &refused,
            Err(StorageError::UndoWouldCountTwice { transactions, cause: crate::storage::CountedTwice::Kept, .. })
                if transactions[..] == [TransactionId(3), TransactionId(2)]
        ),
        "{refused:?}"
    );
    setup.undo_mark(kept_marked).unwrap();
    assert_eq!(setup.counted(), (1, 450));
    let refused = setup.undo_mark(copy_marked);
    assert!(
        matches!(
            &refused,
            Err(StorageError::UndoWouldCountTwice { transactions, cause: crate::storage::CountedTwice::Reported, .. })
                if transactions[..] == [TransactionId(2), TransactionId(3)]
        ),
        "{refused:?}"
    );
    let refused = setup
        .database
        .write(
            owner(Operation::MarkDuplicate),
            Mode::Save,
            move |journal| journal.mark_duplicate(TransactionId(2), TransactionId(1)),
        )
        .blocking_recv()
        .unwrap();
    assert!(
        matches!(refused, Err(StorageError::KeptNotCounted(TransactionId(1)))),
        "{refused:?}"
    );

    setup.undo_exclusion(exclusion).unwrap();
    assert_eq!(setup.counted(), (2, 850), "both files are live again");
    let (Some(_), true) = setup.exclude(second).unwrap() else {
        panic!("the import was not excluded");
    };
    assert_eq!(setup.counted(), (1, 400));
    setup.exclusion_refused(first, 3, 1);
    setup.undo_mark(copy_marked).unwrap();
    assert_eq!(setup.counted(), (2, 850), "no mark joins the two rows now");
    let (Some(_), true) = setup.exclude(first).unwrap() else {
        panic!("the import was not excluded");
    };
    assert_eq!(setup.counted(), (1, 450), "the third file's row counts");
}

#[test]
fn excluding_a_file_that_holds_both_a_marked_row_and_the_row_it_keeps_is_accepted_and_its_undo_counts_the_purchase_once()
 {
    let setup = setup();
    let imported = setup
        .import(
            setup.account,
            Format::Csv,
            vec![
                row(None, 400, "2026-12-01", "K"),
                row(None, 450, "2026-12-02", "A"),
            ],
        )
        .unwrap();
    mark(&setup, 2, 1);
    let (Some(exclusion), true) = setup.exclude(imported.import).unwrap() else {
        panic!("the import was not excluded");
    };
    assert_eq!(setup.counted(), (0, 0), "no live source reports either row");
    setup.undo_exclusion(exclusion).unwrap();
    assert_eq!(setup.counted(), (1, 400), "the mark still holds");
}

#[test]
fn excluding_one_of_two_sources_of_the_transaction_a_live_row_is_marked_onto_is_accepted_and_its_undo_counts_the_purchase_once()
 {
    let setup = setup();
    let bank = setup.bank();
    setup.sync(
        &bank,
        vec![provider("p-1", 400, "2026-12-01", "BUS", false)],
    );
    let first = setup
        .import(
            bank.account,
            Format::Csv,
            vec![row(None, 400, "2026-12-01", "BUS")],
        )
        .unwrap();
    setup
        .import(
            setup.account,
            Format::Csv,
            vec![row(None, 450, "2026-12-02", "A")],
        )
        .unwrap();
    mark(&setup, 2, 1);
    assert_eq!(setup.counted(), (1, 400));
    let (Some(exclusion), true) = setup.exclude(first.import).unwrap() else {
        panic!("the import was not excluded");
    };
    assert_eq!(setup.counted(), (1, 400), "the provider still reports T1");
    setup.undo_exclusion(exclusion).unwrap();
    assert_eq!(setup.counted(), (1, 400));
}

// The owner's exclusion of an import that would leave a purchase counted more often than a live source reports it (ADR-0006 decision 17, issue #272).

impl Setup {
    /// The provider's `p-1` at 400 (T1), the first file's two purchases at 450 (T2 and T3), the owner's mark of T2 as a duplicate of T1, then a second file's copy at 450, which joins T3. Returns the first file.
    fn two_files_and_a_mark(&self, bank: &Bank) -> ImportId {
        let (first, _) = a_file_s_row_marked_onto_the_provider_s_copy(self, bank);
        let second = self
            .import(
                bank.account,
                Format::Csv,
                vec![row(None, 450, "2026-12-01", "BUS")],
            )
            .unwrap();
        assert_eq!((second.added, second.linked), (0, 1));
        assert_eq!(
            count(
                &self.path,
                "SELECT transaction_id FROM transaction_links WHERE file_import_id = 2"
            ),
            3,
            "the second file's copy joins T3"
        );
        first
    }

    /// [`Setup::two_files_and_a_mark`], then the provider's correction of `p-1` to 450, whose link stays on T1 (decision 6). Returns the first file.
    fn two_files_a_mark_and_a_correction(&self, bank: &Bank) -> ImportId {
        let first = self.two_files_and_a_mark(bank);
        correct_p1(self, bank, &[]);
        assert_eq!(
            self.counted(),
            (2, 900),
            "the first file reports two purchases"
        );
        first
    }

    /// The owner's exclusion of `import`, which must be refused with `exclusion_would_count_twice` naming `transactions`, and must change nothing: no transaction, mark, link, journal entry, or batch, and the import stays live.
    fn exclusion_refused_as_counting_twice(&self, import: ImportId, transactions: &[i64]) {
        let before = self.snapshot();
        let counted = self.counted();
        let refused = self.exclude(import);
        let named: Vec<TransactionId> = transactions.iter().copied().map(TransactionId).collect();
        assert!(
            matches!(
                &refused,
                Err(StorageError::ExclusionWouldCountTwice { import: excluded, transactions })
                    if *excluded == import && *transactions == named
            ),
            "{refused:?}"
        );
        assert_eq!(self.snapshot(), before, "a refusal changes nothing");
        assert_eq!(self.counted(), counted);
        assert!(
            file_imports(path(self))
                .iter()
                .any(|stored| stored.id == import && !stored.excluded),
            "the import stays live"
        );
    }
}

#[test]
fn excluding_a_file_whose_marked_row_held_a_second_copy_of_the_provider_s_corrected_purchase_is_refused_and_changes_nothing()
 {
    let setup = setup();
    let bank = setup.bank();
    let first = setup.two_files_a_mark_and_a_correction(&bank);
    setup.exclusion_refused_as_counting_twice(first, &[1, 3]);
    assert_eq!(setup.counted(), (2, 900));
}

#[test]
fn excluding_the_file_once_the_owner_marks_the_second_file_s_copy_as_a_duplicate_of_the_provider_s_is_accepted_and_undone()
 {
    let setup = setup();
    let bank = setup.bank();
    let first = setup.two_files_a_mark_and_a_correction(&bank);
    mark(&setup, 3, 1);
    let (Some(exclusion), true) = setup.exclude(first).unwrap() else {
        panic!("the import was not excluded");
    };
    assert_eq!(
        setup.counted(),
        (1, 450),
        "the provider and the second file each report one copy"
    );
    setup.undo_exclusion(exclusion).unwrap();
    assert_eq!(
        setup.counted(),
        (1, 450),
        "the marks still hold, so the file's copies count through T1"
    );
}

#[test]
fn excluding_a_file_that_counts_no_purchase_past_a_live_source_is_accepted_and_its_undo_restores_the_count()
 {
    let setup = setup();
    let bank = setup.bank();
    let first = setup.two_files_and_a_mark(&bank);
    assert_eq!(setup.counted(), (2, 850));
    let (Some(exclusion), true) = setup.exclude(first).unwrap() else {
        panic!("the import was not excluded");
    };
    assert_eq!(
        setup.counted(),
        (2, 850),
        "the provider reports T1 and the second file T3"
    );
    setup.undo_exclusion(exclusion).unwrap();
    assert_eq!(setup.counted(), (2, 850));
}

#[test]
fn undoing_an_exclusion_whose_row_the_owner_marked_as_a_duplicate_of_the_provider_s_copy_moves_no_link()
 {
    let setup = setup();
    let bank = setup.bank();
    let (exclusion, category) = excluded_row_then_a_provider_removal(&setup, &bank);
    setup
        .database
        .write(
            owner(Operation::MarkDuplicate),
            Mode::Save,
            move |journal| journal.mark_duplicate(TransactionId(1), TransactionId(2)),
        )
        .blocking_recv()
        .unwrap()
        .unwrap();
    let links = provider_links(path(&setup));
    setup.undo_exclusion(exclusion).unwrap();
    assert_eq!(
        setup.counted(),
        (1, 400),
        "the marked row stays out of the count"
    );
    assert_eq!(provider_links(path(&setup)), links, "no link moves");
    let copies: Vec<(SetCategory, bool)> = transactions(path(&setup))
        .into_iter()
        .map(|stored| ((stored.category, stored.category_set_by), stored.counted))
        .collect();
    assert_eq!(copies, [((None, None), false), (category, true)]);
}

/// How many transactions of each (amount, day) a source reports.
type Counts = std::collections::BTreeMap<(i64, u8), usize>;

fn tally(rows: &[(i64, u8)]) -> Counts {
    let mut counts = Counts::new();
    for key in rows {
        *counts.entry(*key).or_default() += 1;
    }
    counts
}

/// One import of the property test: the import, what it reports, whether it is live, and the rows it was made of.
type Import = (ImportId, Counts, bool, Vec<(i64, u8)>);

/// Imports `rows` of (amount, day) into `account` as one CSV file.
fn import_rows(
    setup: &Setup,
    account: AccountId,
    rows: Vec<(i64, u8)>,
) -> Result<Import, TestCaseError> {
    let file = rows
        .iter()
        .map(|(amount, day)| row(None, 100 + amount, &format!("2026-12-0{day}"), "SHOP"))
        .collect();
    let imported = setup.import(account, Format::Csv, file).unwrap();
    prop_assert_eq!(imported.added + imported.linked, rows.len());
    Ok((imported.import, tally(&rows), true, rows))
}

/// One step of the property test. A number chooses an entry of a list by its place, taken modulo the list's length.
#[derive(Clone, Debug)]
enum Step {
    /// A provider update that adds transactions of (amount, day, pending) under new identifiers.
    Sync(Vec<(i64, u8, bool)>),
    /// A provider update that removes one transaction it supplied before.
    Remove(usize),
    /// A provider update that sends again, as modified, one transaction it supplied before.
    Resend(usize),
    /// One provider update that removes one transaction it still reports and sends the same purchase, posted, under a new identifier that names one of its pending transactions, the second one chosen, as its pending version.
    Replace(usize, usize),
    /// A file import of rows of (amount, day).
    Import(Vec<(i64, u8)>),
    /// A file import of the rows one earlier import was made of, which a correction by the provider never changes.
    Reimport(usize),
    /// The exclusion of one import.
    Exclude(usize),
    /// An agent's classify of one transaction of the work queue, a pending one when true, in a batch of its own.
    Classify(usize, bool),
    /// The agent's undo of its latest classify, correct, or redo batch that is not undone.
    Undo,
    /// The agent's undo of its latest undo that is not undone, which applies the batch that undo reversed again.
    Redo,
    /// A rule that matches every transaction, made once.
    Rule,
    /// An agent's correction of one transaction that has a category, in a batch of its own.
    Correct(usize),
    /// The owner's undo of one exclusion not undone yet.
    Include(usize),
    /// One provider update that modifies one posted transaction it still reports, the first one chosen, to (amount, day), and removes another it still reports, the second one chosen, when there is one.
    Modify(usize, (i64, u8), Option<usize>),
    /// The owner's removal of the connection, then a new connection to the same bank that reopens its account; later provider updates come from the new connection.
    Reconnect,
    /// The owner's mark of one posted transaction not marked yet, the first chosen, as a duplicate of one counted transaction, the second chosen, whatever their sources, amounts and days (ADR-0006 decision 9).
    Mark(usize, usize),
    /// The owner's undo of one mark not undone yet.
    UndoMark(usize),
    /// The owner's separation of the transaction one mark not undone yet marked from the transaction it kept.
    Separate(usize),
}

/// Writes [`OPERATIONS`] from one list of journal operations, with a match over the same list that has no wildcard arm: an operation the list leaves out does not compile, and one it names twice is an unreachable pattern, which the lints refuse (#212).
macro_rules! every_operation {
    ($($variant:ident),+ $(,)?) => {
        /// Every journal operation, once each, as [`steps_of`] maps each one.
        const OPERATIONS: [Operation; [$(Operation::$variant),+].len()] = [$(Operation::$variant),+];
        const _: fn(Operation) = |operation| match operation {
            $(Operation::$variant => {})+
        };
    };
}

every_operation!(
    CreateKey,
    RemoveKey,
    EditCategories,
    Restore,
    CreateAccount,
    CloseAccount,
    ProviderSync,
    Classify,
    ImportFile,
    ConnectBank,
    ExcludeImport,
    RepairConnection,
    RemoveConnection,
    Undo,
    ApproveCategoryRequest,
    DeclineCategoryRequest,
    Correct,
    MarkDuplicate,
    SeparatePurchases,
);

/// The steps that stand for the batches of `operation`, each with its weight. The match has no wildcard arm, so a new operation with no steps here does not compile (#212). Syncs, imports, removals and classifications weigh more, so that runs often reach a link that moves from a copy with a category to one without.
fn steps_of(operation: Operation) -> Vec<(u32, BoxedStrategy<Step>)> {
    match operation {
        // The sub-cases of one provider update, the ProviderSync operation, listed by hand: new transactions, a removal, a transaction sent again, a replacement under a new identifier, and a correction.
        Operation::ProviderSync => vec![
            (
                2,
                prop::collection::vec((0_i64..2, 1_u8..3, any::<bool>()), 0..4)
                    .prop_map(Step::Sync)
                    .boxed(),
            ),
            (2, any::<usize>().prop_map(Step::Remove).boxed()),
            (1, any::<usize>().prop_map(Step::Resend).boxed()),
            (
                2,
                (any::<usize>(), any::<usize>())
                    .prop_map(|(removed, pending)| Step::Replace(removed, pending))
                    .boxed(),
            ),
            (
                2,
                (
                    any::<usize>(),
                    (0_i64..2, 1_u8..3),
                    prop::option::of(any::<usize>()),
                )
                    .prop_map(|(modified, key, removed)| Step::Modify(modified, key, removed))
                    .boxed(),
            ),
        ],
        // The sub-cases of the ImportFile operation: a new file, and a file imported again.
        Operation::ImportFile => vec![
            (
                2,
                prop::collection::vec((0_i64..2, 1_u8..3), 0..4)
                    .prop_map(Step::Import)
                    .boxed(),
            ),
            (1, any::<usize>().prop_map(Step::Reimport).boxed()),
        ],
        Operation::ExcludeImport => vec![(2, any::<usize>().prop_map(Step::Exclude).boxed())],
        // The sub-cases of the Classify operation: an agent's classify, and a rule.
        Operation::Classify => vec![
            (
                2,
                (any::<usize>(), any::<bool>())
                    .prop_map(|(chosen, pending)| Step::Classify(chosen, pending))
                    .boxed(),
            ),
            (1, Just(Step::Rule).boxed()),
        ],
        Operation::Correct => vec![(1, any::<usize>().prop_map(Step::Correct).boxed())],
        // The sub-cases of the Undo operation: the agent's undo and its redo, and the owner's undo of an exclusion and of a mark.
        Operation::Undo => vec![
            (1, Just(Step::Undo).boxed()),
            (1, Just(Step::Redo).boxed()),
            (2, any::<usize>().prop_map(Step::Include).boxed()),
            (2, any::<usize>().prop_map(Step::UndoMark).boxed()),
        ],
        Operation::MarkDuplicate => vec![(
            2,
            (any::<usize>(), any::<usize>())
                .prop_map(|(marked, kept)| Step::Mark(marked, kept))
                .boxed(),
        )],
        Operation::SeparatePurchases => vec![(1, any::<usize>().prop_map(Step::Separate).boxed())],
        // The removal of the connection, then the new connection to the same bank that Reconnect makes, which stands for ConnectBank too.
        Operation::RemoveConnection => vec![(1, Just(Step::Reconnect).boxed())],
        // The first connection is made before the steps; a new one is Reconnect's, under RemoveConnection.
        Operation::ConnectBank => vec![],
        // These change no count: keys, categories and their requests, an account made or closed with its transactions still counted, and a repaired connection. A restore replaces the whole database, which the backup and restore tests cover.
        Operation::CreateKey
        | Operation::RemoveKey
        | Operation::EditCategories
        | Operation::Restore
        | Operation::CreateAccount
        | Operation::CloseAccount
        | Operation::RepairConnection
        | Operation::ApproveCategoryRequest
        | Operation::DeclineCategoryRequest => vec![],
    }
}

/// One step, chosen from the steps of every journal operation by their weights.
fn step() -> impl Strategy<Value = Step> {
    proptest::strategy::Union::new_weighted(OPERATIONS.into_iter().flat_map(steps_of).collect())
}

/// An agent key made directly, for the agent's classify and undo.
fn agent_key(path: &Path) -> crate::storage::KeyId {
    let conn = rusqlite::Connection::open(path).unwrap();
    conn.execute(
        "INSERT INTO batches (created_at, actor, operation) VALUES (1, 'owner', 'create_key')",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO keys (name, kind, hash, created_batch_id) VALUES ('claude', 'full', zeroblob(32), last_insert_rowid())",
        [],
    )
    .unwrap();
    crate::storage::KeyId(conn.last_insert_rowid())
}

/// A transaction's category, with the batch and the rule that set it.
type Held = (
    Option<i64>,
    Option<crate::storage::BatchId>,
    Option<crate::storage::RuleId>,
);

/// Each transaction's category and what set it, by its identifier.
fn categories(path: &Path) -> std::collections::BTreeMap<i64, Held> {
    transactions(path)
        .into_iter()
        .map(|stored| {
            (
                stored.id.0,
                (
                    stored.category,
                    stored.category_set_by,
                    stored.category_set_by_rule,
                ),
            )
        })
        .collect()
}

/// The transactions of the work queue, only the pending ones when `pending`, in the order stored.
fn work_queue(path: &Path, pending: bool) -> Vec<i64> {
    let conn = rusqlite::Connection::open(path).unwrap();
    let mut statement = conn
        .prepare(
            "SELECT work_queue.id FROM work_queue JOIN transactions ON transactions.id = work_queue.id
             WHERE NOT ?1 OR transactions.state = 'pending' ORDER BY work_queue.id",
        )
        .unwrap();
    statement
        .query_map([pending], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

/// Each posted transaction, by its identifier, with its (amount, day) and whether it is counted.
fn counted_by_id(path: &Path) -> std::collections::BTreeMap<i64, ((i64, u8), bool)> {
    transactions(path)
        .into_iter()
        .filter(|stored| stored.state == "posted")
        .map(|stored| {
            let day: u8 = stored.posted_date[8..].parse().unwrap();
            (stored.id.0, ((stored.amount - 100, day), stored.counted))
        })
        .collect()
}

/// The smallest marked transaction with a live link whose `marks`, each mark's batch with the transaction it marked and the one it kept, lead to a transaction `counted_before` holds counted and the database on `conn` counts no longer: a purchase a live source reports that the count leaves out.
fn counted_nowhere(
    conn: &rusqlite::Connection,
    marks: &[(crate::storage::BatchId, i64, i64)],
    counted_before: &std::collections::BTreeMap<i64, ((i64, u8), bool)>,
) -> Option<i64> {
    let kept: std::collections::BTreeMap<i64, i64> = marks
        .iter()
        .map(|&(_, marked, kept)| (marked, kept))
        .collect();
    let live = |transaction: i64| -> bool {
        conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM live_transaction_links WHERE transaction_id = ?1)",
            [transaction],
            |row| row.get(0),
        )
        .unwrap()
    };
    kept.keys().copied().find(|&marked| {
        let mut last = marked;
        while let Some(&next) = kept.get(&last) {
            last = next;
        }
        live(marked)
            && counted_before.get(&last).is_some_and(|before| before.1)
            && !is_counted(conn, last)
    })
}

/// The agent's undo of `target`, and the batch it wrote.
fn agent_undo(
    setup: &Setup,
    key: crate::storage::KeyId,
    target: crate::storage::BatchId,
) -> (crate::storage::BatchId, crate::storage::undo::Undone) {
    let batch = NewBatch {
        actor: Actor::Agent(key),
        operation: Operation::Undo,
        now: now(),
    };
    let (batch, undone) = setup
        .database
        .write(batch, Mode::Save, move |journal| journal.undo(target))
        .blocking_recv()
        .unwrap()
        .unwrap();
    (batch.unwrap(), undone)
}

/// Each batch whose undo stands: undone by a batch whose own undo does not stand.
fn standing_undone(path: &Path) -> std::collections::BTreeSet<crate::storage::BatchId> {
    let conn = rusqlite::Connection::open(path).unwrap();
    let mut statement = conn
        .prepare("SELECT id, undone_by_batch_id FROM batches ORDER BY id DESC")
        .unwrap();
    let batches: Vec<(i64, Option<i64>)> = statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    // An undo is always newer than the batch it undoes, so newest first each undo's own state is known.
    let mut undone = std::collections::BTreeSet::new();
    for (batch, by) in batches {
        if by.is_some_and(|by| !undone.contains(&crate::storage::BatchId(by))) {
            undone.insert(crate::storage::BatchId(batch));
        }
    }
    undone
}

/// Whether a source other than `connection` links `transaction`, whatever the state of its link: a file import, excluded or not, or another provider connection, whether or not it removed the transaction.
fn other_source_links(
    path: &Path,
    transaction: i64,
    connection: crate::storage::ConnectionId,
) -> bool {
    rusqlite::Connection::open(path)
        .unwrap()
        .query_row(
            "SELECT EXISTS (
                 SELECT 1 FROM transaction_links
                 WHERE transaction_id = ?1 AND (provider_connection_id IS NULL OR provider_connection_id <> ?2)
             )",
            rusqlite::params![transaction, connection.0],
            |row| row.get(0),
        )
        .unwrap()
}

/// The one count a query of the database returns.
fn count(path: &Path, sql: &str) -> i64 {
    rusqlite::Connection::open(path)
        .unwrap()
        .query_row(sql, [], |row| row.get(0))
        .unwrap()
}

/// A source of the property test as its links name it: a provider connection, or a file import.
type Source = (Option<i64>, Option<i64>);

/// The (amount, day) of `transaction`, and the sources that link it live.
fn facts_and_live_sources(
    conn: &rusqlite::Connection,
    transaction: i64,
) -> ((i64, u8), std::collections::BTreeSet<Source>) {
    let (amount, posted): (i64, String) = conn
        .query_row(
            "SELECT amount, posted_date FROM transactions WHERE id = ?1",
            [transaction],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    let mut statement = conn
        .prepare(
            "SELECT provider_connection_id, file_import_id FROM live_transaction_links
             WHERE transaction_id = ?1",
        )
        .unwrap();
    let sources = statement
        .query_map([transaction], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    ((amount - 100, posted[8..].parse().unwrap()), sources)
}

/// How many transactions of each (amount, day) are counted.
fn counted_counts(conn: &rusqlite::Connection) -> Counts {
    let mut statement = conn
        .prepare("SELECT amount, posted_date FROM counted_transactions")
        .unwrap();
    let counted: Vec<(i64, u8)> = statement
        .query_map([], |row| {
            let posted: String = row.get(1)?;
            Ok((row.get::<_, i64>(0)? - 100, posted[8..].parse().unwrap()))
        })
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    tally(&counted)
}

/// Each transaction marked as a duplicate, with the transaction its mark keeps.
fn marked_in(conn: &rusqlite::Connection) -> std::collections::BTreeMap<i64, i64> {
    let mut statement = conn
        .prepare("SELECT id, duplicate_of_id FROM transactions WHERE duplicate_of_id IS NOT NULL")
        .unwrap();
    statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

/// For each (amount, day), the most transactions any live source reports, with the owner's marks in `marks`, each marked transaction with the transaction its mark keeps, applied to what each source in `reports` reports. A marked row a live source links is the owner saying it is the purchase of the transaction its marks lead to, the one the last mark of the chain keeps (ADR-0006 decision 9). While that transaction is counted, the source reaches it (ADR-0006 decision 13): the source no longer reports a purchase at the row's own amount and day, and reports that purchase instead, at the amount and day of that transaction, once however many of its rows lead there, and not again when it links that transaction itself. While it is not counted, the mark leads to no counted copy, and the source still reports its row's purchase at the row's own amount and day, so a purchase the count leaves out shows. Fails when a source the model does not count as live links a marked row, or a source links a marked row at an amount and day it does not report.
fn expected_counts(
    conn: &rusqlite::Connection,
    mut reports: std::collections::BTreeMap<Source, Counts>,
    marks: &std::collections::BTreeMap<i64, i64>,
) -> Result<Counts, String> {
    let mut reached = std::collections::BTreeSet::new();
    for (&marked, &kept) in marks {
        let mut last = kept;
        while let Some(&next) = marks.get(&last) {
            last = next;
        }
        let (row, sources) = facts_and_live_sources(conn, marked);
        let (purchase, kept_sources) = facts_and_live_sources(conn, last);
        let kept_counted: bool = conn
            .query_row(
                "SELECT EXISTS (SELECT 1 FROM counted_transactions WHERE id = ?1)",
                [last],
                |row| row.get(0),
            )
            .unwrap();
        for source in sources {
            let reported = reports.get_mut(&source).ok_or_else(|| {
                format!("{source:?} links {marked} live but is not a live source")
            })?;
            let at_row = reported
                .get_mut(&row)
                .filter(|count| **count > 0)
                .ok_or_else(|| format!("{source:?} links {marked} at {row:?} but reports none"))?;
            if kept_counted {
                *at_row -= 1;
                if !kept_sources.contains(&source) && reached.insert((source, last)) {
                    *reported.entry(purchase).or_default() += 1;
                }
            }
        }
    }
    let mut expected = Counts::new();
    for counts in reports.into_values() {
        for (key, count) in counts {
            let most = expected.entry(key).or_default();
            *most = (*most).max(count);
        }
    }
    Ok(expected)
}

/// Whether the owner's undos of any nonempty set of `marks`, each mark's batch with the transaction it marked and the one it kept, one after another, the newest first, are accepted and leave `key` counted exactly as often as the live source that reports the most of it, by [`expected_counts`] on `reports` with those marks gone. The owner undoes a later mark of a chain first (ADR-0006 decision 9). Where the undo of a mark is refused because bank link moves alone, made after the mark, lead from the transaction it kept to another counted transaction ([`crate::storage::CountedTwice::Moved`]), the owner's separation of the two purchases the refusal names ends that mark instead, as its hint says (ADR-0006 decision 9). ADR-0006 decision 9 sets no limit on how many marks that way back undoes, so every set is tried; the property test's 11 steps make at most 8 marks, since a step stores at most 3 transactions and a mark needs one transaction marked and another kept, so at most 255 sets. Each try runs on a copy of the database, so nothing changes. This is the owner's way back from a purchase a live source reports that the count leaves out (ADR-0006 decision 9).
fn owner_repairs(
    path: &Path,
    marks: &[(crate::storage::BatchId, i64, i64)],
    reports: &std::collections::BTreeMap<Source, Counts>,
    key: (i64, u8),
) -> Result<bool, TestCaseError> {
    'tries: for chosen in 1_u32..(1 << marks.len()) {
        let picked = |place: usize| chosen & (1 << place) != 0;
        let dir = tempfile::tempdir().unwrap();
        let copy = dir.path().join(DATABASE_FILE);
        rusqlite::Connection::open(path)
            .unwrap()
            .execute("VACUUM INTO ?1", [copy.to_str().unwrap()])
            .unwrap();
        let Opened::Ready(database) = open(&copy).unwrap() else {
            panic!("a copy is never newer");
        };
        for place in (0..marks.len()).rev().filter(|place| picked(*place)) {
            let batch = marks[place].0;
            let answer = database
                .write(owner(Operation::Undo), Mode::Save, move |journal| {
                    journal.owner_undo(batch)
                })
                .blocking_recv()
                .unwrap();
            match answer {
                Ok((_, undone)) => prop_assert!(undone.left.is_empty(), "{:?}", undone.left),
                Err(StorageError::UndoWouldCountTwice {
                    transactions,
                    cause: crate::storage::CountedTwice::Moved,
                    ..
                }) => {
                    prop_assert_eq!(transactions.len(), 2, "{:?}", transactions);
                    prop_assert_eq!(transactions[0].0, marks[place].1);
                    let (marked, from) = (transactions[0], transactions[1]);
                    let separated = database
                        .write(
                            owner(Operation::SeparatePurchases),
                            Mode::Save,
                            move |journal| journal.separate_purchases(marked, from),
                        )
                        .blocking_recv()
                        .unwrap();
                    match separated {
                        Ok((separation, ended)) => {
                            prop_assert!(ended, "the mark the undo refused is in place");
                            // The transaction the mark kept is not counted, since link moves are followed only from a transaction that is not counted, so the owner's undo of the separation is refused and changes nothing (ADR-0006 decision 9).
                            let separation = separation.unwrap();
                            let read = || {
                                let conn = rusqlite::Connection::open(&copy).unwrap();
                                (marked_in(&conn), counted_counts(&conn))
                            };
                            let before = read();
                            let undone = database
                                .write(owner(Operation::Undo), Mode::Save, move |journal| {
                                    journal.owner_undo(separation)
                                })
                                .blocking_recv()
                                .unwrap();
                            prop_assert!(
                                matches!(
                                    undone,
                                    Err(StorageError::UndoKeptNotCounted { batch, transaction, of })
                                        if batch == separation
                                            && transaction == marked
                                            && of.0 == marks[place].2
                                ),
                                "{:?}",
                                undone
                            );
                            prop_assert_eq!(read(), before, "the refusal changes nothing");
                        }
                        Err(StorageError::SeparationWouldCountTwice { .. }) => continue 'tries,
                        Err(error) => prop_assert!(false, "{error:?}"),
                    }
                }
                Err(StorageError::UndoWouldCountTwice { .. }) => continue 'tries,
                Err(error) => prop_assert!(false, "{error:?}"),
            }
        }
        drop(database);
        let others: std::collections::BTreeMap<i64, i64> = (0..marks.len())
            .filter(|place| !picked(*place))
            .map(|place| (marks[place].1, marks[place].2))
            .collect();
        let conn = rusqlite::Connection::open(&copy).unwrap();
        let expected =
            expected_counts(&conn, reports.clone(), &others).map_err(TestCaseError::fail)?;
        let held = counted_counts(&conn).get(&key).copied().unwrap_or_default();
        if held == expected.get(&key).copied().unwrap_or_default() {
            return Ok(true);
        }
    }
    Ok(false)
}

/// What the reference model holds after a step: what each live source reports, by source; what each import reports, by its identifier, live or not; each exclusion not undone, its batch with its import; and each mark not undone, its batch with the transaction it marked and the one it kept.
#[derive(Clone, Debug)]
struct Model {
    reports: std::collections::BTreeMap<Source, Counts>,
    imports: std::collections::BTreeMap<i64, Counts>,
    exclusions: Vec<(crate::storage::BatchId, i64)>,
    marks: Vec<(crate::storage::BatchId, i64, i64)>,
}

impl Model {
    /// The model of what `provided`, sent by `connections` by their number, and `imports` report, with the owner's `exclusions`, each with the place of its import, and `marks`.
    fn of(
        provided: &[Provided],
        connections: &[crate::storage::ConnectionId],
        imports: &[Import],
        exclusions: &[(crate::storage::BatchId, usize)],
        marks: &[(crate::storage::BatchId, i64, i64)],
    ) -> Self {
        let mut reports = std::collections::BTreeMap::new();
        for (number, connection) in connections.iter().enumerate() {
            let reported: Vec<(i64, u8)> = provided
                .iter()
                .filter(|transaction| transaction.2 && transaction.3 && transaction.4 == number)
                .map(|transaction| transaction.1)
                .collect();
            reports.insert((Some(connection.0), None), tally(&reported));
        }
        for import in imports.iter().filter(|import| import.2) {
            reports.insert((None, Some(import.0.0)), import.1.clone());
        }
        Self {
            reports,
            imports: imports
                .iter()
                .map(|import| (import.0.0, import.1.clone()))
                .collect(),
            exclusions: exclusions
                .iter()
                .map(|&(batch, place)| (batch, imports[place].0.0))
                .collect(),
            marks: marks.to_vec(),
        }
    }

    /// Each marked transaction with the transaction its mark keeps.
    fn standing(&self) -> std::collections::BTreeMap<i64, i64> {
        self.marks
            .iter()
            .map(|&(_, marked, kept)| (marked, kept))
            .collect()
    }
}

/// Checks the count at `path` against `model` in both directions, for each amount and day (#212). No more transactions are counted than the live source that reports the most of them, by [`expected_counts`], so no purchase is counted more often than a live source reports it. No fewer are counted either, unless the owner's undo of marks, or the separation a refused undo names, counts the purchase left out, as [`owner_repairs`] checks. The marks in the database are the owner's marks not undone. `after` names the step, for a failure.
fn check_counts(path: &Path, model: &Model, after: &str) -> Result<(), TestCaseError> {
    let conn = rusqlite::Connection::open(path).unwrap();
    let standing = model.standing();
    prop_assert_eq!(
        marked_in(&conn),
        standing.clone(),
        "the marks are the owner's marks not undone, {}",
        after
    );
    let expected =
        expected_counts(&conn, model.reports.clone(), &standing).map_err(TestCaseError::fail)?;
    let counted = counted_counts(&conn);
    let keys: std::collections::BTreeSet<_> =
        expected.keys().chain(counted.keys()).copied().collect();
    for key in keys {
        let most = expected.get(&key).copied().unwrap_or_default();
        let held = counted.get(&key).copied().unwrap_or_default();
        prop_assert!(
            held <= most,
            "{:?}: {} counted, more than the {} a live source reports, {}",
            key,
            held,
            most,
            after
        );
        // A purchase a live source reports and the count leaves out stands only while the owner's undo of a mark, or the separation its refusal names, is accepted and counts it (ADR-0006 decision 9): a refusal there leaves it with no step back.
        prop_assert!(
            held == most || owner_repairs(path, &model.marks, &model.reports, key)?,
            "{:?}: {} counted, fewer than the {} a live source reports, {}",
            key,
            held,
            most,
            after
        );
    }
    Ok(())
}

/// An owner's step that a refusal's hint names, or a refused step sent again.
#[derive(Clone, Copy, Debug)]
enum OwnerStep {
    /// The exclusion of the import of this identifier.
    Exclude(i64),
    /// The owner's undo of this batch, an exclusion or a mark.
    Undo(crate::storage::BatchId),
    /// The mark of the first transaction as a duplicate of the second.
    Mark(i64, i64),
    /// The separation of the first transaction from the second.
    Separate(i64, i64),
}

/// Applies `step` with `database` and, when it is accepted, brings `model` up to date. A refusal comes back as its error.
fn apply(database: &Database, model: &mut Model, step: OwnerStep) -> Result<(), StorageError> {
    match step {
        OwnerStep::Exclude(import) => {
            let (batch, changed) = database
                .write(
                    owner(Operation::ExcludeImport),
                    Mode::Save,
                    move |journal| journal.exclude_import(ImportId(import)),
                )
                .blocking_recv()
                .unwrap()?;
            if let (Some(batch), true) = (batch, changed) {
                model.reports.remove(&(None, Some(import)));
                model.exclusions.push((batch, import));
            }
        }
        OwnerStep::Undo(target) => {
            let (_, undone) = database
                .write(owner(Operation::Undo), Mode::Save, move |journal| {
                    journal.owner_undo(target)
                })
                .blocking_recv()
                .unwrap()?;
            assert!(undone.left.is_empty(), "{:?}", undone.left);
            if let Some(place) = model
                .exclusions
                .iter()
                .position(|exclusion| exclusion.0 == target)
            {
                let (_, import) = model.exclusions.remove(place);
                let reported = model.imports[&import].clone();
                model.reports.insert((None, Some(import)), reported);
            }
            model.marks.retain(|mark| mark.0 != target);
        }
        OwnerStep::Mark(transaction, of) => {
            let (batch, _) = database
                .write(
                    owner(Operation::MarkDuplicate),
                    Mode::Save,
                    move |journal| {
                        journal.mark_duplicate(TransactionId(transaction), TransactionId(of))
                    },
                )
                .blocking_recv()
                .unwrap()?;
            model.marks.push((batch.unwrap(), transaction, of));
        }
        OwnerStep::Separate(transaction, from) => {
            let (_, ended) = database
                .write(
                    owner(Operation::SeparatePurchases),
                    Mode::Save,
                    move |journal| {
                        journal.separate_purchases(TransactionId(transaction), TransactionId(from))
                    },
                )
                .blocking_recv()
                .unwrap()?;
            assert!(ended, "the mark a separation names stands");
            model.marks.retain(|mark| mark.1 != transaction);
        }
    }
    Ok(())
}

/// The owner's steps that the hint of `error`, the refusal of `refused`, names in the state `conn` reads (the hints in `crate::ops`, ADR-0006 decision 9), and whether the hint then sends the refused step again. No steps and no retry where ADR-0006 lets the refusal stand: the mark stays, and the count already holds what the sources report. Fails when the hint names a step the state does not offer, or the refusal is one no hint answers.
fn hinted(
    conn: &rusqlite::Connection,
    model: &Model,
    refused: OwnerStep,
    error: &StorageError,
) -> Result<(Vec<OwnerStep>, bool), String> {
    use crate::storage::CountedTwice;
    use rusqlite::OptionalExtension;
    let facts = |transaction: i64| -> (i64, i64, String) {
        conn.query_row(
            "SELECT account_id, amount, posted_date FROM transactions WHERE id = ?1",
            [transaction],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap()
    };
    let none = || format!("the hint of {error:?}, the refusal of {refused:?}, names no step");
    let kept_by = |transaction: i64| {
        model
            .marks
            .iter()
            .find(|mark| mark.1 == transaction)
            .copied()
            .ok_or_else(|| format!("{transaction} is marked in no mark the model holds"))
    };
    match (refused, error) {
        (
            OwnerStep::Undo(batch),
            StorageError::UndoWouldCountTwice {
                transactions,
                cause,
                ..
            },
        ) => {
            let named: Vec<i64> = transactions
                .iter()
                .map(|transaction| transaction.0)
                .collect();
            if let Some(&(_, import)) = model
                .exclusions
                .iter()
                .find(|exclusion| exclusion.0 == batch)
            {
                if *cause != CountedTwice::Copies {
                    return Err(none());
                }
                // Exclude the other import that reports one of them, then undo again.
                let other: Option<i64> = conn
                    .query_row(
                        "SELECT file_import_id FROM live_transaction_links
                         WHERE transaction_id IN (SELECT value FROM json_each(?1))
                             AND file_import_id IS NOT NULL AND file_import_id <> ?2
                         ORDER BY file_import_id LIMIT 1",
                        rusqlite::params![serde_json::json!(named).to_string(), import],
                        |row| row.get(0),
                    )
                    .optional()
                    .unwrap();
                if let Some(other) = other {
                    return Ok((vec![OwnerStep::Exclude(other)], true));
                }
                // Otherwise mark one copy the import reports as a duplicate of a copy named of the same amount and posted date that another live source reports, then undo again.
                let linked = |transaction: i64, by_import: bool| -> bool {
                    conn.query_row(
                        "SELECT EXISTS (
                             SELECT 1 FROM transaction_links
                             WHERE transaction_id = ?1 AND removed_at IS NULL
                                 AND (file_import_id IS ?2) = ?3
                                 AND (?3 OR transaction_links.id IN (SELECT id FROM live_transaction_links))
                         )",
                        rusqlite::params![transaction, import, by_import],
                        |row| row.get(0),
                    )
                    .unwrap()
                };
                for &copy in named.iter().filter(|copy| linked(**copy, true)) {
                    if let Some(&other) = named.iter().find(|other| {
                        **other != copy && facts(**other) == facts(copy) && linked(**other, false)
                    }) {
                        return Ok((vec![OwnerStep::Mark(copy, other)], true));
                    }
                }
                return Err(none());
            }
            let (_, marked, kept) = model
                .marks
                .iter()
                .find(|mark| mark.0 == batch)
                .copied()
                .ok_or_else(|| format!("{batch:?} is no exclusion or mark the model holds"))?;
            match cause {
                CountedTwice::Copies => Err(none()),
                // The mark stays; a transaction named that is also a copy of the purchase the mark kept is marked as a duplicate of the kept transaction too.
                CountedTwice::Reported => Ok((
                    named
                        .iter()
                        .copied()
                        .find(|copy| {
                            *copy != marked && *copy != kept && facts(*copy) == facts(kept)
                        })
                        .map(|copy| OwnerStep::Mark(copy, kept))
                        .into_iter()
                        .collect(),
                    false,
                )),
                // Mark one copy named, never the kept transaction, as a duplicate of the kept transaction, then undo again.
                CountedTwice::KeptCopies => {
                    let copy = named
                        .iter()
                        .copied()
                        .find(|copy| *copy != kept && *copy != marked)
                        .ok_or_else(none)?;
                    Ok((vec![OwnerStep::Mark(copy, kept)], true))
                }
                // Undo each later mark, newest first, then undo again.
                CountedTwice::Kept => {
                    let mut later: Vec<crate::storage::BatchId> = model
                        .marks
                        .iter()
                        .filter(|mark| mark.0 > batch)
                        .map(|mark| mark.0)
                        .collect();
                    later.sort_unstable_by(|a, b| b.cmp(a));
                    if later.is_empty() {
                        return Err(none());
                    }
                    Ok((later.into_iter().map(OwnerStep::Undo).collect(), true))
                }
                // The mark stays unless the owner separates the two purchases named.
                CountedTwice::Moved => match named[..] {
                    [first, second] if first == marked => {
                        Ok((vec![OwnerStep::Separate(first, second)], false))
                    }
                    _ => Err(none()),
                },
            }
        }
        // Name with --from the second transaction the undo of the mark names when it refuses it: the undo, followed as its own hint says.
        (OwnerStep::Separate(transaction, _), StorageError::NotSeparable { .. }) => {
            Ok((vec![OwnerStep::Undo(kept_by(transaction)?.0)], false))
        }
        (
            OwnerStep::Separate(transaction, _),
            StorageError::SeparationWouldCountTwice {
                transactions,
                cause,
                ..
            },
        ) => {
            if *cause != CountedTwice::KeptCopies {
                // The mark stays: the transactions named already count the separated transaction's row as often as a live source reports it.
                return Ok((vec![], false));
            }
            // Mark one copy named, never the transaction the mark kept, as a duplicate of another copy named, then separate again.
            let kept = kept_by(transaction)?.2;
            let named: Vec<i64> = transactions
                .iter()
                .map(|transaction| transaction.0)
                .collect();
            let copy = named
                .iter()
                .copied()
                .find(|copy| *copy != kept)
                .ok_or_else(none)?;
            let other = named
                .iter()
                .copied()
                .find(|other| *other != copy)
                .ok_or_else(none)?;
            Ok((vec![OwnerStep::Mark(copy, other)], true))
        }
        // Mark one copy named, never a transaction a mark keeps, as a duplicate of another copy named of the same amount and posted date, then exclude the import again.
        (OwnerStep::Exclude(_), StorageError::ExclusionWouldCountTwice { transactions, .. }) => {
            let named: Vec<i64> = transactions
                .iter()
                .map(|transaction| transaction.0)
                .collect();
            named
                .iter()
                .filter(|copy| !model.marks.iter().any(|mark| mark.2 == **copy))
                .find_map(|&copy| {
                    named
                        .iter()
                        .find(|other| **other != copy && facts(**other) == facts(copy))
                        .map(|&other| (vec![OwnerStep::Mark(copy, other)], true))
                })
                .ok_or_else(none)
        }
        _ => Err(none()),
    }
}

/// Applies `step` and, when it is refused, follows the refusal's hint with [`follow`].
fn apply_hinted(
    database: &Database,
    copy: &Path,
    model: &mut Model,
    step: OwnerStep,
    depth: usize,
) -> Result<(), TestCaseError> {
    match apply(database, model, step) {
        Ok(()) => Ok(()),
        Err(error) => follow(database, copy, model, step, &error, depth),
    }
}

/// Follows the hint of `error`, the refusal of `refused`, as [`hinted`] reads it at `copy`: each step it names, each of their refusals followed in turn, then the refused step again when the hint says so. Fails past 8 steps deep, a hint that never ends.
fn follow(
    database: &Database,
    copy: &Path,
    model: &mut Model,
    refused: OwnerStep,
    error: &StorageError,
    depth: usize,
) -> Result<(), TestCaseError> {
    prop_assert!(
        depth < 8,
        "the hints go past 8 steps: {:?} refused with {:?}",
        refused,
        error
    );
    if let (
        OwnerStep::Exclude(import),
        &StorageError::ExclusionLeavesUncounted { transaction, .. },
    ) = (refused, error)
    {
        return follow_uncounted(database, copy, model, import, transaction.0, depth);
    }
    let conn = rusqlite::Connection::open(copy).unwrap();
    let (steps, again) = hinted(&conn, model, refused, error).map_err(TestCaseError::fail)?;
    drop(conn);
    for step in steps {
        apply_hinted(database, copy, model, step, depth + 1)?;
    }
    if again {
        apply_hinted(database, copy, model, refused, depth + 1)?;
    }
    Ok(())
}

/// Follows the hint of the refusal to exclude `import` because it would leave the row of `marked` counted nowhere: undo the mark, then exclude again. While the undo is refused because later marks hold the purchase, undo them, then undo again. While it is refused because other transactions already count that row, mark one it names that no source of the marked transaction reports as a duplicate of the last kept transaction, then undo again; once that lets the undo through, mark the last kept transaction as a duplicate of the marked one, then exclude again. When the last kept transaction is not counted because its own import is excluded, undo that exclusion instead, exclude `import`, then exclude that other import again (ADR-0006 decision 15).
fn follow_uncounted(
    database: &Database,
    copy: &Path,
    model: &mut Model,
    import: i64,
    marked: i64,
    depth: usize,
) -> Result<(), TestCaseError> {
    use crate::storage::CountedTwice;
    prop_assert!(
        depth < 8,
        "the hints of the refused exclusion of {} go past 8 steps",
        import
    );
    let mark = model.marks.iter().find(|mark| mark.1 == marked);
    let undo = OwnerStep::Undo(mark.expect("the refusal names a standing mark").0);
    let mut joined = None;
    loop {
        let error = match apply(database, model, undo) {
            Ok(()) => break,
            Err(error) => error,
        };
        let StorageError::UndoWouldCountTwice {
            transactions,
            cause: cause @ (CountedTwice::Kept | CountedTwice::Reported),
            ..
        } = &error
        else {
            follow(database, copy, model, undo, &error, depth + 1)?;
            break;
        };
        let conn = rusqlite::Connection::open(copy).unwrap();
        if *cause == CountedTwice::Kept {
            let (later, _) = hinted(&conn, model, undo, &error).map_err(TestCaseError::fail)?;
            drop(conn);
            for step in later {
                apply_hinted(database, copy, model, step, depth + 1)?;
            }
            return follow_uncounted(database, copy, model, import, marked, depth + 1);
        }
        let standing = model.standing();
        let kept = last_kept(&standing, marked);
        if !is_counted(&conn, kept) {
            let excluded = model.exclusions.iter().copied().find(|&(_, other)| {
                conn.query_row(
                    "SELECT EXISTS (SELECT 1 FROM transaction_links
                         WHERE transaction_id = ?1 AND file_import_id = ?2 AND removed_at IS NULL)",
                    [kept, other],
                    |row| row.get(0),
                )
                .unwrap()
            });
            drop(conn);
            // Only a provider's removal leaves the kept transaction uncounted with no exclusion to undo, and no refusal's hint covers it.
            let Some((exclusion, other)) = excluded else {
                break;
            };
            for step in [
                OwnerStep::Undo(exclusion),
                OwnerStep::Exclude(import),
                OwnerStep::Exclude(other),
            ] {
                apply_hinted(database, copy, model, step, depth + 1)?;
                let conn = rusqlite::Connection::open(copy).unwrap();
                prop_assert!(
                    facts_and_live_sources(&conn, marked).1.is_empty()
                        || is_counted(&conn, last_kept(&model.standing(), marked)),
                    "{:?} left the row of {} counted nowhere",
                    step,
                    marked
                );
            }
            return Ok(());
        }
        let own = facts_and_live_sources(&conn, marked).1;
        let reported_by_own = |named: i64| {
            standing
                .keys()
                .copied()
                .filter(|&row| row != marked && last_kept(&standing, row) == named)
                .chain([named])
                .any(|row| !facts_and_live_sources(&conn, row).1.is_disjoint(&own))
        };
        let other = transactions
            .iter()
            .map(|transaction| transaction.0)
            .find(|&named| named != marked && named != kept && !reported_by_own(named))
            .ok_or_else(|| {
                TestCaseError::fail(format!(
                    "the refused undo of the mark of {marked} names no copy only another source reports: {transactions:?}"
                ))
            })?;
        drop(conn);
        apply_hinted(
            database,
            copy,
            model,
            OwnerStep::Mark(other, kept),
            depth + 1,
        )?;
        joined = Some(kept);
    }
    if let Some(kept) = joined {
        apply_hinted(
            database,
            copy,
            model,
            OwnerStep::Mark(kept, marked),
            depth + 1,
        )?;
    }
    apply_hinted(database, copy, model, OwnerStep::Exclude(import), depth + 1)
}

/// Whether the database on `conn` counts `transaction`.
fn is_counted(conn: &rusqlite::Connection, transaction: i64) -> bool {
    conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM counted_transactions WHERE id = ?1)",
        [transaction],
        |row| row.get(0),
    )
    .unwrap()
}

/// The transaction the marks in `standing` lead to from `transaction`, the last of the chain.
fn last_kept(standing: &std::collections::BTreeMap<i64, i64>, transaction: i64) -> i64 {
    let mut last = transaction;
    while let Some(&next) = standing.get(&last) {
        last = next;
    }
    last
}

/// Follows the hint of `error`, the engine's refusal of `refused` in the state at `path` that `model` describes, on a copy of the database, so nothing changes, then checks the copy's count in both directions with [`check_counts`]. A refusal passes only when its hint names an owner's step that the journal holds and the owner can undo, or ADR-0006 lets it stand (#212, ADR-0006 decision 9).
fn follow_hint(
    path: &Path,
    model: &Model,
    refused: OwnerStep,
    error: &StorageError,
    after: &str,
) -> Result<(), TestCaseError> {
    let dir = tempfile::tempdir().unwrap();
    let copy = dir.path().join(DATABASE_FILE);
    rusqlite::Connection::open(path)
        .unwrap()
        .execute("VACUUM INTO ?1", [copy.to_str().unwrap()])
        .unwrap();
    let Opened::Ready(database) = open(&copy).unwrap() else {
        panic!("a copy is never newer");
    };
    let mut model = model.clone();
    follow(&database, &copy, &mut model, refused, error, 0)?;
    drop(database);
    check_counts(
        &copy,
        &model,
        &format!("{after}, once the hint of its refusal is followed"),
    )
}

proptest! {
    #![proptest_config(crate::proptest_cases::config(256))]

    /// Syncs, removals by the provider, transactions the provider sends again or under a new identifier, imports, exclusions, classifications, corrections, their undo, a rule, and the owner's duplicate marks and their undo, in every order (ADR-0026 decision 1), as [`every_order`] checks them.
    #[test]
    fn syncs_removals_imports_and_exclusions_in_every_order_count_each_purchase_once(
        steps in prop::collection::vec(step(), 1..12),
    ) {
        every_order(steps)?;
    }
}

#[test]
fn every_order_refuses_an_exclusion_that_counts_the_provider_s_corrected_purchase_twice_and_its_hint_lets_it_through()
 {
    every_order(vec![
        Step::Sync(vec![(0, 1, false)]),
        Step::Import(vec![(1, 1), (1, 1)]),
        Step::Mark(0, 0),
        Step::Import(vec![(1, 1)]),
        Step::Modify(0, (1, 1), None),
        Step::Exclude(0),
    ])
    .unwrap();
}

#[test]
fn every_order_carries_no_category_from_a_copy_another_live_source_keeps_counted() {
    every_order(vec![
        Step::Sync(vec![(0, 1, false), (0, 1, false)]),
        Step::Import(vec![(0, 1), (0, 1)]),
        Step::Import(vec![(0, 1)]),
        Step::Classify(1, false),
        Step::Remove(0),
    ])
    .unwrap();
}

#[test]
fn every_order_counts_the_categorized_copy_when_a_purchase_is_sent_again_after_both_copies_were_removed()
 {
    every_order(vec![
        Step::Sync(vec![(0, 1, false), (0, 1, false)]),
        Step::Classify(1, false),
        Step::Remove(0),
        Step::Replace(0, 0),
    ])
    .unwrap();
}

#[test]
fn every_order_nests_the_copies_again_when_an_exclusion_is_undone() {
    every_order(vec![
        Step::Import(vec![(0, 1)]),
        Step::Exclude(0),
        Step::Sync(vec![(0, 1, false), (0, 1, false)]),
        Step::Classify(1, false),
        Step::Remove(0),
        Step::Include(0),
    ])
    .unwrap();
}

#[test]
fn every_order_keeps_an_import_excluded_when_its_undo_would_count_a_purchase_twice() {
    every_order(vec![
        Step::Import(vec![(0, 1)]),
        Step::Exclude(0),
        Step::Sync(vec![(0, 1, false), (0, 1, false)]),
        Step::Remove(0),
        Step::Import(vec![(0, 1)]),
        Step::Include(0),
        Step::Exclude(1),
        Step::Include(0),
    ])
    .unwrap();
}

#[test]
fn every_order_undoes_the_first_batch_after_a_chain_of_three_undos() {
    every_order(vec![
        Step::Sync(vec![(0, 1, true)]),
        Step::Classify(0, true),
        Step::Correct(0),
        Step::Replace(0, 0),
        Step::Undo,
        Step::Redo,
        Step::Undo,
        Step::Undo,
    ])
    .unwrap();
}

#[test]
fn every_order_matches_again_a_copy_modified_beside_a_removal() {
    every_order(vec![
        Step::Sync(vec![(0, 1, false), (1, 1, false)]),
        Step::Import(vec![(0, 1)]),
        Step::Modify(1, (0, 1), Some(0)),
    ])
    .unwrap();
}

#[test]
fn every_order_matches_again_a_copy_modified_after_a_removal() {
    every_order(vec![
        Step::Sync(vec![(0, 1, false), (1, 1, false)]),
        Step::Import(vec![(0, 1)]),
        Step::Remove(0),
        Step::Modify(0, (0, 1), None),
    ])
    .unwrap();
}

#[test]
fn every_order_drops_a_removed_connection_s_pending_transactions_and_counts_a_reconnect_once() {
    every_order(vec![
        Step::Sync(vec![(0, 1, true), (0, 1, false), (1, 2, true)]),
        Step::Classify(0, true),
        Step::Reconnect,
        Step::Sync(vec![(0, 1, true), (0, 1, false), (1, 2, true)]),
        Step::Undo,
        Step::Redo,
        Step::Replace(0, 0),
        Step::Reconnect,
    ])
    .unwrap();
}

#[test]
fn every_order_adds_a_correction_of_a_purchase_a_file_also_reports_beside_the_file_s_copy_and_links_the_file_imported_again_to_it()
 {
    every_order(vec![
        Step::Sync(vec![(0, 1, false)]),
        Step::Import(vec![(0, 1)]),
        Step::Modify(0, (1, 1), None),
        Step::Reimport(0),
    ])
    .unwrap();
}

#[test]
fn every_order_moves_a_correction_onto_a_copy_another_file_reports() {
    every_order(vec![
        Step::Sync(vec![(0, 1, false), (0, 1, false)]),
        Step::Import(vec![(0, 1)]),
        Step::Import(vec![(1, 1)]),
        Step::Classify(1, false),
        Step::Modify(0, (1, 1), None),
    ])
    .unwrap();
}

#[test]
fn every_order_counts_a_correction_of_a_shared_copy_then_a_removal_of_the_copy_another_file_reports()
 {
    every_order(vec![
        Step::Sync(vec![(0, 1, false), (1, 1, false)]),
        Step::Import(vec![(0, 1)]),
        Step::Import(vec![(1, 1)]),
        Step::Modify(0, (1, 1), None),
        Step::Remove(1),
    ])
    .unwrap();
}

#[test]
fn every_order_counts_a_correction_of_a_shared_copy_then_a_removal_then_the_exclusion_of_the_first_file()
 {
    every_order(vec![
        Step::Sync(vec![(0, 1, false), (1, 1, false)]),
        Step::Import(vec![(0, 1)]),
        Step::Import(vec![(1, 1)]),
        Step::Modify(0, (1, 1), None),
        Step::Remove(1),
        Step::Exclude(0),
    ])
    .unwrap();
}

#[test]
fn every_order_matches_a_second_correction_of_a_shared_copy_to_the_copy_a_removal_left_with_no_live_link()
 {
    every_order(vec![
        Step::Sync(vec![(0, 1, false), (1, 1, false), (0, 2, false)]),
        Step::Import(vec![(0, 1)]),
        Step::Import(vec![(1, 1)]),
        Step::Import(vec![(0, 2)]),
        Step::Modify(0, (1, 1), None),
        Step::Remove(1),
        Step::Modify(1, (1, 1), None),
    ])
    .unwrap();
}

#[test]
fn every_order_nests_the_copies_when_a_later_correction_moves_the_link_off_a_shared_copy() {
    every_order(vec![
        Step::Sync(vec![(0, 1, false), (1, 1, false)]),
        Step::Import(vec![(0, 1)]),
        Step::Import(vec![(1, 1)]),
        Step::Import(vec![(0, 2)]),
        Step::Modify(0, (1, 1), None),
        Step::Modify(1, (0, 2), None),
    ])
    .unwrap();
}

#[test]
fn every_order_counts_a_correction_of_a_shared_copy_then_the_removal_of_the_corrected_purchase() {
    every_order(vec![
        Step::Sync(vec![(0, 1, false), (1, 1, false)]),
        Step::Import(vec![(0, 1)]),
        Step::Import(vec![(1, 1)]),
        Step::Modify(0, (1, 1), None),
        Step::Remove(0),
    ])
    .unwrap();
}

#[test]
fn every_order_counts_a_correction_of_a_copy_a_removed_connection_reports_then_a_removal_of_the_copy_a_file_reports()
 {
    every_order(vec![
        Step::Sync(vec![(0, 1, false)]),
        Step::Reconnect,
        Step::Sync(vec![(0, 1, false), (1, 1, false)]),
        Step::Import(vec![(1, 1)]),
        Step::Modify(0, (1, 1), None),
        Step::Remove(1),
    ])
    .unwrap();
}

#[test]
fn every_order_counts_once_a_correction_onto_a_copy_the_provider_removes_in_the_same_update() {
    every_order(vec![
        Step::Sync(vec![(0, 1, false), (1, 1, false)]),
        Step::Import(vec![(0, 1)]),
        Step::Import(vec![(1, 1)]),
        Step::Modify(0, (1, 1), Some(0)),
    ])
    .unwrap();
}

#[test]
fn every_order_adds_a_correction_of_a_purchase_a_removed_connection_still_reports() {
    every_order(vec![
        Step::Sync(vec![(0, 1, false)]),
        Step::Reconnect,
        Step::Sync(vec![(0, 1, false)]),
        Step::Modify(0, (1, 2), None),
    ])
    .unwrap();
}

#[test]
fn every_order_never_rewrites_a_correction_of_a_transaction_another_connection_removed() {
    every_order(vec![
        Step::Sync(vec![(0, 1, false)]),
        Step::Remove(0),
        Step::Reconnect,
        Step::Sync(vec![(0, 1, false)]),
        Step::Modify(0, (1, 1), None),
    ])
    .unwrap();
}

#[test]
fn every_order_gives_the_corrected_purchase_the_category_the_shared_copy_it_left_held_while_that_copy_stays_counted()
 {
    every_order(vec![
        Step::Rule,
        Step::Sync(vec![(0, 1, false)]),
        Step::Import(vec![(0, 1)]),
        Step::Modify(0, (1, 1), None),
    ])
    .unwrap();
    every_order(vec![
        Step::Sync(vec![(0, 1, false)]),
        Step::Import(vec![(0, 1)]),
        Step::Classify(0, false),
        Step::Modify(0, (1, 1), None),
        Step::Exclude(0),
    ])
    .unwrap();
    every_order(vec![
        Step::Sync(vec![(0, 1, false)]),
        Step::Import(vec![(0, 1)]),
        Step::Classify(0, false),
        Step::Modify(0, (1, 1), None),
        Step::Undo,
        Step::Redo,
    ])
    .unwrap();
}

#[test]
fn every_order_carries_the_category_to_the_corrected_purchase_when_the_copy_it_left_is_no_longer_counted()
 {
    every_order(vec![
        Step::Sync(vec![(0, 1, false)]),
        Step::Import(vec![(0, 1)]),
        Step::Classify(0, false),
        Step::Exclude(0),
        Step::Modify(0, (1, 1), None),
    ])
    .unwrap();
}

/// One provider transaction of the property test: its identifier, its (amount, day), whether it is posted, whether the provider still reports it, and the number of the connection that sent it, counted from 0.
type Provided = (String, (i64, u8), bool, bool, usize);

/// The identifiers of the live links from removed connections to the transactions `connection` links live under `identifiers`: a removal by `connection` ends them too (ADR-0013 decision 13).
fn removed_connections_reports(
    path: &Path,
    connection: crate::storage::ConnectionId,
    identifiers: &[&str],
) -> Vec<String> {
    let conn = rusqlite::Connection::open(path).unwrap();
    let mut statement = conn
        .prepare(
            "SELECT old.source_identifier FROM transaction_links AS own
             JOIN transaction_links AS old ON old.transaction_id = own.transaction_id
             JOIN provider_connections ON provider_connections.id = old.provider_connection_id
             WHERE own.provider_connection_id = ?1 AND own.source_identifier = ?2 AND own.removed_at IS NULL
                 AND old.removed_at IS NULL AND provider_connections.removed_at IS NOT NULL",
        )
        .unwrap();
    let mut ended = Vec::new();
    for identifier in identifiers {
        let rows = statement
            .query_map(rusqlite::params![connection.0, identifier], |row| {
                row.get(0)
            })
            .unwrap();
        ended.extend(rows.map(Result::unwrap));
    }
    ended
}

/// Marks each transaction of `provided` sent under one of `ended` no longer reported.
fn no_longer_reported(provided: &mut [Provided], ended: &[String]) {
    for transaction in provided {
        if ended.contains(&transaction.0) {
            transaction.3 = false;
        }
    }
}

/// The places in `provided` of the transactions the connection numbered `connection` sent.
fn sent_by(provided: &[Provided], connection: usize) -> Vec<usize> {
    (0..provided.len())
        .filter(|place| provided[*place].4 == connection)
        .collect()
}

/// Applies `steps` in order. After each step, for each amount and date, exactly as many transactions are counted as the live source that reports the most of them, with the owner's marks applied as [`expected_counts`] says, so two real purchases stay two and one purchase is never counted twice (ADR-0006 decisions 6, 9, 11 and 13); fewer are counted only while the owner's undo of marks, or the owner's separation of two purchases that a refused undo names, counts the purchase left out, as [`owner_repairs`] checks; and an undo the engine refuses changes nothing (ADR-0006 decisions 9 and 13); a provider's correction of a transaction another source links never rewrites it, so every other source's report stays as it was, except a removed connection's, which the correction ends, and a correction rewrites only a transaction no other source links (ADR-0006 decision 14); and the pending line holds exactly the pending transactions a connection not removed still reports (ADR-0013 decision 13). For the link a correction moves off a transaction another source links, the transaction it lands on keeps its own category if it has one; otherwise it takes the category the transaction the link left held before the update (ADR-0006 decision 14). A transaction any other link of the provider moved to in the step keeps its own category, or else, when the copy it moved from is no longer counted, holds the one that copy ends the update with; no step stops counting a transaction with a category while it starts counting one with none of the same amount and day; and no transaction holds a category set by an undone batch (ADR-0006 decisions 6 and 11, ADR-0023 decision 28, ADR-0003 decision 5). No transaction has two live links to one source, and no pending transaction has a link from a file.
fn every_order(steps: Vec<Step>) -> Result<(), TestCaseError> {
    let setup = setup();
    let mut bank = setup.bank();
    let key = agent_key(&setup.path);
    let mut provided: Vec<Provided> = Vec::new();
    // The number of the connection not removed.
    let mut current = 0;
    // Each import, what it reports, whether it is live, and the rows it was made of.
    let mut imports: Vec<Import> = Vec::new();
    // The agent's classify, correct, and redo batches not undone, oldest first.
    let mut classified: Vec<crate::storage::BatchId> = Vec::new();
    // The agent's undo batches not undone since the last classify or correct, oldest first.
    let mut undos: Vec<crate::storage::BatchId> = Vec::new();
    // Each exclusion not undone yet, with the place of its import.
    let mut exclusions: Vec<(crate::storage::BatchId, usize)> = Vec::new();
    // Each connection, by its number.
    let mut connections = vec![bank.connection];
    // Each mark not undone yet: its batch, the transaction it marked, and the transaction it kept.
    let mut marks: Vec<(crate::storage::BatchId, i64, i64)> = Vec::new();
    let mut rule_made = false;
    for (done, step) in steps.into_iter().enumerate() {
        // Only a removal, a match again, or an import included again moves a provider's link, and only these steps do those.
        let removes = matches!(
            step,
            Step::Remove(_) | Step::Replace(..) | Step::Include(_) | Step::Modify(..)
        );
        let corrects = matches!(step, Step::Modify(..));
        let links_before = provider_links(&setup.path).len();
        let categories_before = categories(&setup.path);
        let counted_before = counted_by_id(&setup.path);
        // What the sources report and the owner's steps stand for before this step, for the hint of a refusal.
        let model_before = Model::of(&provided, &connections, &imports, &exclusions, &marks);
        // The identifier a provider update corrects in this step.
        let mut corrected: Option<String> = None;
        match step {
            Step::Sync(added) => {
                let added: Vec<_> = added
                    .into_iter()
                    .map(|(amount, day, pending)| {
                        let id = format!("p-{}", provided.len());
                        provided.push((id.clone(), (amount, day), !pending, true, current));
                        provider(
                            &id,
                            100 + amount,
                            &format!("2026-12-0{day}"),
                            "SHOP",
                            pending,
                        )
                    })
                    .collect();
                let sent = added.len();
                let posted = added
                    .iter()
                    .filter(|transaction| !transaction.pending)
                    .count();
                let applied = setup.sync(&bank, added);
                prop_assert_eq!(applied.added + applied.linked, sent);
                prop_assert!(applied.linked <= posted);
            }
            Step::Remove(chosen) => {
                let sent = sent_by(&provided, current);
                if !sent.is_empty() {
                    let place = sent[chosen % sent.len()];
                    let removed = provided[place].0.clone();
                    let ended =
                        removed_connections_reports(&setup.path, bank.connection, &[&removed]);
                    setup.provider_update(&bank, vec![], &[removed.as_str()]);
                    provided[place].3 = false;
                    no_longer_reported(&mut provided, &ended);
                }
            }
            Step::Resend(chosen) => {
                let sent = sent_by(&provided, current);
                if !sent.is_empty() {
                    let place = sent[chosen % sent.len()];
                    let transaction = &mut provided[place];
                    let (amount, day) = transaction.1;
                    let sent = provider(
                        &transaction.0,
                        100 + amount,
                        &format!("2026-12-0{day}"),
                        "SHOP",
                        !transaction.2,
                    );
                    setup.resend(&bank, sent);
                    transaction.3 = true;
                }
            }
            Step::Replace(removed, pending) => {
                let reported: Vec<usize> = sent_by(&provided, current)
                    .into_iter()
                    .filter(|place| provided[*place].3)
                    .collect();
                let pendings: Vec<&String> = provided
                    .iter()
                    .filter(|transaction| !transaction.2 && transaction.4 == current)
                    .map(|transaction| &transaction.0)
                    .collect();
                if !reported.is_empty() {
                    let pending_id =
                        (!pendings.is_empty()).then(|| pendings[pending % pendings.len()].clone());
                    let place = reported[removed % reported.len()];
                    let old = provided[place].0.clone();
                    let (amount, day) = provided[place].1;
                    provided[place].3 = false;
                    let id = format!("p-{}", provided.len());
                    provided.push((id.clone(), (amount, day), true, true, current));
                    let mut sent =
                        provider(&id, 100 + amount, &format!("2026-12-0{day}"), "SHOP", false);
                    sent.pending_transaction_id = pending_id;
                    let ended = removed_connections_reports(&setup.path, bank.connection, &[&old]);
                    setup.provider_update(&bank, vec![sent], &[old.as_str()]);
                    no_longer_reported(&mut provided, &ended);
                }
            }
            Step::Import(rows) => {
                imports.push(import_rows(&setup, bank.account, rows)?);
            }
            Step::Reimport(chosen) => {
                // A file imported again is a new source like any other: each row links to a copy held at its facts or else is added, so a file that still reports what the provider since corrected links to the earlier file's copy.
                if !imports.is_empty() {
                    let rows = imports[chosen % imports.len()].3.clone();
                    imports.push(import_rows(&setup, bank.account, rows)?);
                }
            }
            Step::Exclude(chosen) => {
                if !imports.is_empty() {
                    let place = chosen % imports.len();
                    let import = &mut imports[place];
                    let before = setup.snapshot();
                    match setup.exclude(import.0) {
                        Ok(excluded) => {
                            if let (Some(batch), true) = excluded {
                                exclusions.push((batch, place));
                            }
                            import.2 = false;
                            // An exclusion is never repaired by a later undo: it leaves no purchase a live source reports counted nowhere (ADR-0006 decision 15).
                            let conn = rusqlite::Connection::open(&setup.path).unwrap();
                            let lost = counted_nowhere(&conn, &marks, &counted_before);
                            prop_assert!(
                                lost.is_none(),
                                "an exclusion left a purchase a live source reports counted nowhere: {:?}",
                                lost
                            );
                        }
                        Err(
                            error @ StorageError::ExclusionLeavesUncounted {
                                import: named,
                                transaction,
                                of,
                            },
                        ) => {
                            prop_assert_eq!(named, import.0);
                            prop_assert_eq!(setup.snapshot(), before, "a refusal changes nothing");
                            prop_assert!(
                                marks
                                    .iter()
                                    .any(|&(_, marked, kept)| marked == transaction.0
                                        && kept == of.0),
                                "the refusal names a standing mark"
                            );
                            // The refusal is due: on a copy, the exclusion leaves the transaction named counted nowhere.
                            let dir = tempfile::tempdir().unwrap();
                            let copy = dir.path().join(DATABASE_FILE);
                            rusqlite::Connection::open(&setup.path)
                                .unwrap()
                                .execute("VACUUM INTO ?1", [copy.to_str().unwrap()])
                                .unwrap();
                            let conn = rusqlite::Connection::open(&copy).unwrap();
                            conn.execute(
                                "UPDATE file_imports SET excluded = 1 WHERE id = ?1",
                                [named.0],
                            )
                            .unwrap();
                            prop_assert_eq!(
                                counted_nowhere(&conn, &marks, &counted_before),
                                Some(transaction.0),
                                "the refusal names the purchase the exclusion would leave counted nowhere"
                            );
                            follow_hint(
                                &setup.path,
                                &model_before,
                                OwnerStep::Exclude(named.0),
                                &error,
                                &format!("step {done}"),
                            )?;
                        }
                        Err(StorageError::ExclusionWouldCountTwice {
                            import: named,
                            transactions,
                        }) => {
                            prop_assert_eq!(named, import.0);
                            prop_assert_eq!(setup.snapshot(), before, "a refusal changes nothing");
                            // The refusal is due: on a copy, the exclusion counts the copies named more often than a live source reports them (ADR-0006 decision 17).
                            let dir = tempfile::tempdir().unwrap();
                            let copy = dir.path().join(DATABASE_FILE);
                            rusqlite::Connection::open(&setup.path)
                                .unwrap()
                                .execute("VACUUM INTO ?1", [copy.to_str().unwrap()])
                                .unwrap();
                            let conn = rusqlite::Connection::open(&copy).unwrap();
                            conn.execute(
                                "UPDATE file_imports SET excluded = 1 WHERE id = ?1",
                                [named.0],
                            )
                            .unwrap();
                            let ids = serde_json::json!(
                                transactions
                                    .iter()
                                    .map(|transaction| transaction.0)
                                    .collect::<Vec<_>>()
                            )
                            .to_string();
                            let beyond: Vec<i64> = conn
                                .prepare(crate::storage::owner_undo::COUNTED_BEYOND_REPORTED)
                                .unwrap()
                                .query_map([ids], |row| row.get(0))
                                .unwrap()
                                .collect::<Result<_, _>>()
                                .unwrap();
                            prop_assert_eq!(
                                beyond,
                                transactions
                                    .iter()
                                    .map(|transaction| transaction.0)
                                    .collect::<Vec<_>>(),
                                "the refusal names the copies the exclusion would count past a live source"
                            );
                            follow_hint(
                                &setup.path,
                                &model_before,
                                OwnerStep::Exclude(named.0),
                                &StorageError::ExclusionWouldCountTwice {
                                    import: named,
                                    transactions,
                                },
                                &format!("step {done}"),
                            )?;
                        }
                        Err(other) => return Err(TestCaseError::fail(format!("{other:?}"))),
                    }
                }
            }
            Step::Include(chosen) => {
                if !exclusions.is_empty() {
                    let (batch, place) = exclusions[chosen % exclusions.len()];
                    let before = setup.snapshot();
                    match setup.undo_exclusion(batch) {
                        Ok(_) => {
                            exclusions.retain(|exclusion| exclusion.0 != batch);
                            imports[place].2 = true;
                        }
                        // Refused: the import stays excluded, nothing changes, and the undo can be sent again later, once the steps its hint names are taken.
                        Err(error @ StorageError::UndoWouldCountTwice { .. }) => {
                            prop_assert!(setup.snapshot() == before, "a refusal changed the data");
                            follow_hint(
                                &setup.path,
                                &model_before,
                                OwnerStep::Undo(batch),
                                &error,
                                &format!("step {done}"),
                            )?;
                        }
                        Err(error) => prop_assert!(false, "{error:?}"),
                    }
                }
            }
            Step::Modify(modified, key, removed) => {
                let reported: Vec<usize> = sent_by(&provided, current)
                    .into_iter()
                    .filter(|place| provided[*place].2 && provided[*place].3)
                    .collect();
                if !reported.is_empty() {
                    let place = reported[modified % reported.len()];
                    let others: Vec<usize> = sent_by(&provided, current)
                        .into_iter()
                        .filter(|other| provided[*other].3 && *other != place)
                        .collect();
                    let removed = removed
                        .filter(|_| !others.is_empty())
                        .map(|removed| others[removed % others.len()]);
                    let (amount, day) = key;
                    let sent = provider(
                        &provided[place].0,
                        100 + amount,
                        &format!("2026-12-0{day}"),
                        "SHOP",
                        false,
                    );
                    let removed_ids: Vec<String> = removed
                        .iter()
                        .map(|removed| provided[*removed].0.clone())
                        .collect();
                    let removed_refs: Vec<&str> = removed_ids.iter().map(String::as_str).collect();
                    // A removal, and a correction of the amount or posted date, each end the removed connections' links to the transaction (ADR-0013 decision 13, ADR-0006 decision 14).
                    let mut ending = removed_refs.clone();
                    if provided[place].1 != key {
                        ending.push(provided[place].0.as_str());
                    }
                    let ended = removed_connections_reports(&setup.path, bank.connection, &ending);
                    setup.provider_changes(&bank, vec![], vec![sent], &removed_refs);
                    no_longer_reported(&mut provided, &ended);
                    corrected = Some(provided[place].0.clone());
                    if let Some(removed) = removed {
                        provided[removed].3 = false;
                    }
                    // The connection now reports the purchase at the corrected facts, and every other source's report stays as it was, except a removed connection's, which the correction ends: a correction of a transaction another source links is the connection's removal of it and its new report of the corrected purchase (ADR-0006 decision 14).
                    provided[place].1 = key;
                }
            }
            Step::Correct(chosen) => {
                let held: Vec<(i64, i64)> = categories(&setup.path)
                    .into_iter()
                    .filter_map(|(transaction, (category, _, _))| {
                        category.map(|category| (transaction, category))
                    })
                    .collect();
                if !held.is_empty() {
                    let (transaction, expected) = held[chosen % held.len()];
                    let category = if expected == 1 { 2 } else { 1 };
                    let batch = NewBatch {
                        actor: Actor::Agent(key),
                        operation: Operation::Correct,
                        now: now(),
                    };
                    let (batch, changed) = setup
                        .database
                        .write(batch, Mode::Save, move |journal| {
                            journal.correct_transaction(
                                TransactionId(transaction),
                                crate::storage::CategoryId(expected),
                                crate::storage::CategoryId(category),
                            )
                        })
                        .blocking_recv()
                        .unwrap()
                        .unwrap();
                    prop_assert!(changed);
                    classified.push(batch.unwrap());
                    undos.clear();
                }
            }
            Step::Classify(chosen, pending) => {
                let queue = work_queue(&setup.path, pending);
                if !queue.is_empty() {
                    let transaction = TransactionId(queue[chosen % queue.len()]);
                    let batch = NewBatch {
                        actor: Actor::Agent(key),
                        operation: Operation::Classify,
                        now: now(),
                    };
                    let (batch, _) = setup
                        .database
                        .write(batch, Mode::Save, move |journal| {
                            journal.classify(transaction, crate::storage::CategoryId(1), None)
                        })
                        .blocking_recv()
                        .unwrap()
                        .unwrap();
                    classified.push(batch.unwrap());
                    undos.clear();
                }
            }
            Step::Undo => {
                if let Some(target) = classified.pop() {
                    let (batch, undone) = agent_undo(&setup, key, target);
                    prop_assert!(undone.left.is_empty(), "{:?}", undone.left);
                    undos.push(batch);
                }
            }
            Step::Redo => {
                if let Some(target) = undos.pop() {
                    let (batch, undone) = agent_undo(&setup, key, target);
                    prop_assert!(undone.left.is_empty(), "{:?}", undone.left);
                    classified.push(batch);
                }
            }
            Step::Rule => {
                if !rule_made {
                    let shop =
                        crate::storage::testing::add_spending_category(&setup.path, "Test shop");
                    crate::storage::testing::add_rule(&setup.path, "shop", shop);
                    rule_made = true;
                }
            }
            Step::Reconnect => {
                bank = setup.reconnect(&bank, &format!("item-{}", current + 2));
                connections.push(bank.connection);
                // The removed connection's posted transactions stay reported; its pending ones can never post.
                for transaction in &mut provided {
                    if transaction.4 == current && !transaction.2 {
                        transaction.3 = false;
                    }
                }
                current += 1;
            }
            Step::Mark(chosen, kept) => {
                let stored = transactions(path(&setup));
                let counted: Vec<i64> = stored
                    .iter()
                    .filter(|transaction| transaction.counted)
                    .map(|transaction| transaction.id.0)
                    .collect();
                if !counted.is_empty() {
                    let of = counted[kept % counted.len()];
                    let markable: Vec<i64> = stored
                        .iter()
                        .filter(|transaction| {
                            transaction.state == "posted"
                                && transaction.id.0 != of
                                && marks.iter().all(|mark| mark.1 != transaction.id.0)
                        })
                        .map(|transaction| transaction.id.0)
                        .collect();
                    if !markable.is_empty() {
                        let marked = markable[chosen % markable.len()];
                        let batch = setup.mark(TransactionId(marked), TransactionId(of));
                        marks.push((batch, marked, of));
                    }
                }
            }
            Step::UndoMark(chosen) => {
                if !marks.is_empty() {
                    let place = chosen % marks.len();
                    let before = setup.snapshot();
                    match setup.undo_mark(marks[place].0) {
                        Ok(_) => {
                            marks.remove(place);
                        }
                        // Refused: the mark stands, nothing changes, and the undo can be sent again later, once the steps its hint names are taken.
                        Err(error @ StorageError::UndoWouldCountTwice { .. }) => {
                            prop_assert!(setup.snapshot() == before, "a refusal changed the data");
                            follow_hint(
                                &setup.path,
                                &model_before,
                                OwnerStep::Undo(marks[place].0),
                                &error,
                                &format!("step {done}"),
                            )?;
                        }
                        Err(error) => prop_assert!(false, "{error:?}"),
                    }
                }
            }
            Step::Separate(chosen) => {
                if !marks.is_empty() {
                    let place = chosen % marks.len();
                    let (_, marked, kept) = marks[place];
                    let before = setup.snapshot();
                    let answer = setup
                        .database
                        .write(
                            owner(Operation::SeparatePurchases),
                            Mode::Save,
                            move |journal| {
                                journal
                                    .separate_purchases(TransactionId(marked), TransactionId(kept))
                            },
                        )
                        .blocking_recv()
                        .unwrap();
                    match answer {
                        Ok((_, ended)) => {
                            prop_assert!(ended, "the mark separated stands");
                            marks.remove(place);
                        }
                        // Refused: the mark stands, nothing changes, and the separation can be sent again later, once the steps its hint names are taken.
                        Err(
                            error @ (StorageError::NotSeparable { .. }
                            | StorageError::SeparationWouldCountTwice { .. }),
                        ) => {
                            prop_assert!(setup.snapshot() == before, "a refusal changed the data");
                            follow_hint(
                                &setup.path,
                                &model_before,
                                OwnerStep::Separate(marked, kept),
                                &error,
                                &format!("step {done}"),
                            )?;
                        }
                        Err(error) => prop_assert!(false, "{error:?}"),
                    }
                }
            }
        }
        let pending_reported: Vec<(i64, u8)> = provided
            .iter()
            .filter(|transaction| !transaction.2 && transaction.3)
            .map(|transaction| transaction.1)
            .collect();
        let mut pending_line = Counts::new();
        for transaction in transactions(path(&setup)) {
            let day: u8 = transaction.posted_date[8..].parse().unwrap();
            let live: bool = rusqlite::Connection::open(&setup.path)
                .unwrap()
                .query_row(
                    "SELECT EXISTS (SELECT 1 FROM live_pending_transactions WHERE id = ?1)",
                    [transaction.id.0],
                    |row| row.get(0),
                )
                .unwrap();
            if live {
                *pending_line
                    .entry((transaction.amount - 100, day))
                    .or_default() += 1;
            }
        }
        prop_assert_eq!(
            pending_line,
            tally(&pending_reported),
            "the pending line holds the pending transactions a connection not removed reports"
        );
        let categories_after = categories(&setup.path);
        let counted_after = counted_by_id(&setup.path);
        if corrects {
            // A correction rewrites only a transaction no other source links, whatever the state of that link (ADR-0006 decision 14).
            for (transaction, (key, _)) in &counted_after {
                if counted_before
                    .get(transaction)
                    .is_some_and(|(before, _)| before != key)
                {
                    prop_assert!(
                        !other_source_links(&setup.path, *transaction, bank.connection),
                        "{} was rewritten while another source links it",
                        transaction
                    );
                }
            }
        }
        let links = provider_links(&setup.path);
        for (place, (transaction, identifier, live)) in links.iter().enumerate().skip(links_before)
        {
            // A live link the step added under an identifier another transaction held before it is a moved link.
            let copy = links[..place]
                .iter()
                .rev()
                .find(|(other, held, _)| held == identifier && other != transaction);
            if let (true, true, Some((copy, _, _))) = (removes, *live, copy) {
                let own = categories_before
                    .get(transaction)
                    .copied()
                    .unwrap_or_default();
                let copy_counted = counted_after.get(copy).is_some_and(|after| after.1);
                // The link a correction moves off a transaction another source links (ADR-0006 decision 14).
                let shared = corrected.as_deref() == Some(identifier.as_str())
                    && other_source_links(&setup.path, *copy, bank.connection);
                let expected = if own.0.is_some() {
                    own
                } else if shared {
                    categories_before[copy]
                } else if copy_counted {
                    own
                } else {
                    categories_after[copy]
                };
                prop_assert_eq!(
                    categories_after[transaction],
                    expected,
                    "the link {} moved from {} to {}",
                    identifier,
                    copy,
                    transaction
                );
            }
        }
        let undone = standing_undone(&setup.path);
        for (transaction, (_, set_by, _)) in &categories_after {
            prop_assert!(
                !set_by.is_some_and(|batch| undone.contains(&batch)),
                "{} holds a category set by {:?}, whose undo stands",
                transaction,
                set_by
            );
        }
        // The counted copy holds the category: a step never stops counting a transaction with a category while it starts counting one with none of the same amount and day.
        for (transaction, (key, counted)) in &counted_after {
            let started = *counted
                && !counted_before
                    .get(transaction)
                    .is_some_and(|before| before.1);
            if started && categories_after[transaction].0.is_none() {
                let lost = counted_before.iter().find(|(other, (other_key, before))| {
                    *before
                        && other_key == key
                        && !counted_after[*other].1
                        && categories_after[*other].0.is_some()
                });
                prop_assert!(
                    lost.is_none(),
                    "{} started being counted with no category while {:?} stopped with one",
                    transaction,
                    lost
                );
            }
        }
        check_counts(
            &setup.path,
            &Model::of(&provided, &connections, &imports, &exclusions, &marks),
            &format!("after step {done}"),
        )?;
    }
    prop_assert_eq!(
            count(
                &setup.path,
                "SELECT count(*) FROM (
                     SELECT 1 FROM live_transaction_links
                     GROUP BY transaction_id, provider_connection_id, file_import_id HAVING count(*) > 1
                 )",
            ),
            0,
            "no transaction has two live links to one source"
        );
    prop_assert_eq!(
            count(
                &setup.path,
                "SELECT count(*) FROM transaction_links JOIN transactions ON transactions.id = transaction_id
                 WHERE state = 'pending' AND file_import_id IS NOT NULL",
            ),
            0,
            "a pending transaction is never matched"
        );
    Ok(())
}

#[test]
fn each_match_query_reads_the_index_of_matching_across_sources() {
    let setup = setup();
    let conn = rusqlite::Connection::open(&setup.path).unwrap();
    for query in [super::MATCH, crate::storage::sync::MATCH] {
        let plan: Vec<String> = conn
            .prepare(&format!("EXPLAIN QUERY PLAN {query}"))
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
}

/// Every order of excluding the first file, the provider's step, undoing that exclusion and undoing the mark, where each undo follows its exclusion.
fn every_second_file_order() -> Vec<Vec<TwoRowsStep>> {
    every_two_rows_order()
        .into_iter()
        .filter(|order| order.first() == Some(&TwoRowsStep::Mark))
        .map(|order| order[1..].to_vec())
        .collect()
}

#[test]
fn a_file_s_two_purchases_a_second_file_s_copy_of_one_a_mark_and_a_provider_step_count_each_purchase_once_in_every_order()
 {
    let orders = every_second_file_order();
    assert_eq!(orders.len(), 12);
    let mut wrong = Vec::new();
    for provider_step in [ProviderStep::Corrects, ProviderStep::Resends] {
        for order in &orders {
            let setup = setup();
            let bank = setup.bank();
            let (file, mark) = a_file_s_row_marked_onto_the_provider_s_copy(&setup, &bank);
            setup
                .import(
                    bank.account,
                    Format::Csv,
                    vec![row(None, 450, "2026-12-01", "BUS")],
                )
                .unwrap();
            let mut exclusion = None;
            for (done, &step) in order.iter().enumerate() {
                let steps = (provider_step, &order[..=done]);
                let before = setup.snapshot();
                let answer = match step {
                    TwoRowsStep::Exclude => setup.exclude(file).map(|(batch, _)| {
                        exclusion = batch;
                    }),
                    TwoRowsStep::Provider => {
                        if provider_step == ProviderStep::Corrects {
                            correct_p1(&setup, &bank, &[]);
                        } else {
                            setup.provider_update(&bank, vec![], &["p-1"]);
                            setup.sync(
                                &bank,
                                vec![provider("p-1", 450, "2026-12-01", "BUS", false)],
                            );
                        }
                        Ok(())
                    }
                    // The exclusion was refused, so there is none to undo.
                    TwoRowsStep::UndoExclusion => match exclusion {
                        Some(exclusion) => setup.undo_exclusion(exclusion).map(|_| ()),
                        None => Ok(()),
                    },
                    TwoRowsStep::UndoMark => setup.undo_mark(mark).map(|_| ()),
                    TwoRowsStep::Mark => unreachable!("the mark is made before every order"),
                };
                match answer {
                    Ok(()) => {}
                    Err(
                        StorageError::UndoWouldCountTwice { .. }
                        | StorageError::ExclusionWouldCountTwice { .. },
                    ) => {
                        if setup.snapshot() != before {
                            wrong.push(format!("{steps:?}: a refusal changed the data"));
                        }
                    }
                    Err(other) => panic!("{steps:?}: {other:?}"),
                }
                let at_450 = amounts(&setup)
                    .iter()
                    .filter(|&&(amount, counted)| amount == 450 && counted)
                    .count();
                if at_450 > 2 {
                    wrong.push(format!(
                        "{steps:?}: {at_450} copies at 450 counted, where no source reports more than 2"
                    ));
                }
            }
            if setup.counted() != (2, 900) {
                wrong.push(format!(
                    "{:?}: counted {:?} at the end, where the first file reports two purchases",
                    (provider_step, order),
                    setup.counted()
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// #184, state 1, in two updates: a file's two rows at 101, one marked as a duplicate of the provider's copy at 100, which the provider removes and later sends again at 101 under a new identifier. The copy joins the file's row not marked, and the file's other purchase counts again once the owner undoes the mark.
#[test]
fn every_order_lets_the_owner_count_a_marked_row_again_when_the_provider_sends_the_kept_purchase_again_at_the_row_s_amount()
 {
    every_order(vec![
        Step::Sync(vec![(0, 1, false)]),
        Step::Import(vec![(1, 1), (1, 1)]),
        Step::Mark(0, 0),
        Step::Remove(0),
        Step::Sync(vec![(1, 1, false)]),
        Step::UndoMark(0),
    ])
    .unwrap();
}

/// #184, state 2: a file's two rows at 101, one marked as a duplicate of the provider's copy at 100, a second file's row at 101, and the provider's correction to 101 while the first file is excluded. Once the file is included again, the file's other purchase counts again when the owner undoes the mark.
#[test]
fn every_order_lets_the_owner_count_a_marked_row_again_after_a_correction_while_its_file_was_excluded()
 {
    every_order(vec![
        Step::Sync(vec![(0, 1, false)]),
        Step::Import(vec![(1, 1), (1, 1)]),
        Step::Mark(0, 0),
        Step::Import(vec![(1, 1)]),
        Step::Exclude(0),
        Step::Modify(0, (1, 1), None),
        Step::Include(0),
        Step::UndoMark(0),
    ])
    .unwrap();
}

/// A file's row marked as a duplicate of another file's row, then the exclusion of the file that reports the row kept. The marked row's file is live, so the exclusion would leave its purchase counted nowhere, and it is refused; no later undo is counted on to repair it (ADR-0006 decision 15).
#[test]
fn every_order_refuses_the_exclusion_of_the_file_a_live_marked_row_s_mark_ends_at() {
    every_order(vec![
        Step::Import(vec![(0, 1)]),
        Step::Import(vec![(1, 2)]),
        Step::Mark(0, 0),
        Step::Exclude(0),
        Step::UndoMark(0),
        Step::Exclude(0),
    ])
    .unwrap();
}

/// A file's row marked as a duplicate of a provider copy at another amount, which the provider removes in the update that corrects its copy of the file's other row onto the marked row's amount. The mark leads to no counted copy, and the provider's corrected copy counts the marked row's purchase, so the owner's undo of the mark, which would count it twice, is refused and nothing is left out.
#[test]
fn every_order_counts_a_marked_row_through_a_copy_of_its_own_amount_once_the_copy_it_kept_is_removed()
 {
    every_order(vec![
        Step::Import(vec![(0, 2), (0, 1)]),
        Step::Sync(vec![(1, 1, false), (0, 1, false)]),
        Step::Mark(0, 2),
        Step::Modify(1, (0, 2), Some(0)),
        Step::UndoMark(0),
    ])
    .unwrap();
}

/// Three provider copies of one amount and day; the owner marks the second as a duplicate of the first, the provider removes the first, the owner marks the first as a duplicate of the third, and the provider removes the third. The purchase the provider still reports is counted again once the owner undoes the later mark first, then the earlier one (ADR-0006 decision 9).
#[test]
fn every_order_lets_the_owner_undo_a_chain_of_marks_newest_first_when_the_provider_removes_each_copy_kept()
 {
    every_order(vec![
        Step::Sync(vec![(0, 1, false), (0, 1, false), (0, 1, false)]),
        Step::Mark(0, 0),
        Step::Modify(1, (0, 1), Some(0)),
        Step::Mark(0, 0),
        Step::Modify(0, (0, 1), Some(0)),
        Step::UndoMark(1),
        Step::UndoMark(0),
    ])
    .unwrap();
}

/// The provider's four purchases at 1.00 and one at 1.01 on one day, over two updates; the owner marks each purchase at 1.00 as a duplicate of the one at 1.01, which the provider then removes. The four purchases the provider still reports are counted again only once the owner undoes all four marks, newest first, so the owner's way back undoes more than three marks (ADR-0006 decision 9).
#[test]
fn every_order_lets_the_owner_undo_four_marks_when_the_provider_removes_the_copy_they_kept() {
    every_order(vec![
        Step::Sync(vec![(0, 1, false), (0, 1, false), (0, 1, false)]),
        Step::Sync(vec![(0, 1, false), (1, 1, false)]),
        Step::Mark(0, 4),
        Step::Mark(0, 3),
        Step::Mark(0, 2),
        Step::Mark(0, 1),
        Step::Remove(4),
    ])
    .unwrap();
}

/// #184, state 3: the provider's copy at 1.00, a file's row at 1.01 the owner marks as a duplicate of it, and a second file's row at 1.00 on another day, onto which the provider then corrects its copy. The provider's link leaves its copy for the second file's, so the first file's purchase at 1.01 is counted nowhere and the owner's undo of the mark is refused; the owner's separation of the two purchases the refusal names counts it again, as [`owner_repairs`] checks (ADR-0006 decision 9).
#[test]
fn every_order_separates_a_file_row_marked_onto_a_provider_copy_the_provider_corrects_onto_another_file_s_copy()
 {
    every_order(vec![
        Step::Sync(vec![(0, 1, false)]),
        Step::Import(vec![(1, 1)]),
        Step::Import(vec![(0, 2)]),
        Step::Mark(0, 0),
        Step::Modify(0, (0, 2), None),
    ])
    .unwrap();
}

/// The case of #184 with no file row marked: the provider's two copies at 1.00, the first marked by the owner as a duplicate of the second, a file's row at 1.01, and the provider's correction of the second copy to 1.01. The provider's link leaves the second copy for the file's, so the provider's first purchase at 1.00 is counted nowhere while the provider still reports it; the owner's undo of the mark is accepted, since one live source, the provider, links both purchases (ADR-0006 decisions 6 and 9), and counts it again, as [`owner_repairs`] checks.
#[test]
fn every_order_undoes_a_provider_copy_marked_onto_its_other_copy_the_provider_corrects_onto_a_file_s_copy()
 {
    every_order(vec![
        Step::Sync(vec![(0, 1, false), (0, 1, false)]),
        Step::Mark(0, 1),
        Step::Import(vec![(1, 1)]),
        Step::Modify(1, (1, 1), None),
    ])
    .unwrap();
}

/// The same end reached by a removal: the provider's two copies at 1.00, a file's row at 1.00 that joins the first, and a second file's row at 1.01 the owner marks as a duplicate of the provider's second copy. The provider removes its first copy, so its link leaves the second copy for the first (ADR-0006 decision 11), the second file's purchase at 1.01 is counted nowhere, and the owner's undo of the mark is refused; the owner's separation of the two purchases the refusal names counts it again, as [`owner_repairs`] checks (ADR-0006 decision 9).
#[test]
fn every_order_separates_a_file_row_marked_onto_a_provider_copy_whose_link_a_removal_moves() {
    every_order(vec![
        Step::Sync(vec![(0, 1, false), (0, 1, false)]),
        Step::Import(vec![(0, 1)]),
        Step::Import(vec![(1, 1)]),
        Step::Mark(1, 1),
        Step::Remove(0),
    ])
    .unwrap();
}

/// #212, ADR-0006 decision 9: A is marked as a duplicate of B, then B of C. The owner's undo of the first mark is refused, and its hint, undo the later mark first, then undo again, counts each purchase once.
#[test]
fn every_order_follows_the_hint_to_undo_a_later_mark_on_the_path_first() {
    every_order(vec![
        Step::Import(vec![(0, 1), (0, 2), (1, 1)]),
        Step::Mark(0, 1),
        Step::Mark(0, 1),
        Step::UndoMark(0),
    ])
    .unwrap();
}

/// #212, ADR-0006 decision 9: a file reports 101 as A and 100 as C, the owner marks A as a duplicate of the provider's B at 100 on another day, and the provider corrects B onto C's amount and day. The undo of the mark is refused, and its hint, mark C as a duplicate of B, then undo again, counts each purchase once.
#[test]
fn every_order_follows_the_hint_to_mark_a_copy_of_the_kept_purchase_then_undo_again() {
    every_order(vec![
        Step::Sync(vec![(0, 1, false)]),
        Step::Import(vec![(1, 2), (0, 2)]),
        Step::Mark(0, 0),
        Step::Modify(0, (0, 2), None),
        Step::UndoMark(0),
    ])
    .unwrap();
}

/// #212, ADR-0006 decision 9: a file reports 101 as A, which the owner marks as a duplicate of the provider's B at 100, a second file reports 100 on another day as X, and the provider corrects B onto X, so its link moves to X. The undo of the mark is refused, and its hint, separate A from X, counts both; the owner's separation of A from B is refused, and its hint leads there too.
#[test]
fn every_order_follows_the_hint_to_separate_a_marked_row_from_the_copy_a_link_moved_to() {
    let steps = vec![
        Step::Sync(vec![(0, 1, false)]),
        Step::Import(vec![(1, 1)]),
        Step::Mark(0, 0),
        Step::Import(vec![(0, 2)]),
        Step::Modify(0, (0, 2), None),
    ];
    every_order([steps.clone(), vec![Step::UndoMark(0)]].concat()).unwrap();
    every_order([steps, vec![Step::Separate(0)]].concat()).unwrap();
}

/// #212, ADR-0006 decision 13: the provider corrects its copy onto the amount and day of a file's row while the file is excluded. The undo of the exclusion is refused, and its hint, mark the file's copy as a duplicate of the provider's, then undo again, counts the purchase once.
#[test]
fn every_order_follows_the_hint_to_mark_the_import_s_copy_then_include_it_again() {
    every_order(vec![
        Step::Sync(vec![(0, 1, false)]),
        Step::Import(vec![(1, 1)]),
        Step::Exclude(0),
        Step::Modify(0, (1, 1), None),
        Step::Include(0),
    ])
    .unwrap();
}

/// #212: the owner separates a row from the transaction its mark kept while no link moved, which ends the mark, and the row counts again.
#[test]
fn every_order_separates_a_marked_row_from_the_transaction_its_mark_kept() {
    every_order(vec![
        Step::Import(vec![(0, 1), (1, 1)]),
        Step::Mark(0, 1),
        Step::Separate(0),
    ])
    .unwrap();
}

/// #212: a file reports 101 as A, which the owner marks as a duplicate of the provider's B, and the file is imported again, so its row is added again. Separating A from B is refused while it would count the file's purchase twice, and the mark stays.
#[test]
fn every_order_lets_a_separation_that_would_count_a_row_twice_stand() {
    every_order(vec![
        Step::Sync(vec![(0, 1, false)]),
        Step::Import(vec![(1, 1)]),
        Step::Mark(0, 0),
        Step::Reimport(0),
        Step::Separate(0),
    ])
    .unwrap();
}

/// #316, ADR-0006 decision 15: file B reports 101, which the owner marks as a duplicate of file A's 100, and B is imported again while the mark stands, so its row is added again and counts. Excluding A is refused, and so is the undo of the mark. The hint, mark the added copy as a duplicate of A's row, undo the first mark, mark A's row as a duplicate of B's, then exclude again, keeps the purchase counted once.
#[test]
fn every_order_excludes_a_file_whose_marked_row_was_reported_again_by_another_file() {
    every_order(vec![
        Step::Import(vec![(0, 1)]),
        Step::Import(vec![(1, 1)]),
        Step::Mark(1, 0),
        Step::Reimport(1),
        Step::Exclude(0),
    ])
    .unwrap();
}

/// #316, ADR-0006 decision 15: a third file reports both the kept row and the marked row again, and is then the only live source of the kept one and of the copy it added. Excluding it is refused, and so is the undo of the mark. The hint, mark that copy as a duplicate of the kept row, undo the first mark, mark the kept row as a duplicate of the row that counts again, then exclude again, keeps the purchase counted once.
#[test]
fn every_order_excludes_the_file_that_alone_reported_a_marked_row_and_its_kept_row_again() {
    every_order(vec![
        Step::Import(vec![(1, 1)]),
        Step::Import(vec![(0, 1)]),
        Step::Mark(0, 1),
        Step::Import(vec![(0, 1), (1, 1)]),
        Step::Exclude(1),
        Step::Exclude(2),
    ])
    .unwrap();
}

/// #316, ADR-0006 decision 15: file B's 101 is marked as a duplicate of file A's 100 and reported again. Excluding A is refused and changes nothing; excluding B, whose row is marked, is accepted, and so is the undo of that exclusion: the purchase is counted after each step.
#[test]
fn every_order_excludes_the_marked_row_s_file_after_the_kept_row_s_file_was_refused() {
    every_order(vec![
        Step::Import(vec![(0, 1)]),
        Step::Import(vec![(1, 1)]),
        Step::Mark(1, 0),
        Step::Reimport(1),
        Step::Exclude(0),
        Step::Exclude(1),
        Step::Include(0),
    ])
    .unwrap();
}

/// #316, ADR-0006 decision 15: the owner took the steps the hint names and excluded file A, so the added copy's mark leads through A's row to file B's. Excluding B is refused, and its hint, undo the exclusion of A, exclude B, then exclude A again, keeps the purchase counted. The undo of A's exclusion is accepted from there too.
#[test]
fn every_order_excludes_the_second_file_after_the_first_one_the_marks_lead_to() {
    every_order(vec![
        Step::Import(vec![(0, 1)]),
        Step::Import(vec![(1, 1)]),
        Step::Mark(0, 0),
        Step::Reimport(1),
        Step::Mark(0, 0),
        Step::UndoMark(0),
        Step::Mark(0, 1),
        Step::Exclude(0),
        Step::Exclude(1),
        Step::Include(0),
    ])
    .unwrap();
}
