use super::{Format, ImportId, Imported, ImportedRow};
use crate::bank_text::BankText;
use crate::money::Cents;
use crate::storage::testing::{
    StoredFileLink, StoredTransaction, batches, entries, file_imports, file_links, transactions,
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
    /// The time of the next provider update: [`now`], unless a test moves it on.
    clock: std::cell::Cell<Timestamp>,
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
        clock: std::cell::Cell::new(now()),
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

    /// Ends the feed of `bank`'s account and makes `feed`, the provider's identifier for the account, the live one on the same connection.
    fn start_feed(&self, bank: &Bank, feed: &str) {
        rusqlite::Connection::open(&self.path)
            .unwrap()
            .execute(
                "UPDATE accounts SET provider_account = ?1 WHERE id = ?2",
                rusqlite::params![feed, bank.account.0],
            )
            .unwrap();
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
            .apply_changes(
                bank.connection,
                bank.item.clone(),
                from,
                changes,
                self.clock.get(),
            )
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
            .apply_changes(
                bank.connection,
                bank.item.clone(),
                from,
                changes,
                self.clock.get(),
            )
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
fn a_transaction_whose_unused_duplicate_of_id_is_set_is_never_matched() {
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
fn a_pending_transaction_that_posts_under_the_same_identifier_links_to_the_file_row() {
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
        vec![provider("p-1", 645, "2026-12-01", "COFFEE", true)],
    );
    setup.provider_changes(
        &bank,
        vec![],
        vec![provider("p-1", 645, "2026-12-01", "COFFEE", false)],
        &[],
    );
    let counted: Vec<_> = transactions(path(&setup))
        .into_iter()
        .filter(|transaction| transaction.counted)
        .map(|transaction| transaction.id)
        .collect();
    assert_eq!(counted, [TransactionId(1)]);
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
            serde_json::json!({"transaction": 1, "provider_connection": bank.connection.0, "provider_account": "acct-1", "source_identifier": "p-1"})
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
    provider_links_on(&rusqlite::Connection::open(path).unwrap())
}

/// [`provider_links`], read on `conn`.
fn provider_links_on(conn: &rusqlite::Connection) -> Vec<(i64, String, bool)> {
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
fn a_removed_copy_sent_again_after_a_new_identifier_took_its_place_is_a_second_purchase() {
    let setup = setup();
    let bank = setup.bank();
    let copy = |id| vec![provider(id, 400, "2026-12-01", "BUS", false)];
    setup.sync(&bank, copy("p-1"));
    setup.provider_update(&bank, vec![], &["p-1"]);
    setup.sync(&bank, copy("p-2"));
    let applied = setup.sync(&bank, copy("p-1"));
    assert_eq!((applied.added, applied.linked, applied.updated), (1, 0, 0));
    assert_eq!(
        setup.counted(),
        (2, 800),
        "the provider reports two purchases at 400"
    );
    assert_eq!(
        provider_links(path(&setup)),
        [
            (1, "p-1".to_owned(), false),
            (1, "p-2".to_owned(), true),
            (2, "p-1".to_owned(), true)
        ]
    );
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
        (1, 0, 1),
        "the posted version is linked to the pending one it replaced"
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
        "the sources disagree on the amount, so the overview counts both"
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
}

#[test]
fn a_csv_file_imported_again_after_a_provider_correction_links_to_the_file_s_copy() {
    a_file_imported_again_after_a_correction(Format::Csv);
}

#[test]
fn an_ofx_file_imported_again_after_a_provider_correction_links_to_the_file_s_copy() {
    a_file_imported_again_after_a_correction(Format::Ofx);
}

#[test]
fn a_correction_by_a_new_connection_takes_the_removed_connection_s_report_and_the_category_along() {
    let setup = setup();
    let bank = setup.bank();
    setup.sync(
        &bank,
        vec![provider("p-1", 400, "2026-12-01", "BUS", false)],
    );
    let new = setup.reconnect(&bank, "item-2");
    setup.sync(&new, vec![provider("q-1", 400, "2026-12-01", "BUS", false)]);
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
    let correction = setup
        .provider_changes(
            &new,
            vec![],
            vec![provider("q-1", 450, "2026-12-01", "BUS", false)],
            &[],
        )
        .batch
        .unwrap();
    assert_eq!(amounts(&setup), [(400, false), (450, true)]);
    let live: Vec<_> = provider_links(path(&setup))
        .into_iter()
        .filter(|(_, _, live)| *live)
        .map(|(transaction, identifier, _)| (transaction, identifier))
        .collect();
    assert_eq!(
        live,
        [(2, "q-1".to_owned()), (2, "p-1".to_owned())],
        "both reports of the purchase hold the corrected transaction"
    );
    let carried: Vec<serde_json::Value> = entries(path(&setup))
        .into_iter()
        .filter(|entry| {
            entry.batch == correction.0
                && entry.record == ("transaction_id", 2)
                && entry.field.as_deref() == Some("category")
        })
        .map(|entry| serde_json::from_str(&entry.new.unwrap()).unwrap())
        .collect();
    assert_eq!(
        carried,
        [
            serde_json::json!({"category": 1, "set_by": {"batch": classified.unwrap().0}, "carried_from": 1})
        ],
        "the category moves with the purchase, journaled with the batch that set it"
    );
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
    assert_eq!(setup.counted(), (1, 400));
    let new = setup.reconnect(&bank, "item-2");
    assert_eq!(setup.counted(), (1, 400));
    let applied = setup.sync(&new, vec![provider("q-1", 400, "2026-12-01", "BUS", false)]);
    assert_eq!((applied.added, applied.linked), (0, 1));
    assert_eq!(setup.counted(), (1, 400));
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
            (2, "q-1".to_owned(), true),
            (2, "p-1".to_owned(), true)
        ],
        "the removed connection's report follows the purchase the live connection corrected"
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
fn undoing_an_exclusion_after_the_provider_corrected_one_of_two_equal_purchases_counts_each_once() {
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
        [(400, true), (450, false), (450, true)],
        "the bank corrects its own copy of p-1, and the file reports the same purchase at 450"
    );
    assert_eq!(setup.counted(), (2, 850));
    setup.undo_exclusion(exclusion).unwrap();
    assert_eq!(
        setup.counted(),
        (2, 850),
        "both files and p-2 report the one purchase at 400"
    );
    assert_eq!(amounts(&setup), [(400, true), (450, false), (450, true)]);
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
    let applied = correct_p1(&setup, &bank, &[]);
    assert_eq!(
        (
            applied.added,
            applied.linked,
            applied.updated,
            applied.removed
        ),
        (0, 1, 0, 1),
        "the link to the first copy ends, and one to the second is made"
    );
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

/// Two provider purchases at 400 and 450, each also reported by a file of its own, then the provider's correction of the first to 450 and its removal of the second, in one update when `together`, or else in two. Returns the transactions.
fn a_correction_then_a_removal(together: bool) -> Rows {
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
    rows(&setup)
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
    let together = a_correction_then_a_removal(true);
    let apart = a_correction_then_a_removal(false);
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
    assert_eq!(setup.counted(), (2, 800));
    for (amount, counted) in [(400, (2, 800)), (450, (3, 1250))] {
        setup
            .import(
                bank.account,
                Format::Csv,
                vec![row(None, amount, "2026-12-01", "BUS")],
            )
            .unwrap();
        assert_eq!(setup.counted(), counted);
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
            (3, "p-1".to_owned(), true),
            (1, "p-2".to_owned(), true)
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

/// Each transaction after `turns`, in the order stored, from one purchase at 400 that the provider reports as `p-1` and a CSV file also reports, given a category directly or, when `by_rule`, by a rule as it arrives. Returns that category and what set it, then the transactions.
fn after_turns(by_rule: bool, turns: &[Turn]) -> (Held, Vec<Ended>) {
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
        match turn {
            Turn::Correct => {
                amount = 450;
                correct_p1(&setup, &bank, &[]);
            }
            Turn::Remove => {
                setup.provider_update(&bank, vec![], &["p-1"]);
            }
            Turn::Resend => {
                setup.resend(&bank, provider("p-1", amount, "2026-12-01", "BUS", false));
            }
            Turn::Exclude => exclusion = setup.exclude(import).unwrap().0,
            Turn::Include => {
                setup.undo_exclusion(exclusion.unwrap()).unwrap();
            }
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
    (given, ended)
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
            let (given, ended) = after_turns(by_rule, &turns);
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
            let (given, ended) = after_turns(by_rule, &turns);
            assert_eq!(
                ended,
                [(1, 400, true, given), (2, 450, true, given)],
                "by rule {by_rule}, {turns:?}: both copies are counted, each with the category"
            );
        }
    }
}

/// The owner's steps against the provider's, in every order that keeps the order within each, up to 4 steps after a purchase that the provider and a file report and that holds a category. The category is set before the steps, directly or by a rule: a classify placed among them names one transaction, so after the correction it reaches only that copy, whatever the rule.
#[test]
fn every_order_of_the_owner_s_and_the_provider_s_steps_ends_a_corrected_shared_purchase_with_the_same_counted_set_and_categories()
 {
    use Turn::{Correct, Exclude, Include, Remove, Resend};
    let providers: [&[Turn]; 7] = [
        &[Correct],
        &[Remove],
        &[Correct, Remove],
        &[Remove, Correct],
        &[Remove, Resend],
        &[Correct, Remove, Resend],
        &[Remove, Resend, Correct],
    ];
    let owners: [&[Turn]; 2] = [&[Exclude], &[Exclude, Include]];
    let mut compared = 0;
    for by_rule in [false, true] {
        for provider in providers {
            for owner in owners {
                if provider.len() + owner.len() > 4 {
                    continue;
                }
                let mut first: Option<(Vec<Turn>, Vec<Ended>)> = None;
                for order in interleavings(provider, owner) {
                    let (_, ended) = after_turns(by_rule, &order);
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
        compared, 66,
        "orders compared with the first order of the same steps"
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
        let (batch, left) = self.undo_exclusion_leaving(target)?;
        assert!(left.is_empty(), "{left:?}");
        Ok(batch)
    }

    /// As [`Self::undo_exclusion`], and returns the transactions whose category changed since, which the undo left as they are. The import is never left.
    fn undo_exclusion_leaving(
        &self,
        target: crate::storage::BatchId,
    ) -> Result<(Option<crate::storage::BatchId>, Vec<i64>), StorageError> {
        let (batch, undone) = self
            .database
            .write(owner(Operation::Undo), Mode::Save, move |journal| {
                journal.owner_undo(target)
            })
            .blocking_recv()
            .unwrap()?;
        Ok((batch, left_transactions(undone.left)))
    }
}

/// The transactions the undo of an exclusion left as they are. Any other record left is a failure.
fn left_transactions(left: Vec<crate::storage::journal::Record>) -> Vec<i64> {
    left.into_iter()
        .map(|record| match record {
            crate::storage::journal::Record::Transaction(transaction) => transaction.0,
            other => panic!("the undo left {other:?}"),
        })
        .collect()
}

/// What [`assert_changed_since`] compares the undo of an exclusion with, read before that undo: every journal entry, and the transactions that count.
struct BeforeUndo {
    journal: Vec<crate::storage::testing::StoredEntry>,
    counted: std::collections::BTreeSet<i64>,
}

impl BeforeUndo {
    fn read(path: &Path) -> Self {
        let counted = ids(path, "SELECT id FROM counted_transactions");
        Self {
            journal: entries(path),
            counted,
        }
    }
}

/// Every identifier that `sql` selects.
fn ids(path: &Path, sql: &str) -> std::collections::BTreeSet<i64> {
    let conn = rusqlite::Connection::open(path).unwrap();
    let mut statement = conn.prepare(sql).unwrap();
    let ids = statement.query_map([], |row| row.get(0)).unwrap();
    ids.map(Result::unwrap).collect()
}

/// Checks that the undo of the exclusion `target` left only transactions to which an exclusion undone by now, or the undo of one, had last carried a category over, and whose category a later change replaced. When `target` did not carry it over itself, the transaction it came from did not count before that undo: otherwise an earlier undo already left the category and named it.
fn assert_changed_since(
    path: &Path,
    before: &BeforeUndo,
    target: crate::storage::BatchId,
    left: &[i64],
) {
    let value = |text: &Option<String>| -> serde_json::Value {
        serde_json::from_str(text.as_deref().unwrap_or("null")).unwrap()
    };
    let settling = ids(
        path,
        "SELECT id FROM batches WHERE operation = 'exclude_import' AND undone_by_batch_id IS NOT NULL
         UNION SELECT undone_by_batch_id FROM batches
         WHERE operation = 'exclude_import' AND undone_by_batch_id IS NOT NULL",
    );
    for transaction in left {
        let categories: Vec<_> = before
            .journal
            .iter()
            .filter(|entry| {
                entry.record == ("transaction_id", *transaction)
                    && entry.field.as_deref() == Some("category")
            })
            .collect();
        let settled = categories
            .iter()
            .rfind(|entry| settling.contains(&entry.batch));
        let last = categories.last();
        assert!(
            settled.zip(last).is_some_and(|(settled, last)| {
                let (carried, now) = (value(&settled.new), value(&last.new));
                carried["carried_from"].as_i64().is_some_and(|from| {
                    settled.batch == target.0 || !before.counted.contains(&from)
                }) && last.batch > settled.batch
                    && (&carried["category"], &carried["set_by"])
                        != (&now["category"], &now["set_by"])
            }),
            "the undo of {target:?} left {transaction}, whose category did not change since: {last:?}"
        );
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
fn undoing_the_exclusion_of_a_file_whose_purchase_the_provider_was_corrected_to_counts_it_once() {
    let setup = setup();
    let bank = setup.bank();
    setup.sync(
        &bank,
        vec![provider("p-1", 400, "2026-12-01", "BUS", false)],
    );
    let exclusion = an_excluded_copy_at_450(&setup, &bank);
    correct_p1(&setup, &bank, &[]);
    assert_eq!(setup.counted(), (1, 450), "only the provider reports");

    setup.undo_exclusion(exclusion).unwrap();

    assert_eq!(
        setup.counted(),
        (1, 450),
        "the provider and the file each report one purchase at 450"
    );
}

#[test]
fn a_file_s_two_equal_purchases_its_exclusion_and_a_provider_copy_of_one_are_counted_as_reported_in_every_order()
 {
    use TwoRowsStep::{Exclude, Provider, UndoExclusion};
    for provider_step in [
        ProviderStep::Corrects,
        ProviderStep::Arrives,
        ProviderStep::Resends,
    ] {
        for order in [
            [Provider, Exclude, UndoExclusion],
            [Exclude, Provider, UndoExclusion],
            [Exclude, UndoExclusion, Provider],
        ] {
            let setup = setup();
            let bank = setup.bank();
            setup.sync(
                &bank,
                vec![provider("p-1", 400, "2026-12-01", "BUS", false)],
            );
            let file = two_file_purchases_at_450(&setup, &bank);
            assert_eq!(setup.counted(), (3, 1300));
            let mut exclusion = None;
            let (mut excluded, mut reported) = (false, false);
            for step in order {
                match step {
                    Exclude => {
                        exclusion = setup.exclude(file).unwrap().0;
                        excluded = true;
                    }
                    UndoExclusion => {
                        setup.undo_exclusion(exclusion.unwrap()).unwrap();
                        excluded = false;
                    }
                    _ => {
                        let at_450 = |id| vec![provider(id, 450, "2026-12-01", "BUS", false)];
                        match provider_step {
                            ProviderStep::Corrects => {
                                correct_p1(&setup, &bank, &[]);
                            }
                            ProviderStep::Arrives => {
                                setup.sync(&bank, at_450("p-2"));
                            }
                            ProviderStep::Resends => {
                                setup.provider_update(&bank, vec![], &["p-1"]);
                                setup.sync(&bank, at_450("p-1"));
                            }
                        }
                        reported = true;
                    }
                }
                let at_400 = i64::from(!reported || provider_step == ProviderStep::Arrives);
                let at_450 = if excluded { i64::from(reported) } else { 2 };
                assert_eq!(
                    setup.counted(),
                    (at_400 + at_450, 400 * at_400 + 450 * at_450),
                    "{provider_step:?} in {order:?}, after {step:?}"
                );
            }
        }
    }
}

#[test]
fn undoing_the_exclusion_of_a_file_with_two_amounts_the_provider_was_corrected_to_counts_each_purchase_once()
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
    assert_eq!(setup.counted(), (2, 950), "only the provider reports");

    setup.undo_exclusion(exclusion).unwrap();

    assert_eq!(
        setup.counted(),
        (2, 950),
        "the provider and the file each report one purchase at 450 and one at 500"
    );
}

#[test]
fn each_removal_and_new_copy_after_a_link_moved_leaves_the_purchases_the_sources_report() {
    let setup = setup();
    let bank = setup.bank();
    let sent = |id| provider(id, 400, "2026-12-01", "BUS", false);
    setup.sync(&bank, vec![sent("p-1"), sent("p-2")]);
    let file = setup
        .import(
            bank.account,
            Format::Csv,
            vec![row(None, 400, "2026-12-01", "BUS")],
        )
        .unwrap()
        .import;
    assert_eq!(setup.counted(), (2, 800), "the provider reports two");
    setup.provider_update(&bank, vec![], &["p-1"]);
    assert_eq!(
        setup.counted(),
        (1, 400),
        "p-2 and the file's row are one purchase"
    );
    setup.sync(&bank, vec![sent("p-3")]);
    assert_eq!(
        setup.counted(),
        (2, 800),
        "the provider reports p-2 and p-3"
    );
    setup.provider_update(&bank, vec![], &["p-2"]);
    assert_eq!(
        setup.counted(),
        (1, 400),
        "p-3 and the file's row are one purchase"
    );

    let (Some(exclusion), true) = setup.exclude(file).unwrap() else {
        panic!("the import was not excluded");
    };
    assert_eq!(setup.counted(), (1, 400), "the provider still reports p-3");
    setup.provider_update(&bank, vec![], &["p-3"]);
    assert_eq!(setup.counted(), (0, 0), "no live source reports a purchase");
    setup.undo_exclusion(exclusion).unwrap();
    assert_eq!(setup.counted(), (1, 400), "the file reports one");
}

/// A file whose one row links `transaction`, as versions before ADR-0006 decision 2 took its present order could store it: beside an excluded import's copy, they linked the row to the copy the provider reports. Imports made now never leave two files on two copies of one purchase, so the refusal guards only such data.
fn an_earlier_version_s_import(
    path: &Path,
    account: AccountId,
    transaction: i64,
) -> crate::storage::ImportId {
    let conn = rusqlite::Connection::open(path).unwrap();
    conn.execute(
        "INSERT INTO file_imports (account_id, file_name, format, imported_at) VALUES (?1, 'older.csv', 'csv', 1)",
        [account.0],
    )
    .unwrap();
    let import = conn.last_insert_rowid();
    conn.execute(
        "INSERT INTO transaction_links (transaction_id, file_import_id) VALUES (?1, ?2)",
        [transaction, import],
    )
    .unwrap();
    crate::storage::ImportId(import)
}

#[test]
fn undoing_an_exclusion_beside_another_file_of_the_same_purchase_counts_it_once() {
    let setup = setup();
    let bank = setup.bank();
    let (exclusion, _) = excluded_row_then_a_provider_removal(&setup, &bank);
    setup
        .import(
            bank.account,
            Format::Csv,
            vec![row(None, 400, "2026-12-01", "BUS")],
        )
        .unwrap();
    assert_eq!(setup.counted(), (1, 400));

    setup.undo_exclusion(exclusion).unwrap();

    assert_eq!(
        setup.counted(),
        (1, 400),
        "both files and the provider report one purchase"
    );
}

#[test]
fn undoing_an_exclusion_that_would_count_a_purchase_twice_is_refused_and_changes_nothing() {
    let setup = setup();
    let bank = setup.bank();
    let (exclusion, _) = excluded_row_then_a_provider_removal(&setup, &bank);
    let other = an_earlier_version_s_import(&setup.path, bank.account, 2);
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
    setup.exclude(other).unwrap();
    setup.undo_exclusion(exclusion).unwrap();
    assert_eq!(setup.counted(), (1, 400));
}

/// The files' links hold every copy named, so the provider ends no refusal when it corrects or removes its own purchase (ADR-0006 decision 13).
#[test]
fn undoing_an_exclusion_stays_refused_after_the_provider_corrects_or_removes_its_purchase() {
    for (corrected, removed) in [
        (
            vec![provider("p-2", 500, "2026-12-01", "BUS", false)],
            vec![],
        ),
        (vec![], vec!["p-2"]),
    ] {
        let setup = setup();
        let bank = setup.bank();
        let (exclusion, _) = excluded_row_then_a_provider_removal(&setup, &bank);
        an_earlier_version_s_import(&setup.path, bank.account, 2);
        assert!(setup.undo_exclusion(exclusion).is_err());

        setup.provider_changes(&bank, vec![], corrected, &removed);

        let refused = setup.undo_exclusion(exclusion).unwrap_err();
        assert!(
            matches!(
                &refused,
                StorageError::UndoWouldCountTwice { transactions, .. }
                    if *transactions == [TransactionId(1), TransactionId(2)]
            ),
            "{refused:?}"
        );
    }
}

/// Every transaction, every provider link, and the count of journal entries and batches.
type Snapshot = (
    Vec<StoredTransaction>,
    Vec<(i64, String, bool)>,
    usize,
    usize,
);

impl Setup {
    /// What a refused step must leave as it is.
    fn snapshot(&self) -> Snapshot {
        (
            transactions(path(self)),
            provider_links(path(self)),
            entries(path(self)).len(),
            batches(path(self)).len(),
        )
    }
}

/// The Skill line for `undo_would_count_twice`.
fn skill_line() -> &'static str {
    include_str!("../../../skills/bagang/SKILL.md")
        .lines()
        .find(|line| line.starts_with("- `undo_would_count_twice`"))
        .unwrap()
}

/// What the hint and the Skill line say of a refused undo of an exclusion: exclude the other import that reports a copy named, then undo again, and when no other import reports one, the import stays excluded (ADR-0006 decision 13).
fn assert_inclusion_hint(refused: StorageError) {
    assert!(
        matches!(&refused, StorageError::UndoWouldCountTwice { .. }),
        "{refused:?}"
    );
    let hint = crate::ops::OpError::from(refused).hint();
    for said in [
        "exclude another import that reports one of them, then undo again",
        "when no other import reports one of them, the import stays excluded",
    ] {
        assert!(hint.contains(said), "{hint}");
    }
    let skill = skill_line();
    for said in [
        "The owner excludes the other import that reports one of them, then undoes again.",
        "When no other import reports one of them, the import stays excluded.",
    ] {
        assert!(skill.contains(said), "{skill}");
    }
    let record = include_str!("../../../docs/decisions/0006-duplicate-removal.md");
    assert!(
        record.contains(
            "the owner has no step that lets the undo through: the import stays excluded."
        ),
        "decision 13"
    );
}

// A file's two equal purchases beside a provider copy a correction rewrote onto their amount and posted date (ADR-0006 decisions 6 and 13, issue #179).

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
    for table in ["transactions", "marked", "transaction_links"] {
        assert!(
            !plan
                .iter()
                .any(|step| step.starts_with(&format!("SCAN {table}"))),
            "{plan:#?}"
        );
    }
    let read = |table: &str| -> Vec<&str> {
        plan.iter()
            .filter_map(|step| step.strip_prefix(&format!("SEARCH {table} USING ")))
            .collect()
    };
    assert_eq!(
        read("marked"),
        ["AUTOMATIC COVERING INDEX (duplicate_of_id=?)"],
        "the rows marked as a duplicate of a copy are found in one index made once: {plan:#?}"
    );
    assert_eq!(
        read("transaction_links"),
        ["INDEX transaction_links_by_transaction (transaction_id=?)"; 3],
        "each link is read from the one transaction it joins: {plan:#?}"
    );
}

#[test]
fn undoing_the_exclusion_of_a_file_s_two_equal_purchases_beside_a_corrected_provider_copy_counts_them_as_two()
 {
    let setup = setup();
    let bank = setup.bank();
    let (_, exclusion) =
        two_file_purchases_excluded_then_the_provider_copy_corrected_onto_them(&setup, &bank);
    setup.undo_exclusion(exclusion).unwrap();
    assert_eq!(
        setup.counted(),
        (2, 900),
        "the file reports two purchases, and the provider one of them"
    );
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
fn a_correction_joins_a_copy_when_keeping_the_link_would_count_more_copies_than_any_source_reports()
{
    let setup = setup();
    let bank = setup.bank();
    setup.sync(
        &bank,
        vec![provider("p-1", 400, "2026-12-01", "BUS", false)],
    );
    two_file_purchases_at_450(&setup, &bank);
    two_file_purchases_at_450(&setup, &bank);
    assert_eq!(
        amounts(&setup),
        [(400, true), (450, true), (450, true)],
        "the second file's rows join T2 and T3"
    );

    correct_p1(&setup, &bank, &[]);
    assert_eq!(
        setup.counted(),
        (2, 900),
        "each file reports two purchases at 450, the provider one"
    );
}

/// One step of the owner's and the provider's work around a file's two purchases of 450 and the provider's `p-1`, at 400 until a provider step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TwoRowsStep {
    Exclude,
    /// The provider's step of the run: see [`ProviderStep`].
    Provider,
    UndoExclusion,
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

/// Every order of the three steps, each once, where the undo of the exclusion follows it.
fn every_two_rows_order() -> [[TwoRowsStep; 3]; 3] {
    use TwoRowsStep::*;
    [
        [Provider, Exclude, UndoExclusion],
        [Exclude, Provider, UndoExclusion],
        [Exclude, UndoExclusion, Provider],
    ]
}

// The owner's exclusion of an import that would leave a purchase counted more often than a live source reports it (ADR-0006 decision 17, issue #272).

impl Setup {
    /// The owner's exclusion of `import`, which must be refused with `exclusion_would_count_twice` naming `transactions`, and must change nothing: no transaction, link, journal entry, or batch, and the import stays live.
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
fn excluding_a_file_that_counts_no_purchase_past_a_live_source_is_accepted_and_its_undo_restores_the_count()
 {
    let setup = setup();
    let bank = setup.bank();
    setup.sync(
        &bank,
        vec![provider("p-1", 400, "2026-12-01", "BUS", false)],
    );
    let first = two_file_purchases_at_450(&setup, &bank);
    setup
        .import(
            bank.account,
            Format::Csv,
            vec![row(None, 450, "2026-12-01", "BUS")],
        )
        .unwrap();
    assert_eq!(setup.counted(), (3, 1300), "the second file links T2");
    let (Some(exclusion), true) = setup.exclude(first).unwrap() else {
        panic!("the import was not excluded");
    };
    assert_eq!(
        setup.counted(),
        (2, 850),
        "the provider reports T1 and the second file T2"
    );
    setup.undo_exclusion(exclusion).unwrap();
    assert_eq!(setup.counted(), (3, 1300));
}

/// One file reports two equal purchases as T1 and T2, a second file reports one of them, T1, and the provider still reports the other, T2, after it removed its copy of T1. Returns the first file.
fn a_second_file_and_a_provider_each_report_one_of_two(setup: &Setup, bank: &Bank) -> ImportId {
    let first = two_file_purchases_at_450(setup, bank);
    setup
        .import(
            bank.account,
            Format::Csv,
            vec![row(None, 450, "2026-12-01", "BUS")],
        )
        .unwrap();
    setup.sync(
        bank,
        vec![
            provider("p-1", 450, "2026-12-01", "BUS", false),
            provider("p-2", 450, "2026-12-01", "BUS", false),
        ],
    );
    setup.provider_update(bank, vec![], &["p-1"]);
    assert_eq!(live_provider_links(setup), [(2, "p-2".to_owned())]);
    assert_eq!(
        setup.counted(),
        (2, 900),
        "the first file reports two purchases"
    );
    first
}

/// The live links of every provider connection: the transaction and the identifier.
fn live_provider_links(setup: &Setup) -> Vec<(i64, String)> {
    provider_links(path(setup))
        .into_iter()
        .filter(|link| link.2)
        .map(|(transaction, identifier, _)| (transaction, identifier))
        .collect()
}

/// The owner's exclusion of `import`, which must be accepted, as its batch.
fn accepted_exclusion(setup: &Setup, import: ImportId) -> crate::storage::BatchId {
    let (Some(exclusion), true) = setup.exclude(import).unwrap() else {
        panic!("the import was not excluded");
    };
    exclusion
}

/// ADR-0006 decision 17's example: without the first file, the second file and the provider each report one purchase, so one is counted: the provider's link moves to the copy the second file reports (issue #410).
#[test]
fn excluding_a_file_beside_a_second_file_and_a_provider_that_report_one_purchase_each_counts_one() {
    let setup = setup();
    let bank = setup.bank();
    let first = a_second_file_and_a_provider_each_report_one_of_two(&setup, &bank);
    let before = counted_state(&setup.path);

    let exclusion = accepted_exclusion(&setup, first);

    assert_eq!(setup.counted(), (1, 450), "each source reports one");
    assert_eq!(live_provider_links(&setup), [(1, "p-2".to_owned())]);
    setup.undo_exclusion(exclusion).unwrap();
    assert_eq!(setup.counted(), (2, 900));
    assert_eq!(counted_state(&setup.path), before);
}

/// Two feeds of one connection each report another copy of the file's two purchases, after the bank replaced the account's feed and removed one purchase of the old one (issue #410).
#[test]
fn excluding_a_file_beside_two_feeds_that_each_report_another_copy_counts_the_purchase_once() {
    let setup = setup();
    let bank = setup.bank();
    setup.sync(
        &bank,
        vec![
            provider("p-1", 450, "2026-12-01", "BUS", false),
            provider("p-2", 450, "2026-12-01", "BUS", false),
        ],
    );
    let import = two_file_purchases_at_450(&setup, &bank);
    setup.start_feed(&bank, "acct-2");
    setup.sync(&bank, equal_purchases("acct-2", &["n-1"]));
    setup.provider_update(&bank, vec![], &["p-1"]);
    assert_eq!(setup.counted(), (2, 900), "the file reports two purchases");
    let before = counted_state(&setup.path);

    let exclusion = accepted_exclusion(&setup, import);

    assert_eq!(setup.counted(), (1, 450), "each feed reports one purchase");
    setup.undo_exclusion(exclusion).unwrap();
    assert_eq!(counted_state(&setup.path), before);
}

#[test]
fn an_exclusion_takes_the_category_of_a_copy_no_longer_counted_along_and_its_undo_gives_it_back() {
    let setup = setup();
    let bank = setup.bank();
    let first = a_second_file_and_a_provider_each_report_one_of_two(&setup, &bank);
    let category = crate::storage::testing::add_spending_category(&setup.path, "Test bus");
    let batch = crate::storage::testing::classify(&setup.path, TransactionId(2), category);
    let before = counted_state(&setup.path);

    let exclusion = accepted_exclusion(&setup, first);

    assert_eq!(
        categories(&setup.path)[&1],
        (Some(category), Some(batch), None),
        "the copy still counted holds the category"
    );
    setup.undo_exclusion(exclusion).unwrap();
    assert_eq!(counted_state(&setup.path), before);
}

#[test]
fn the_undo_of_an_exclusion_leaves_a_category_changed_since_it_was_taken_along() {
    let setup = setup();
    let bank = setup.bank();
    let first = a_second_file_and_a_provider_each_report_one_of_two(&setup, &bank);
    let bus = crate::storage::testing::add_spending_category(&setup.path, "Test bus");
    let taxi = crate::storage::testing::add_spending_category(&setup.path, "Test taxi");
    let batch = crate::storage::testing::classify(&setup.path, TransactionId(2), bus);
    let exclusion = accepted_exclusion(&setup, first);
    let key = agent_key(&setup.path);
    let (correction, _) = setup
        .database
        .write(
            NewBatch {
                actor: Actor::Agent(key),
                operation: Operation::Correct,
                now: now(),
            },
            Mode::Save,
            move |journal| {
                journal.correct_transaction(
                    TransactionId(1),
                    crate::storage::CategoryId(bus),
                    crate::storage::CategoryId(taxi),
                )
            },
        )
        .blocking_recv()
        .unwrap()
        .unwrap();

    let (_, left) = setup.undo_exclusion_leaving(exclusion).unwrap();

    assert_eq!(left, [1], "the answer names the transaction left as it is");
    assert_eq!(setup.counted(), (2, 900));
    let held = categories(&setup.path);
    assert_eq!(held[&1], (Some(taxi), correction, None));
    assert_eq!(held[&2], (Some(bus), Some(batch), None));
}

/// The bank removes the purchase whose link the exclusion moved. The undo must not bring that link back to life.
#[test]
fn the_undo_of_an_exclusion_brings_back_no_link_the_bank_removed_since() {
    let setup = setup();
    let bank = setup.bank();
    let first = a_second_file_and_a_provider_each_report_one_of_two(&setup, &bank);
    let exclusion = accepted_exclusion(&setup, first);
    setup.provider_update(&bank, vec![], &["p-2"]);
    assert_eq!(setup.counted(), (1, 450), "the second file reports one");

    setup.undo_exclusion(exclusion).unwrap();

    assert_eq!(setup.counted(), (2, 900), "the first file reports two");
    assert_eq!(live_provider_links(&setup), []);
}

/// The bank removes a purchase and reports it again unchanged. After an undone exclusion it ends where it ends without one: on the copy that the most live sources report, which both files do.
#[test]
fn a_purchase_the_bank_reports_again_ends_on_the_same_copy_with_and_without_an_undone_exclusion() {
    let [without, with] = [false, true].map(|exclude| {
        let setup = setup();
        let bank = setup.bank();
        let first = a_second_file_and_a_provider_each_report_one_of_two(&setup, &bank);
        if exclude {
            let exclusion = accepted_exclusion(&setup, first);
            setup.undo_exclusion(exclusion).unwrap();
        }
        setup.provider_update(&bank, vec![], &["p-2"]);
        assert_eq!(live_provider_links(&setup), []);
        setup.sync(
            &bank,
            vec![provider("p-2", 450, "2026-12-01", "BUS", false)],
        );
        (live_provider_links(&setup), setup.counted())
    });

    assert_eq!(with, without);
    assert_eq!(with, (named(&[(1, "p-2")]), (2, 900)));
}

/// The bank removes the purchase after the undo and reports it again at a corrected amount. The new transaction takes the category of the copy the purchase had before the exclusion, not of the one the exclusion gave it for a while. The file still reports two purchases at the old amount.
#[test]
fn a_purchase_the_bank_corrects_after_an_undone_exclusion_keeps_the_category_of_its_own_copy() {
    let setup = setup();
    let bank = setup.bank();
    let first = a_second_file_and_a_provider_each_report_one_of_two(&setup, &bank);
    let bus = crate::storage::testing::add_spending_category(&setup.path, "Test bus");
    let key = agent_key(&setup.path);
    let batch = agent_classify(&setup, key, TransactionId(2), bus);
    let exclusion = accepted_exclusion(&setup, first);
    setup.undo_exclusion(exclusion).unwrap();
    assert_eq!(categories(&setup.path)[&1], (None, None, None));
    setup.provider_update(&bank, vec![], &["p-2"]);
    assert_eq!(live_provider_links(&setup), []);

    setup.sync(
        &bank,
        vec![provider("p-2", 460, "2026-12-01", "BUS", false)],
    );

    assert_eq!(live_provider_links(&setup), [(3, "p-2".to_owned())]);
    assert_eq!(setup.counted(), (3, 1360));
    assert_eq!(categories(&setup.path)[&3], (Some(bus), Some(batch), None));
}

/// The bank corrects one of two purchases whose links the exclusion moved. The undo gives the other one's link back.
#[test]
fn the_undo_of_an_exclusion_gives_back_the_links_of_the_purchases_the_bank_left_unchanged() {
    let setup = setup();
    let bank = setup.bank();
    let first = setup
        .import(
            bank.account,
            Format::Csv,
            [450, 450, 700, 700]
                .map(|amount| row(None, amount, "2026-12-01", "BUS"))
                .into(),
        )
        .unwrap()
        .import;
    setup
        .import(
            bank.account,
            Format::Csv,
            [450, 700]
                .map(|amount| row(None, amount, "2026-12-01", "BUS"))
                .into(),
        )
        .unwrap();
    setup.sync(
        &bank,
        [("p-1", 450), ("p-2", 450), ("q-1", 700), ("q-2", 700)]
            .map(|(id, amount)| provider(id, amount, "2026-12-01", "BUS", false))
            .into(),
    );
    setup.provider_update(&bank, vec![], &["p-1", "q-1"]);
    let before = [(2, "p-2".to_owned()), (4, "q-2".to_owned())];
    assert_eq!(live_provider_links(&setup), before);
    let exclusion = accepted_exclusion(&setup, first);
    let moved = [(1, "p-2".to_owned()), (3, "q-2".to_owned())];
    assert_eq!(live_provider_links(&setup), moved);
    setup.provider_changes(
        &bank,
        vec![],
        vec![provider("q-2", 750, "2026-12-01", "BUS", false)],
        &[],
    );

    setup.undo_exclusion(exclusion).unwrap();

    let links = live_provider_links(&setup);
    assert!(links.contains(&before[0]), "{links:?}");
    assert!(!links.contains(&before[1]), "{links:?}");
    assert_eq!(
        setup.counted(),
        (5, 3050),
        "the file reports two purchases of 4.50 and two of 7.00, the provider one of 7.50"
    );
}

/// The bank corrects the amount of the purchase whose link the exclusion moved. The undo must not report the old amount again.
#[test]
fn the_undo_of_an_exclusion_keeps_a_correction_the_bank_sent_since() {
    let setup = setup();
    let bank = setup.bank();
    let first = a_second_file_and_a_provider_each_report_one_of_two(&setup, &bank);
    let exclusion = accepted_exclusion(&setup, first);
    setup.provider_changes(
        &bank,
        vec![],
        vec![provider("p-2", 500, "2026-12-01", "BUS", false)],
        &[],
    );
    assert_eq!(setup.counted(), (2, 950));

    setup.undo_exclusion(exclusion).unwrap();

    assert_eq!(
        setup.counted(),
        (3, 1400),
        "the first file reports two purchases of 4.50 and the provider one of 5.00"
    );
    let links = live_provider_links(&setup);
    assert_eq!(links.len(), 1, "{links:?}");
    assert!(links[0].0 > 2, "{links:?}");
}

/// The bank reports another equal purchase after the exclusion, and it takes the copy whose link the exclusion moved away. The undo must not give that copy two links of one feed: the bank reports two purchases.
#[test]
fn the_undo_of_an_exclusion_leaves_a_copy_the_bank_reports_again_since() {
    let setup = setup();
    let bank = setup.bank();
    let first = a_second_file_and_a_provider_each_report_one_of_two(&setup, &bank);
    let exclusion = accepted_exclusion(&setup, first);
    setup.sync(
        &bank,
        vec![provider("p-3", 450, "2026-12-01", "BUS", false)],
    );
    let links = [(1, "p-2".to_owned()), (2, "p-3".to_owned())];
    assert_eq!(live_provider_links(&setup), links);
    assert_eq!(setup.counted(), (2, 900));

    setup.undo_exclusion(exclusion).unwrap();

    assert_eq!(live_provider_links(&setup), links);
    assert_eq!(setup.counted(), (2, 900));
}

/// Purchases of 4.50 on 2026-12-01 under `ids`, as the feed `account` reports them.
fn equal_purchases(account: &str, ids: &[&str]) -> Vec<crate::plaid::Transaction> {
    ids.iter()
        .map(|id| crate::plaid::Transaction {
            account_id: account.to_owned(),
            ..provider(id, 450, "2026-12-01", "BUS", false)
        })
        .collect()
}

/// A file of `rows` purchases of 4.50 on 2026-12-01 in the bank's account.
fn equal_rows(setup: &Setup, bank: &Bank, rows: usize) -> ImportId {
    setup
        .import(
            bank.account,
            Format::Csv,
            (0..rows)
                .map(|_| row(None, 450, "2026-12-01", "BUS"))
                .collect(),
        )
        .unwrap()
        .import
}

/// The live links in the order of their transactions, then of their identifiers.
fn sorted_live_links(setup: &Setup) -> Vec<(i64, String)> {
    let mut links = live_provider_links(setup);
    links.sort();
    links
}

/// `links` as [`sorted_live_links`] returns them.
fn named(links: &[(i64, &str)]) -> Vec<(i64, String)> {
    links
        .iter()
        .map(|(transaction, identifier)| (*transaction, (*identifier).to_owned()))
        .collect()
}

/// The exclusion moves the link of `q-3` to the second copy, and then every link of the second copy to the first. The undo gives each link back to the copy that held it before the exclusion, not to the one it passed.
#[test]
fn the_undo_of_an_exclusion_gives_back_a_link_the_exclusion_moved_twice() {
    let setup = setup();
    let bank = setup.bank();
    let first = equal_rows(&setup, &bank, 3);
    equal_rows(&setup, &bank, 1);
    setup.sync(&bank, equal_purchases("acct-1", &["p-1", "p-2"]));
    setup.start_feed(&bank, "acct-2");
    setup.sync(&bank, equal_purchases("acct-2", &["q-1", "q-2", "q-3"]));
    setup.start_feed(&bank, "acct-3");
    setup.sync(&bank, equal_purchases("acct-3", &["r-1", "r-2"]));
    setup.provider_update(&bank, vec![], &["q-2"]);
    setup.provider_update(&bank, vec![], &["r-1"]);
    let links = named(&[(2, "p-2"), (2, "r-2"), (3, "q-3")]);
    assert_eq!(sorted_live_links(&setup), links);
    let before = counted_state(&setup.path);

    let exclusion = accepted_exclusion(&setup, first);

    assert_eq!(setup.counted(), (1, 450), "every source reports one");
    assert_eq!(
        sorted_live_links(&setup),
        named(&[(1, "p-2"), (1, "q-3"), (1, "r-2")])
    );
    setup.undo_exclusion(exclusion).unwrap();
    assert_eq!(sorted_live_links(&setup), links);
    assert_eq!(counted_state(&setup.path), before);
}

/// Files of three, two and one equal purchases, and three feeds that followed one another: the first copy holds only file rows, the second `p-2` and `r-2`, the third `q-3`. Only the last feed, `acct-3`, still reports.
fn three_files_and_three_feeds(setup: &Setup, bank: &Bank) -> [ImportId; 3] {
    let files = [3, 2, 1].map(|rows| equal_rows(setup, bank, rows));
    setup.sync(bank, equal_purchases("acct-1", &["p-1", "p-2"]));
    setup.start_feed(bank, "acct-2");
    setup.sync(bank, equal_purchases("acct-2", &["q-1", "q-2", "q-3"]));
    setup.start_feed(bank, "acct-3");
    setup.sync(bank, equal_purchases("acct-3", &["r-1", "r-2"]));
    setup.provider_update(bank, vec![], &["q-2"]);
    setup.provider_update(bank, vec![], &["r-1"]);
    assert_eq!(
        sorted_live_links(setup),
        named(&[(2, "p-2"), (2, "r-2"), (3, "q-3")])
    );
    files
}

/// The first exclusion moves the link of `q-3` to the second copy, and the second exclusion moves every link of the second copy to the first. Undone in either order, they give back the state before both, so the bank's removal of `r-2` later takes only the second purchase along, and the third stays counted without the files.
#[test]
fn the_undo_of_two_exclusions_in_either_order_gives_back_a_link_that_both_moved() {
    for newest_first in [true, false] {
        let setup = setup();
        let bank = setup.bank();
        let files = three_files_and_three_feeds(&setup, &bank);
        let links = sorted_live_links(&setup);
        let before = counted_state(&setup.path);
        let first = accepted_exclusion(&setup, files[0]);
        assert_eq!(
            sorted_live_links(&setup),
            named(&[(2, "p-2"), (2, "q-3"), (2, "r-2")])
        );
        assert_eq!(setup.counted(), (2, 900));
        let second = accepted_exclusion(&setup, files[1]);
        assert_eq!(
            sorted_live_links(&setup),
            named(&[(1, "p-2"), (1, "q-3"), (1, "r-2")])
        );
        assert_eq!(setup.counted(), (1, 450));

        // Undone first, the second exclusion leaves the file of two rows as the largest live source; the first one, the file of three.
        let (undone, between, counted) = if newest_first {
            (
                [second, first],
                [(2, "p-2"), (2, "q-3"), (2, "r-2")],
                (2, 900),
            )
        } else {
            (
                [first, second],
                [(1, "p-2"), (1, "r-2"), (3, "q-3")],
                (3, 1350),
            )
        };
        setup.undo_exclusion(undone[0]).unwrap();
        assert_eq!(sorted_live_links(&setup), named(&between));
        assert_eq!(setup.counted(), counted);
        setup.undo_exclusion(undone[1]).unwrap();
        assert_eq!(sorted_live_links(&setup), links);
        assert_eq!(counted_state(&setup.path), before);

        setup.provider_update(&bank, vec![], &["r-2"]);
        assert_eq!(sorted_live_links(&setup), named(&[(3, "q-3")]));
        for file in files {
            accepted_exclusion(&setup, file);
        }
        assert_eq!(setup.counted(), (1, 450), "`q-3` is still reported");
    }
}

/// What the bank does to `r-2` between two steps of the owner.
#[derive(Clone, Copy, Debug)]
enum BankStep {
    Nothing,
    /// Corrects its amount to 5.00.
    Corrects,
    Withdraws,
}

impl BankStep {
    fn run(self, setup: &Setup, bank: &Bank) {
        match self {
            Self::Nothing => {}
            Self::Corrects => {
                let corrected = crate::plaid::Transaction {
                    account_id: "acct-3".to_owned(),
                    ..provider("r-2", 500, "2026-12-01", "BUS", false)
                };
                setup.provider_changes(bank, vec![], vec![corrected], &[]);
            }
            Self::Withdraws => {
                setup.provider_update(bank, vec![], &["r-2"]);
            }
        }
    }
}

/// The bank changes the description of `r-2` between the two exclusions, after them, or between their undos. The links that were on that copy stay where the bank described it, and both orders of the undos end alike unless the first undo already moved a link away.
#[test]
fn the_undo_of_two_exclusions_leaves_the_links_of_a_copy_the_bank_described_anew() {
    let on_first = &[(1, "p-2"), (1, "q-3"), (1, "r-2")][..];
    let on_second = &[(2, "p-2"), (2, "q-3"), (2, "r-2")][..];
    let apart = &[(1, "p-2"), (1, "r-2"), (3, "q-3")][..];
    for (described, newest_first, links) in [
        (1, true, on_second),
        (1, false, on_second),
        (2, true, on_first),
        (2, false, on_first),
        (3, true, on_second),
        (3, false, apart),
    ] {
        let case = format!("described after step {described}, newest first: {newest_first}");
        let setup = setup();
        let bank = setup.bank();
        let files = three_files_and_three_feeds(&setup, &bank);
        let describe = |step| {
            if step == described {
                describe_anew(&setup, &bank, "r-2");
            }
        };
        let first = accepted_exclusion(&setup, files[0]);
        describe(1);
        let second = accepted_exclusion(&setup, files[1]);
        describe(2);
        assert_eq!(setup.counted(), (1, 450), "{case}");
        let (undone, between) = if newest_first {
            ([second, first], (2, 900))
        } else {
            ([first, second], (3, 1350))
        };
        setup.undo_exclusion(undone[0]).unwrap();
        assert_eq!(setup.counted(), between, "{case}");
        describe(3);
        setup.undo_exclusion(undone[1]).unwrap();
        assert_eq!(sorted_live_links(&setup), named(links), "{case}");
        assert_eq!(setup.counted(), (3, 1350), "{case}");
    }
}

/// The exclusion moves the link of `q-3` from the third copy to the second. The bank then reports another purchase on the third copy and changes its description, so the undo leaves `q-3` where it is.
#[test]
fn the_undo_of_an_exclusion_moves_no_link_back_to_a_copy_the_bank_described_anew() {
    let setup = setup();
    let bank = setup.bank();
    let files = three_files_and_three_feeds(&setup, &bank);
    let exclusion = accepted_exclusion(&setup, files[0]);
    setup.sync(&bank, equal_purchases("acct-3", &["r-3", "r-4"]));
    let links = named(&[(1, "r-3"), (2, "p-2"), (2, "q-3"), (2, "r-2"), (3, "r-4")]);
    assert_eq!(sorted_live_links(&setup), links);
    describe_anew(&setup, &bank, "r-4");

    setup.undo_exclusion(exclusion).unwrap();

    assert_eq!(sorted_live_links(&setup), links);
    assert_eq!(setup.counted(), (3, 1350));
}

/// The bank changes the description of the purchase `acct-3` reports under `identifier`.
fn describe_anew(setup: &Setup, bank: &Bank, identifier: &str) {
    let described = crate::plaid::Transaction {
        account_id: "acct-3".to_owned(),
        ..provider(identifier, 450, "2026-12-01", "BUS LINE 2", false)
    };
    setup.provider_changes(bank, vec![], vec![described], &[]);
}

/// Two feeds that followed one another report one purchase, and the bank corrects it to the amount of two purchases of the file. Both reports go to the same copy, so when the bank withdraws the purchase, neither is left to count it without the file.
#[test]
fn a_corrected_purchase_takes_its_earlier_report_to_the_same_one_of_two_equal_copies() {
    let setup = setup();
    let bank = setup.bank();
    let file = setup
        .import(
            bank.account,
            Format::Csv,
            [450, 500, 500]
                .map(|amount| row(None, amount, "2026-12-01", "BUS"))
                .into(),
        )
        .unwrap()
        .import;
    setup.sync(&bank, equal_purchases("acct-1", &["p-1"]));
    setup.start_feed(&bank, "acct-2");
    setup.sync(&bank, equal_purchases("acct-2", &["q-1"]));
    assert_eq!(sorted_live_links(&setup), named(&[(1, "p-1"), (1, "q-1")]));
    let corrected = crate::plaid::Transaction {
        account_id: "acct-2".to_owned(),
        ..provider("q-1", 500, "2026-12-01", "BUS", false)
    };
    setup.provider_changes(&bank, vec![], vec![corrected], &[]);
    assert_eq!(sorted_live_links(&setup), named(&[(2, "p-1"), (2, "q-1")]));
    assert_eq!(setup.counted(), (3, 1450));

    setup.provider_update(&bank, vec![], &["q-1"]);
    accepted_exclusion(&setup, file);

    assert_eq!(sorted_live_links(&setup), named(&[]));
    assert_eq!(setup.counted(), (0, 0));
}

/// The bank corrects or withdraws `r-2` between the two exclusions, between their undos, or both. A link the bank ended or made since stays, in either order of the undos: those of a corrected purchase stay on the corrected one, and those of a withdrawn purchase stay ended. A link the bank left alone moves back: undone first, the first exclusion gives `q-3` back to the third copy before the bank's step, which then no longer reaches it.
///
/// The counts are those after the bank's first step, the second exclusion, the first undo, the bank's second step, and the second undo. While the first exclusion stands, the files report two purchases at 4.50, or one when the second stands too, and three when the first is undone; the corrected purchase counts at 5.00 beside them.
#[test]
fn the_undo_of_two_exclusions_in_either_order_leaves_what_the_bank_changed_in_between() {
    use BankStep::{Corrects, Nothing, Withdraws};
    let corrected = &[(4, "p-2"), (4, "q-3"), (4, "r-2")][..];
    let third = &[(3, "q-3")][..];
    let apart = &[(3, "q-3"), (4, "p-2"), (4, "r-2")][..];
    let none = &[][..];
    let (one, two, three) = ((1, 450), (2, 900), (3, 1350));
    // One, two or three purchases at 4.50 beside the corrected one at 5.00.
    let (one_more, two_more, three_more) = ((2, 950), (3, 1400), (4, 1850));
    for (steps, newest_first, counted, links) in [
        (
            [Corrects, Nothing],
            true,
            [two_more, one_more, two_more, two_more, three_more],
            corrected,
        ),
        (
            [Corrects, Nothing],
            false,
            [two_more, one_more, three_more, three_more, three_more],
            corrected,
        ),
        (
            [Withdraws, Nothing],
            true,
            [two, one, two, two, three],
            none,
        ),
        (
            [Withdraws, Nothing],
            false,
            [two, one, three, three, three],
            none,
        ),
        (
            [Nothing, Corrects],
            true,
            [two, one, two, two_more, three_more],
            corrected,
        ),
        (
            [Nothing, Corrects],
            false,
            [two, one, three, three_more, three_more],
            apart,
        ),
        (
            [Nothing, Withdraws],
            true,
            [two, one, two, two, three],
            none,
        ),
        (
            [Nothing, Withdraws],
            false,
            [two, one, three, three, three],
            third,
        ),
        (
            [Corrects, Withdraws],
            true,
            [two_more, one_more, two_more, two, three],
            none,
        ),
        (
            [Corrects, Withdraws],
            false,
            [two_more, one_more, three_more, three, three],
            none,
        ),
    ] {
        let setup = setup();
        let bank = setup.bank();
        let files = three_files_and_three_feeds(&setup, &bank);
        let first = accepted_exclusion(&setup, files[0]);
        steps[0].run(&setup, &bank);
        let mut seen = vec![setup.counted()];
        let second = accepted_exclusion(&setup, files[1]);
        seen.push(setup.counted());
        let undone = if newest_first {
            [second, first]
        } else {
            [first, second]
        };
        setup.undo_exclusion(undone[0]).unwrap();
        seen.push(setup.counted());
        steps[1].run(&setup, &bank);
        seen.push(setup.counted());
        setup.undo_exclusion(undone[1]).unwrap();
        seen.push(setup.counted());
        assert_eq!(seen, counted, "{steps:?}, newest first: {newest_first}");
        assert_eq!(
            sorted_live_links(&setup),
            named(links),
            "{steps:?}, newest first: {newest_first}"
        );
    }
}

/// The links, the category of each copy, and the count and the total, as the tests of two exclusions beside one feed list them after each step.
type EachCopy = (Vec<(i64, String)>, Vec<Option<i64>>, (i64, i64));

/// [`EachCopy`] of a database whose only transactions are copies of one purchase.
fn each_copy(setup: &Setup) -> EachCopy {
    let categories = transactions(&setup.path)
        .iter()
        .map(|copy| copy.category)
        .collect();
    (sorted_live_links(setup), categories, setup.counted())
}

/// A file reports two purchases of 4.50 and a second file one of them. The bank reports both, then withdraws the one on the first copy. The copy that is left at the bank gets category 1 from an agent. Returns the files, the agent's key and its batch.
fn two_files_and_a_feed_left_on_the_second_copy(
    setup: &Setup,
    bank: &Bank,
) -> (
    [ImportId; 2],
    crate::storage::KeyId,
    crate::storage::BatchId,
) {
    let two = equal_rows(setup, bank, 2);
    let one = equal_rows(setup, bank, 1);
    setup.sync(bank, equal_purchases("acct-1", &["p-1", "p-2"]));
    setup.provider_update(bank, vec![], &["p-1"]);
    let key = agent_key(&setup.path);
    let classified = agent_classify(setup, key, TransactionId(2), 1);
    assert_eq!(
        each_copy(setup),
        (named(&[(2, "p-2")]), vec![None, Some(1)], (2, 900))
    );
    ([two, one], key, classified)
}

/// Neither exclusion moves the link of `p-2`, but the undo of the older one does while the newer one stands: the second file reports one purchase, on the first copy, and the bank reports one, so they settle there and the category goes along. The undo of the newer one gives both back, and the agent's undo of its category then leaves no copy with one.
#[test]
fn the_undo_of_two_exclusions_in_either_order_gives_back_what_the_other_undo_moved() {
    let first = (named(&[(2, "p-2")]), vec![None, Some(1)], (2, 900));
    let alone = (named(&[(2, "p-2")]), vec![None, Some(1)], (1, 450));
    let settled = (named(&[(1, "p-2")]), vec![Some(1), Some(1)], (1, 450));
    for (newest_first, between) in [(true, &first), (false, &settled)] {
        let setup = setup();
        let bank = setup.bank();
        let ([two, one], key, classified) =
            two_files_and_a_feed_left_on_the_second_copy(&setup, &bank);
        let older = accepted_exclusion(&setup, one);
        assert_eq!(each_copy(&setup), first);
        let newer = accepted_exclusion(&setup, two);
        assert_eq!(each_copy(&setup), alone);
        let undone = if newest_first {
            [newer, older]
        } else {
            [older, newer]
        };
        setup.undo_exclusion(undone[0]).unwrap();
        assert_eq!(each_copy(&setup), *between, "newest first: {newest_first}");
        setup.undo_exclusion(undone[1]).unwrap();
        assert_eq!(each_copy(&setup), first, "newest first: {newest_first}");
        agent_undo(&setup, key, classified);
        assert_eq!(
            each_copy(&setup),
            (named(&[(2, "p-2")]), vec![None, None], (2, 900)),
            "newest first: {newest_first}"
        );
    }
}

/// A category set by hand on the copy that the undo of the older exclusion carried one to is the owner's, also when it is the same category again: the undo of the newer one leaves it and names its transaction.
#[test]
fn the_undo_of_a_second_exclusion_leaves_a_category_set_by_hand_since_the_first_undo() {
    for by_hand in [&[2][..], &[2, 1]] {
        let setup = setup();
        let bank = setup.bank();
        let ([two, one], key, _) = two_files_and_a_feed_left_on_the_second_copy(&setup, &bank);
        let older = accepted_exclusion(&setup, one);
        let newer = accepted_exclusion(&setup, two);
        setup.undo_exclusion(older).unwrap();
        let set = set_by_hand(&setup, key, TransactionId(1), 1, by_hand);
        assert_eq!(
            each_copy(&setup),
            (named(&[(1, "p-2")]), vec![set, Some(1)], (1, 450))
        );

        let (_, left) = setup.undo_exclusion_leaving(newer).unwrap();

        assert_eq!(left, [1], "set by hand: {by_hand:?}");
        assert_eq!(
            each_copy(&setup),
            (named(&[(2, "p-2")]), vec![set, Some(1)], (2, 900)),
            "set by hand: {by_hand:?}"
        );
    }
}

/// The classification is undone between the undos of the two exclusions, which clears the category on both copies. The undo of the newer exclusion brings none back, and names the copy whose category changed since.
#[test]
fn the_undo_of_a_second_exclusion_leaves_a_category_cleared_since_the_first_undo() {
    let setup = setup();
    let bank = setup.bank();
    let ([two, one], key, classified) = two_files_and_a_feed_left_on_the_second_copy(&setup, &bank);
    let older = accepted_exclusion(&setup, one);
    let newer = accepted_exclusion(&setup, two);
    setup.undo_exclusion(older).unwrap();
    agent_undo(&setup, key, classified);
    assert_eq!(
        each_copy(&setup),
        (named(&[(1, "p-2")]), vec![None, None], (1, 450))
    );

    let (_, left) = setup.undo_exclusion_leaving(newer).unwrap();

    assert_eq!(left, [1]);
    assert_eq!(
        each_copy(&setup),
        (named(&[(2, "p-2")]), vec![None, None], (2, 900))
    );
}

/// With both files excluded, one purchase counts, on the third copy. The undo brings back the file that reports two: the category goes with the bank's link to the first copy, and the second copy, another purchase that never had a category, counts with none. The undo of the other exclusion gives back the state before both.
#[test]
fn the_undo_that_counts_one_purchase_as_two_carries_its_category_to_one_of_them() {
    let setup = setup();
    let bank = setup.bank();
    let three = equal_rows(&setup, &bank, 3);
    let two = equal_rows(&setup, &bank, 2);
    setup.sync(&bank, equal_purchases("acct-1", &["p-1", "p-2", "p-3"]));
    setup.provider_update(&bank, vec![], &["p-1"]);
    setup.provider_update(&bank, vec![], &["p-2"]);
    agent_classify(&setup, agent_key(&setup.path), TransactionId(3), 1);
    let on_the_third = |counted| (named(&[(3, "p-3")]), vec![None, None, Some(1)], counted);
    assert_eq!(each_copy(&setup), on_the_third((3, 1350)));
    let of_two = accepted_exclusion(&setup, two);
    assert_eq!(each_copy(&setup), on_the_third((3, 1350)));
    let of_three = accepted_exclusion(&setup, three);
    assert_eq!(each_copy(&setup), on_the_third((1, 450)));

    setup.undo_exclusion(of_two).unwrap();
    assert_eq!(
        each_copy(&setup),
        (named(&[(1, "p-3")]), vec![Some(1), None, Some(1)], (2, 900))
    );

    setup.undo_exclusion(of_three).unwrap();
    assert_eq!(each_copy(&setup), on_the_third((3, 1350)));
}

/// With both files excluded, the bank's link is on the first copy, and the bank sends another equal purchase, which takes the third copy the link left. The undo of the older exclusion moves that new link to the second copy. Both links were on the third copy, so the undo of the newer exclusion leaves each where it is: the file and the bank count three purchases.
#[test]
fn the_undo_of_an_exclusion_leaves_two_links_that_were_on_one_copy() {
    let setup = setup();
    let bank = setup.bank();
    let three = equal_rows(&setup, &bank, 3);
    let two = equal_rows(&setup, &bank, 2);
    equal_rows(&setup, &bank, 1);
    setup.sync(&bank, equal_purchases("acct-1", &["p-1", "p-2", "p-3"]));
    setup.provider_update(&bank, vec![], &["p-1", "p-2"]);
    agent_classify(&setup, agent_key(&setup.path), TransactionId(3), 1);
    let links = |links: &[(i64, &str)], counted| {
        let (held, _, now) = each_copy(&setup);
        assert_eq!((held, now), (named(links), counted));
    };
    links(&[(3, "p-3")], (3, 1350));
    let of_two = accepted_exclusion(&setup, two);
    links(&[(3, "p-3")], (3, 1350));
    let of_three = accepted_exclusion(&setup, three);
    links(&[(1, "p-3")], (1, 450));
    setup.sync(&bank, equal_purchases("acct-1", &["p-4"]));
    links(&[(1, "p-3"), (3, "p-4")], (2, 900));
    setup.undo_exclusion(of_two).unwrap();
    links(&[(1, "p-3"), (2, "p-4")], (2, 900));

    let (_, left) = setup.undo_exclusion_leaving(of_three).unwrap();

    assert_eq!(left, Vec::<i64>::new());
    links(&[(1, "p-3"), (2, "p-4")], (3, 1350));
}

/// The steps of [`the_undo_of_an_exclusion_leaves_two_links_that_were_on_one_copy`] with the exclusions and their undos in both orders, one or two new purchases, equal or not, before the first undo or the second, any copy classified, and then both exclusions and both undos once more.
#[test]
fn a_purchase_sent_between_exclusions_and_their_undos_is_counted_once_in_every_order() {
    let new = [vec![0], vec![0, 0], vec![0, 1]];
    for (chosen, excluded, undone) in (0..3)
        .flat_map(|chosen| [(chosen, 0), (chosen, 1)])
        .flat_map(|(chosen, excluded)| [(chosen, excluded, 0), (chosen, excluded, 1)])
    {
        for (sent, early) in new.iter().flat_map(|sent| [(sent, true), (sent, false)]) {
            let sync = Step::Sync(sent.iter().map(|&amount| (amount, 1, false)).collect());
            let mut steps = vec![
                Step::Import(vec![(0, 1); 3]),
                Step::Import(vec![(0, 1); 2]),
                Step::Import(vec![(0, 1)]),
                Step::Sync(vec![(0, 1, false); 3]),
                Step::Remove(0),
                Step::Remove(1),
                Step::Classify(chosen, false),
                Step::Exclude(excluded),
                Step::Exclude(1 - excluded),
                Step::Include(undone),
                Step::Include(0),
                Step::Exclude(1 - excluded),
                Step::Exclude(excluded),
                Step::Include(undone),
                Step::Include(0),
            ];
            steps.insert(if early { 9 } else { 10 }, sync);
            every_order(steps).unwrap_or_else(|error| {
                panic!("copy {chosen}, first excluded {excluded}, first undone {undone}, sent {sent:?} early {early}: {error}")
            });
        }
    }
}

/// An exclusion carries the category to the first copy and its undo takes it back, while an older exclusion stands. Then the bank withdraws its last purchase, and the same file is excluded again, which carries nothing. The undo of the older exclusion counts the second copy again: its category was given back long before, so nothing changes on the copies and no transaction is named.
#[test]
fn the_undo_of_an_older_exclusion_does_not_name_a_category_that_was_taken_back() {
    let setup = setup();
    let bank = setup.bank();
    let ([two, _], _, _) = two_files_and_a_feed_left_on_the_second_copy(&setup, &bank);
    let also_two = equal_rows(&setup, &bank, 2);
    let state = |links: &[(i64, &str)], first, counted| {
        assert_eq!(
            each_copy(&setup),
            (named(links), vec![first, Some(1)], counted)
        );
    };
    state(&[(2, "p-2")], None, (2, 900));
    let older = accepted_exclusion(&setup, also_two);
    state(&[(2, "p-2")], None, (2, 900));
    let carrying = accepted_exclusion(&setup, two);
    state(&[(1, "p-2")], Some(1), (1, 450));
    setup.undo_exclusion(carrying).unwrap();
    state(&[(2, "p-2")], None, (2, 900));
    setup.provider_update(&bank, vec![], &["p-2"]);
    state(&[], None, (2, 900));
    accepted_exclusion(&setup, two);
    state(&[], None, (1, 450));

    let (_, left) = setup.undo_exclusion_leaving(older).unwrap();

    assert_eq!(left, Vec::<i64>::new(), "no category was carried any more");
    state(&[], None, (2, 900));
}

/// Two purchases count on the third and the fourth copy, each with the same category. The undo brings back the file that reports two, on the first two copies: each takes the category of one that no longer counts, so neither purchase loses its own. The undo of the other exclusion gives back the state before both.
#[test]
fn the_undo_that_moves_two_purchases_carries_the_category_of_each() {
    let setup = setup();
    let bank = setup.bank();
    let four = equal_rows(&setup, &bank, 4);
    let two = equal_rows(&setup, &bank, 2);
    setup.sync(
        &bank,
        equal_purchases("acct-1", &["p-1", "p-2", "p-3", "p-4"]),
    );
    setup.provider_update(&bank, vec![], &["p-1"]);
    setup.provider_update(&bank, vec![], &["p-2"]);
    let key = agent_key(&setup.path);
    agent_classify(&setup, key, TransactionId(3), 1);
    agent_classify(&setup, key, TransactionId(4), 1);
    let on_the_last_two = |counted| {
        (
            named(&[(3, "p-3"), (4, "p-4")]),
            vec![None, None, Some(1), Some(1)],
            counted,
        )
    };
    assert_eq!(each_copy(&setup), on_the_last_two((4, 1800)));
    let of_two = accepted_exclusion(&setup, two);
    assert_eq!(each_copy(&setup), on_the_last_two((4, 1800)));
    let of_four = accepted_exclusion(&setup, four);
    assert_eq!(each_copy(&setup), on_the_last_two((2, 900)));

    setup.undo_exclusion(of_two).unwrap();
    assert_eq!(
        each_copy(&setup),
        (named(&[(1, "p-4"), (2, "p-3")]), vec![Some(1); 4], (2, 900))
    );

    setup.undo_exclusion(of_four).unwrap();
    assert_eq!(each_copy(&setup), on_the_last_two((4, 1800)));
}

/// Two feeds each report another copy of the file's two purchases, and the copies hold different categories. Without the file one purchase counts, with the category of the copy that stays. The other copy keeps its own category outside the totals, and the undo counts it again.
#[test]
fn an_exclusion_that_counts_two_categories_as_one_purchase_drops_neither() {
    let setup = setup();
    let bank = setup.bank();
    setup.sync(&bank, equal_purchases("acct-1", &["p-1", "p-2"]));
    let import = two_file_purchases_at_450(&setup, &bank);
    setup.start_feed(&bank, "acct-2");
    setup.sync(&bank, equal_purchases("acct-2", &["n-1"]));
    setup.provider_update(&bank, vec![], &["p-1"]);
    let key = agent_key(&setup.path);
    agent_classify(&setup, key, TransactionId(1), 1);
    agent_classify(&setup, key, TransactionId(2), 2);
    let both = vec![Some(1), Some(2)];
    let before = (named(&[(1, "n-1"), (2, "p-2")]), both.clone(), (2, 900));
    assert_eq!(each_copy(&setup), before);

    let exclusion = accepted_exclusion(&setup, import);
    assert_eq!(
        each_copy(&setup),
        (named(&[(1, "n-1"), (1, "p-2")]), both, (1, 450))
    );

    setup.undo_exclusion(exclusion).unwrap();
    assert_eq!(each_copy(&setup), before);
}

/// The first undo leaves the category an agent changed on the copy the exclusion carried it to, and names that copy. The second exclusion carried nothing there, so its undo changes nothing on the copies and names none: an owner is told once of each purchase that is left.
#[test]
fn the_undo_of_a_second_exclusion_does_not_name_again_a_category_the_first_undo_left() {
    let setup = setup();
    let bank = setup.bank();
    let ([two, one], key, _) = two_files_and_a_feed_left_on_the_second_copy(&setup, &bank);
    let on_the_first_copy = |first| (named(&[(1, "p-2")]), vec![first, Some(1)], (1, 450));
    let older = accepted_exclusion(&setup, two);
    assert_eq!(each_copy(&setup), on_the_first_copy(Some(1)));
    let newer = accepted_exclusion(&setup, one);
    assert_eq!(each_copy(&setup), on_the_first_copy(Some(1)));
    set_by_hand(&setup, key, TransactionId(1), 1, &[2]);
    assert_eq!(each_copy(&setup), on_the_first_copy(Some(2)));

    for (exclusion, named_then) in [(older, &[1][..]), (newer, &[])] {
        let (_, left) = setup.undo_exclusion_leaving(exclusion).unwrap();
        assert_eq!(left, named_then);
        assert_eq!(
            each_copy(&setup),
            (named(&[(2, "p-2")]), vec![Some(2), Some(1)], (2, 900))
        );
    }
}

/// A new file makes the second copy count again before the exclusion is undone. The exclusion itself carried the category to the first copy, so its undo still names that copy, whose category an agent changed since.
#[test]
fn the_undo_of_an_exclusion_names_its_changed_category_when_a_new_file_counts_the_other_copy() {
    let setup = setup();
    let bank = setup.bank();
    let ([two, _], key, _) = two_files_and_a_feed_left_on_the_second_copy(&setup, &bank);
    let exclusion = accepted_exclusion(&setup, two);
    set_by_hand(&setup, key, TransactionId(1), 1, &[2]);
    equal_rows(&setup, &bank, 2);
    assert_eq!(setup.counted(), (2, 900));

    let (_, left) = setup.undo_exclusion_leaving(exclusion).unwrap();

    assert_eq!(left, [1]);
    assert_eq!(
        each_copy(&setup),
        (named(&[(2, "p-2")]), vec![Some(2), Some(1)], (2, 900))
    );
}

/// Three exclusions overlap in a row: the first is undone while the second stands, and the second while the third stands. The first undo gives the link and its category back, and the later ones find them in place: they move nothing and write no link.
#[test]
fn the_undo_of_exclusions_that_overlap_in_a_row_moves_a_link_back_once() {
    let setup = setup();
    let bank = setup.bank();
    let files = [2, 1, 1].map(|rows| equal_rows(&setup, &bank, rows));
    setup.sync(&bank, equal_purchases("acct-1", &["p-1", "p-2"]));
    setup.provider_update(&bank, vec![], &["p-1"]);
    agent_classify(&setup, agent_key(&setup.path), TransactionId(2), 1);
    let before = (named(&[(2, "p-2")]), vec![None, Some(1)], (2, 900));
    assert_eq!(each_copy(&setup), before);

    let first = accepted_exclusion(&setup, files[0]);
    assert_eq!(
        each_copy(&setup),
        (named(&[(1, "p-2")]), vec![Some(1); 2], (1, 450))
    );
    let second = accepted_exclusion(&setup, files[1]);
    setup.undo_exclusion(first).unwrap();
    assert_eq!(each_copy(&setup), before);
    let links = provider_links(&setup.path);
    let third = accepted_exclusion(&setup, files[2]);
    for exclusion in [second, third] {
        setup.undo_exclusion(exclusion).unwrap();
        assert_eq!(each_copy(&setup), before);
        assert_eq!(provider_links(&setup.path), links);
    }
}

/// The undo of the first exclusion moves the link of a purchase of 4.50, because the exclusion of the file that reports two of them stands. The undo of a third exclusion, of a file that reports only a purchase of 5.00, leaves that link where it is, or 4.50 would count twice.
#[test]
fn the_undo_of_an_exclusion_leaves_a_link_of_another_purchase_that_a_standing_exclusion_moved() {
    let setup = setup();
    let bank = setup.bank();
    let file = |amounts: &[i64]| {
        let rows = amounts
            .iter()
            .map(|amount| row(None, *amount, "2026-12-01", "BUS"))
            .collect();
        setup
            .import(bank.account, Format::Csv, rows)
            .unwrap()
            .import
    };
    let files = [file(&[450, 500]), file(&[450, 450]), file(&[500])];
    setup.sync(&bank, equal_purchases("acct-1", &["p-1", "p-2"]));
    setup.provider_update(&bank, vec![], &["p-1"]);
    let links = live_provider_links(&setup);
    assert_eq!(setup.counted(), (3, 1400));
    let [first, second, third] = files.map(|file| accepted_exclusion(&setup, file));
    assert_eq!(live_provider_links(&setup), links);
    assert_eq!(setup.counted(), (1, 450));

    setup.undo_exclusion(first).unwrap();
    let moved = named(&[(1, "p-2")]);
    assert_eq!(live_provider_links(&setup), moved);
    assert_eq!(setup.counted(), (2, 950));
    setup.undo_exclusion(third).unwrap();
    assert_eq!(live_provider_links(&setup), moved);
    assert_eq!(setup.counted(), (2, 950));

    setup.undo_exclusion(second).unwrap();
    assert_eq!(live_provider_links(&setup), links);
    assert_eq!(setup.counted(), (3, 1400));
}

/// Three files report three, two and one of three equal purchases. Excluding the first moves the bank's last link from the third copy to the second, and excluding the second moves it on to the first; its category goes along both times. The three exclusions are undone in every order. A category set by hand on the copy in the middle, the same one included, stays there and does not hold up the rest. An exclusion undone oldest first gave these back already when only the exclusion itself was read, so this guards what held before.
#[test]
fn the_undo_of_three_exclusions_in_every_order_gives_back_what_moved_from_copy_to_copy() {
    for order in [
        [0, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ] {
        for by_hand in [&[][..], &[2], &[2, 1]] {
            let case = format!("order {order:?}, set by hand {by_hand:?}");
            let setup = setup();
            let bank = setup.bank();
            let files = [3, 2, 1].map(|rows| equal_rows(&setup, &bank, rows));
            setup.sync(&bank, equal_purchases("acct-1", &["p-1", "p-2", "p-3"]));
            setup.provider_update(&bank, vec![], &["p-2"]);
            let key = agent_key(&setup.path);
            agent_classify(&setup, key, TransactionId(3), 1);
            let first = accepted_exclusion(&setup, files[0]);
            assert_eq!(
                each_copy(&setup),
                (
                    named(&[(1, "p-1"), (2, "p-3")]),
                    vec![None, Some(1), Some(1)],
                    (2, 900)
                ),
                "{case}"
            );
            setup.provider_update(&bank, vec![], &["p-1"]);
            let second = accepted_exclusion(&setup, files[1]);
            assert_eq!(
                each_copy(&setup),
                (named(&[(1, "p-3")]), vec![Some(1); 3], (1, 450)),
                "{case}"
            );
            let exclusions = [first, second, accepted_exclusion(&setup, files[2])];
            let middle = set_by_hand(&setup, key, TransactionId(2), 1, by_hand);

            let mut left = std::collections::BTreeSet::new();
            let mut counted = 1;
            for file in order {
                left.extend(setup.undo_exclusion_leaving(exclusions[file]).unwrap().1);
                counted = counted.max([3, 2, 1][file]);
                assert_eq!(setup.counted(), (counted, counted * 450), "{case}");
            }

            let middle = middle.filter(|_| !by_hand.is_empty());
            assert_eq!(
                each_copy(&setup),
                (named(&[(3, "p-3")]), vec![None, middle, Some(1)], (3, 1350)),
                "{case}"
            );
            assert_eq!(
                Vec::from_iter(left),
                middle.map_or(vec![], |_| vec![2]),
                "{case}"
            );
        }
    }
}

/// The bank corrects the description of the purchase on the copy that the undo of the older exclusion moved its link to. The corrected facts are on that copy, so the undo of the newer one leaves the link there.
#[test]
fn the_undo_of_a_second_exclusion_leaves_a_link_the_bank_corrected_since_the_first_undo() {
    let setup = setup();
    let bank = setup.bank();
    let ([two, one], ..) = two_files_and_a_feed_left_on_the_second_copy(&setup, &bank);
    let older = accepted_exclusion(&setup, one);
    let newer = accepted_exclusion(&setup, two);
    setup.undo_exclusion(older).unwrap();
    let corrected = provider("p-2", 450, "2026-12-01", "BUS LINE 2", false);
    setup.provider_changes(&bank, vec![], vec![corrected], &[]);
    assert_eq!(setup.counted(), (1, 450));

    setup.undo_exclusion(newer).unwrap();

    assert_eq!(
        each_copy(&setup),
        (named(&[(1, "p-2")]), vec![None, Some(1)], (2, 900))
    );
    assert_eq!(transactions(&setup.path)[0].description, "BUS LINE 2");
}

/// With both files excluded, a new file reports one purchase, on the first copy, and moves the link of `p-2` there with its category. No undo of the exclusions takes back what that import settled.
#[test]
fn the_undo_of_two_exclusions_leaves_a_link_and_a_category_a_new_import_moved_since() {
    for newest_first in [true, false] {
        let setup = setup();
        let bank = setup.bank();
        let ([two, one], ..) = two_files_and_a_feed_left_on_the_second_copy(&setup, &bank);
        let older = accepted_exclusion(&setup, one);
        let newer = accepted_exclusion(&setup, two);
        equal_rows(&setup, &bank, 1);
        let moved = (named(&[(1, "p-2")]), vec![Some(1), Some(1)], (1, 450));
        assert_eq!(each_copy(&setup), moved);
        let (undone, between) = if newest_first {
            ([newer, older], (2, 900))
        } else {
            ([older, newer], (1, 450))
        };

        setup.undo_exclusion(undone[0]).unwrap();
        assert_eq!(setup.counted(), between, "newest first: {newest_first}");
        setup.undo_exclusion(undone[1]).unwrap();

        assert_eq!(
            each_copy(&setup),
            (moved.0, moved.1, (2, 900)),
            "newest first: {newest_first}"
        );
    }
}

/// The exclusion moves the link of `q-2` from the second copy to the first, and that of `q-3`, of the same feed, from the third copy to the second. The feed reports the second copy only because of the exclusion, so the undo gives both links back.
#[test]
fn the_undo_of_an_exclusion_gives_back_a_link_whose_copy_took_another_link_of_the_feed() {
    let setup = setup();
    let bank = setup.bank();
    let first = equal_rows(&setup, &bank, 3);
    equal_rows(&setup, &bank, 2);
    setup.sync(&bank, equal_purchases("acct-1", &["p-1", "p-2", "p-3"]));
    setup.start_feed(&bank, "acct-2");
    setup.sync(&bank, equal_purchases("acct-2", &["q-1", "q-2", "q-3"]));
    setup.start_feed(&bank, "acct-3");
    setup.provider_update(&bank, vec![], &["p-2", "q-1"]);
    let links = named(&[(1, "p-1"), (2, "q-2"), (3, "p-3"), (3, "q-3")]);
    assert_eq!(sorted_live_links(&setup), links);
    let before = counted_state(&setup.path);

    let exclusion = accepted_exclusion(&setup, first);

    assert_eq!(setup.counted(), (2, 900), "every source reports two");
    assert_eq!(
        sorted_live_links(&setup),
        named(&[(1, "p-1"), (1, "q-2"), (2, "p-3"), (2, "q-3")])
    );
    setup.undo_exclusion(exclusion).unwrap();
    assert_eq!(sorted_live_links(&setup), links);
    assert_eq!(counted_state(&setup.path), before);
}

/// Three exclusions, each after a new file that counted all four copies again, move one link of the same feed each: `p-4` from the fourth copy to the first, `p-3` from the third to the fourth, and `p-2` from the second to the third. Then the bank sends `p-5`, which takes the second copy, so `p-2` cannot go back. Its copy is the one `p-3` would go back to, and the copy of `p-3` is the one `p-4` would go back to, so the undos leave all three where they are.
#[test]
fn the_undo_of_an_exclusion_leaves_every_link_whose_copy_a_link_that_stays_needs() {
    let setup = setup();
    let bank = setup.bank();
    let later_feed_reports_one = |feed: &str| {
        let sent = [1, 2, 3, 4].map(|purchase| format!("{feed}-{purchase}"));
        let sent = sent.each_ref().map(String::as_str);
        setup.start_feed(&bank, feed);
        setup.sync(&bank, equal_purchases(feed, &sent));
        setup.start_feed(&bank, "ended");
        setup.provider_update(&bank, vec![], &sent[..3]);
    };
    let first = equal_rows(&setup, &bank, 4);
    setup.sync(
        &bank,
        equal_purchases("acct-1", &["p-1", "p-2", "p-3", "p-4"]),
    );
    setup.start_feed(&bank, "ended");
    setup.provider_update(&bank, vec![], &["p-1"]);
    later_feed_reports_one("r");
    let mut exclusions = vec![accepted_exclusion(&setup, first)];
    assert_eq!(setup.counted(), (3, 1350), "the feed reports three");
    for feeds in [["s", "t"], ["u", "v"]] {
        let file = equal_rows(&setup, &bank, 4);
        for feed in feeds {
            later_feed_reports_one(feed);
        }
        assert_eq!(setup.counted(), (4, 1800), "the new file reports four");
        exclusions.push(accepted_exclusion(&setup, file));
        assert_eq!(setup.counted(), (3, 1350), "the feed reports three");
    }
    setup.start_feed(&bank, "acct-1");
    setup.sync(&bank, equal_purchases("acct-1", &["p-5"]));
    let links = named(&[
        (1, "p-4"),
        (1, "r-4"),
        (2, "p-5"),
        (3, "p-2"),
        (3, "u-4"),
        (3, "v-4"),
        (4, "p-3"),
        (4, "s-4"),
        (4, "t-4"),
    ]);
    assert_eq!(sorted_live_links(&setup), links);

    while let Some(exclusion) = exclusions.pop() {
        setup.undo_exclusion(exclusion).unwrap();
        assert_eq!(sorted_live_links(&setup), links);
        assert_eq!(setup.counted(), (4, 1800), "the feed reports four");
    }
}

/// The bank changes the description or the authorized date of the purchase whose link the exclusion moved. The bank changed that purchase, so its link stays where the exclusion put it.
#[test]
fn the_undo_of_an_exclusion_leaves_the_link_of_a_purchase_with_any_bank_fact_changed_since() {
    let sent = || provider("p-2", 450, "2026-12-01", "BUS", false);
    for changed in [
        crate::plaid::Transaction {
            description: BankText::new("NIGHT BUS".to_owned()),
            ..sent()
        },
        crate::plaid::Transaction {
            authorized_date: Some("2026-11-30".parse().unwrap()),
            ..sent()
        },
    ] {
        let setup = setup();
        let bank = setup.bank();
        let first = a_second_file_and_a_provider_each_report_one_of_two(&setup, &bank);
        let exclusion = accepted_exclusion(&setup, first);
        setup.provider_changes(&bank, vec![], vec![changed], &[]);
        let links = named(&[(1, "p-2")]);
        assert_eq!(live_provider_links(&setup), links);

        setup.undo_exclusion(exclusion).unwrap();

        assert_eq!(live_provider_links(&setup), links);
        assert_eq!(setup.counted(), (2, 900));
    }
}

/// An earlier version of Bagang could count a purchase that no source reports beyond the others. The exclusion moves such a purchase's link and category to another copy, and the bank changes the purchase, so the undo leaves the link there. The category stays with the link, because the copy it came from is not counted, and the agent's undo of the classification still reaches both copies.
#[test]
fn the_undo_of_an_exclusion_leaves_a_category_whose_first_copy_is_still_not_counted() {
    let setup = setup();
    let bank = setup.bank();
    let first = two_file_purchases_at_450(&setup, &bank);
    equal_rows(&setup, &bank, 1);
    setup.sync(
        &bank,
        vec![provider("p-1", 460, "2026-12-01", "BUS", false)],
    );
    let bus = crate::storage::testing::add_spending_category(&setup.path, "Test bus");
    let key = agent_key(&setup.path);
    let batch = agent_classify(&setup, key, TransactionId(3), bus);
    rusqlite::Connection::open(&setup.path)
        .unwrap()
        .execute("UPDATE transactions SET amount = 450 WHERE id = 3", [])
        .unwrap();
    assert_eq!(setup.counted(), (3, 1350), "the file reports only two");
    let exclusion = accepted_exclusion(&setup, first);
    let held = (Some(bus), Some(batch), None);
    assert_eq!(categories(&setup.path)[&1], held);
    setup.provider_changes(
        &bank,
        vec![],
        vec![provider("p-1", 450, "2026-12-01", "NIGHT BUS", false)],
        &[],
    );

    setup.undo_exclusion(exclusion).unwrap();

    assert_eq!(live_provider_links(&setup), named(&[(1, "p-1")]));
    assert_eq!(setup.counted(), (2, 900));
    assert_eq!(categories(&setup.path)[&1], held);
    let (_, undone) = agent_undo(&setup, key, batch);
    assert!(undone.left.is_empty(), "{:?}", undone.left);
    assert!(
        categories(&setup.path)
            .values()
            .all(|held| held.0.is_none())
    );
}

/// The history shows everything an exclusion changed: the import, the link that ended, the link made in its place, and the category taken along.
#[test]
fn the_history_shows_the_links_and_the_category_an_exclusion_moved() {
    use crate::storage::journal::Record;
    let setup = setup();
    let bank = setup.bank();
    let first = a_second_file_and_a_provider_each_report_one_of_two(&setup, &bank);
    let bus = crate::storage::testing::add_spending_category(&setup.path, "Test bus");
    crate::storage::testing::classify(&setup.path, TransactionId(2), bus);
    let exclusion = accepted_exclusion(&setup, first);

    let shown: Vec<_> = setup
        .database
        .read(|reader| reader.history(&crate::storage::HistoryFilter::default(), None, 100))
        .blocking_recv()
        .unwrap()
        .unwrap()
        .into_iter()
        .filter(|entry| entry.batch == exclusion)
        .map(|entry| (entry.record, entry.field))
        .collect();

    let links: Vec<_> = shown
        .iter()
        .filter(|(record, _)| matches!(record, Some(Record::TransactionLink(_))))
        .map(|(_, field)| field.as_deref())
        .collect();
    assert_eq!(shown.len(), 4, "{shown:?}");
    assert!(
        links.len() == 2 && links.contains(&Some("removed_at")) && links.contains(&None),
        "{shown:?}"
    );
    assert!(
        shown
            .iter()
            .any(|(record, _)| *record == Some(Record::FileImport(first))),
        "{shown:?}"
    );
    assert!(
        shown.iter().any(|(record, field)| {
            *record == Some(Record::Transaction(TransactionId(1)))
                && field.as_deref() == Some("category")
        }),
        "{shown:?}"
    );
}

/// The agent classifies a purchase, and the bank corrects its amount, which carries the category to a new copy. The agent's undo of the classification reaches that copy, whether or not an exclusion took the category along in between and was undone (ADR-0003 decision 5).
#[test]
fn an_undone_exclusion_changes_nothing_about_the_undo_of_an_earlier_classification() {
    let run = |exclusions: usize| {
        let setup = setup();
        let bank = setup.bank();
        let first = a_second_file_and_a_provider_each_report_one_of_two(&setup, &bank);
        let bus = crate::storage::testing::add_spending_category(&setup.path, "Test bus");
        let key = agent_key(&setup.path);
        let classification = agent_classify(&setup, key, TransactionId(2), bus);
        for _ in 1..exclusions {
            let exclusion = accepted_exclusion(&setup, first);
            setup.undo_exclusion(exclusion).unwrap();
        }
        let exclusion = (exclusions > 0).then(|| accepted_exclusion(&setup, first));
        setup.provider_changes(
            &bank,
            vec![],
            vec![provider("p-2", 500, "2026-12-01", "BUS", false)],
            &[],
        );
        if let Some(exclusion) = exclusion {
            setup.undo_exclusion(exclusion).unwrap();
        }
        assert_eq!(setup.counted(), (3, 1400));
        assert_eq!(
            categories(&setup.path)[&3],
            (Some(bus), Some(classification), None),
            "the corrected copy holds the category"
        );
        let (_, undone) = agent_undo(&setup, key, classification);
        (categories(&setup.path), undone.left)
    };

    let without = run(0);

    assert!(without.0.values().all(|held| held.0.is_none()));
    assert!(without.1.is_empty());
    assert_eq!(run(1), without);
    assert_eq!(run(2), without);
}

/// The exclusion of a file takes a category along to another copy, its undo takes it back, and the same file is excluded again. The agent's undo of the classification clears the copy that the second exclusion took the category to.
#[test]
fn the_undo_of_a_classification_reaches_the_copy_a_repeated_exclusion_took_it_to() {
    let setup = setup();
    let bank = setup.bank();
    let first = a_second_file_and_a_provider_each_report_one_of_two(&setup, &bank);
    let key = agent_key(&setup.path);
    let classification = agent_classify(&setup, key, TransactionId(2), 1);
    let exclusion = accepted_exclusion(&setup, first);
    setup.undo_exclusion(exclusion).unwrap();
    accepted_exclusion(&setup, first);
    let link = named(&[(1, "p-2")]);
    assert_eq!(
        each_copy(&setup),
        (link.clone(), vec![Some(1); 2], (1, 450))
    );

    let (_, undone) = agent_undo(&setup, key, classification);

    assert!(undone.left.is_empty(), "{:?}", undone.left);
    assert_eq!(each_copy(&setup), (link, vec![None, None], (1, 450)));
}

/// The refusal that remains: two files of an earlier version of Bagang each report another copy, and a file's link never moves. Without the first file each of the two reports one purchase, but both copies would stay counted.
#[test]
fn an_exclusion_that_would_count_a_purchase_twice_is_refused_until_another_import_that_reports_it_is_excluded()
 {
    let setup = setup();
    let bank = setup.bank();
    let first = two_file_purchases_at_450(&setup, &bank);
    an_earlier_version_s_import(&setup.path, bank.account, 1);
    let third = an_earlier_version_s_import(&setup.path, bank.account, 2);
    assert_eq!(setup.counted(), (2, 900));

    setup.exclusion_refused_as_counting_twice(first, &[1, 2]);

    setup.exclude(third).unwrap();
    assert_eq!(setup.counted(), (2, 900));
    setup.exclude(first).unwrap();
    assert_eq!(setup.counted(), (1, 450), "one file is left, with one row");
}

/// The provider corrects its first purchase to another amount instead of removing it: the exclusion of the first file still moves the link of the second one, and its undo moves it back.
#[test]
fn an_exclusion_after_the_provider_corrects_one_of_two_purchases_settles_the_other() {
    let setup = setup();
    let bank = setup.bank();
    let first = two_file_purchases_at_450(&setup, &bank);
    setup
        .import(
            bank.account,
            Format::Csv,
            vec![row(None, 450, "2026-12-01", "BUS")],
        )
        .unwrap();
    setup.sync(
        &bank,
        vec![
            provider("p-1", 450, "2026-12-01", "BUS", false),
            provider("p-2", 450, "2026-12-01", "BUS", false),
        ],
    );
    setup.provider_changes(
        &bank,
        vec![],
        vec![provider("p-1", 500, "2026-12-01", "BUS", false)],
        &[],
    );
    assert_eq!(setup.counted(), (3, 1400));
    let before = counted_state(&setup.path);

    let exclusion = accepted_exclusion(&setup, first);

    assert_eq!(
        setup.counted(),
        (2, 950),
        "the provider reports one purchase at 5.00 and one at 4.50"
    );
    setup.undo_exclusion(exclusion).unwrap();
    assert_eq!(counted_state(&setup.path), before);
}

/// The first file reports two purchases, and the second file and the provider one each. Both files are excluded, and both exclusions are undone, in every order.
#[test]
fn undoing_the_exclusions_of_both_files_counts_each_purchase_once_in_every_order() {
    for (first_excluded_first, first_undone_first) in
        [(true, true), (true, false), (false, true), (false, false)]
    {
        let setup = setup();
        let bank = setup.bank();
        let first = a_second_file_and_a_provider_each_report_one_of_two(&setup, &bank);
        let second = ImportId(2);
        let (of_first, of_second) = if first_excluded_first {
            let of_first = accepted_exclusion(&setup, first);
            (of_first, accepted_exclusion(&setup, second))
        } else {
            let of_second = accepted_exclusion(&setup, second);
            (accepted_exclusion(&setup, first), of_second)
        };
        assert_eq!(setup.counted(), (1, 450), "the provider reports one");

        let undone = if first_undone_first {
            [(of_first, (2, 900)), (of_second, (2, 900))]
        } else {
            [(of_second, (1, 450)), (of_first, (2, 900))]
        };
        for (exclusion, counted) in undone {
            setup.undo_exclusion(exclusion).unwrap();
            assert_eq!(
                setup.counted(),
                counted,
                "{first_excluded_first} {first_undone_first}"
            );
        }
    }
}

// What an exclusion and its undo leave counted when several files report purchases (issues #337 and #338).

/// #337: one file reports a purchase at 4.00, and another reports one at 4.50 and is imported twice. The exclusion of the first file is accepted at once, and its undo restores the count.
#[test]
fn excluding_a_file_beside_another_file_imported_twice_is_accepted_and_undone() {
    let setup = setup();
    let bank = setup.bank();
    let import = |amount| {
        setup
            .import(
                bank.account,
                Format::Csv,
                vec![row(None, amount, "2026-12-01", "BUS")],
            )
            .unwrap()
            .import
    };
    let first = import(400);
    import(450);
    import(450);
    assert_eq!(setup.counted(), (2, 850));

    let (Some(exclusion), true) = setup.exclude(first).unwrap() else {
        panic!("the import was not excluded");
    };
    assert_eq!(setup.counted(), (1, 450));
    setup.undo_exclusion(exclusion).unwrap();
    assert_eq!(setup.counted(), (2, 850));
}

/// A file imported twice into a second account, whose row the first account's bank reports at the same amount and day: the row is counted once while either import is live, and the bank's purchase always, in every order of the two exclusions and their undos.
#[test]
fn excluding_and_restoring_a_file_imported_twice_counts_its_row_while_either_import_is_live() {
    // Each number names an import: its first step excludes the import, its second undoes that.
    for order in [
        [0, 0, 1, 1],
        [0, 1, 0, 1],
        [0, 1, 1, 0],
        [1, 0, 0, 1],
        [1, 0, 1, 0],
        [1, 1, 0, 0],
    ] {
        let setup = setup();
        let bank = setup.bank();
        let second_account =
            crate::storage::testing::add_account(&setup.path, bank.connection, "acct-2");
        setup.sync(
            &bank,
            vec![provider("p-1", 400, "2026-12-01", "BUS", false)],
        );
        let imports = [(); 2].map(|()| {
            setup
                .import(
                    second_account,
                    Format::Csv,
                    vec![row(None, 400, "2026-12-01", "BUS")],
                )
                .unwrap()
                .import
        });
        assert_eq!(setup.counted(), (2, 800));

        let mut exclusions = [None, None];
        for import in order {
            match exclusions[import].take() {
                Some(exclusion) => {
                    setup.undo_exclusion(exclusion).unwrap();
                }
                None => {
                    let (Some(exclusion), true) = setup.exclude(imports[import]).unwrap() else {
                        panic!("the import was not excluded");
                    };
                    exclusions[import] = Some(exclusion);
                }
            }
            let expected = if exclusions.iter().all(Option::is_some) {
                (1, 400)
            } else {
                (2, 800)
            };
            assert_eq!(setup.counted(), expected, "{order:?}: {exclusions:?}");
        }
    }
}

/// One update removes the provider's purchase at 4.00 and sends it again at 4.50 under a new identifier, beside a file that reports two at 4.50.
#[test]
fn a_purchase_replaced_at_another_amount_in_one_update_joins_a_copy_the_file_reports() {
    let setup = setup();
    let bank = setup.bank();
    setup.sync(
        &bank,
        vec![provider("p-1", 400, "2026-12-01", "BUS", false)],
    );
    two_file_purchases_at_450(&setup, &bank);
    setup.provider_update(
        &bank,
        vec![provider("p-9", 450, "2026-12-01", "BUS", false)],
        &["p-1"],
    );
    let live: Vec<_> = provider_links(path(&setup))
        .into_iter()
        .filter(|link| link.2)
        .collect();
    assert_eq!(live, [(2, "p-9".to_owned(), true)]);
    assert_eq!(
        amounts(&setup),
        [(400, false), (450, true), (450, true)],
        "the provider no longer reports the purchase at 4.00"
    );
}

/// #338: two files that report a purchase each are excluded, and the undo of one exclusion counts that file's purchase again, in either order of the exclusions.
#[test]
fn undoing_the_exclusion_of_one_of_two_excluded_files_counts_its_purchase() {
    for second_first in [false, true] {
        let setup = setup();
        let bank = setup.bank();
        let [first, second] = [400, 450].map(|amount| {
            setup
                .import(
                    bank.account,
                    Format::Csv,
                    vec![row(None, amount, "2026-12-01", "BUS")],
                )
                .unwrap()
                .import
        });
        let exclude = |import| setup.exclude(import).unwrap().0.unwrap();
        let exclusion = if second_first {
            let exclusion = exclude(second);
            exclude(first);
            exclusion
        } else {
            exclude(first);
            exclude(second)
        };
        assert_eq!(setup.counted(), (0, 0));
        setup.undo_exclusion(exclusion).unwrap();
        assert_eq!(setup.counted(), (1, 450), "the second file reports one");
    }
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

/// One import of the property test: the import, what it reports, whether it is live, the rows it was made of, and its account.
type Import = (ImportId, Counts, bool, Vec<(i64, u8)>, AccountId);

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
    Ok((imported.import, tally(&rows), true, rows, account))
}

/// One step of the property test. A number chooses an entry of a list by its place, taken modulo the list's length.
#[derive(Clone, Debug)]
enum Step {
    /// A provider update that adds transactions of (amount, day, pending) under new identifiers.
    Sync(Vec<(i64, u8, bool)>),
    /// A provider update that removes one transaction the connection supplied before, from the account's feed or from one that ended and still reports it.
    Remove(usize),
    /// A provider update that sends again, as modified, one transaction the account's feed supplied before.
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
    /// The provider's new identifier for the account on the same connection: its feed ends, what the feed reported stays reported, and later provider updates send the account's transactions from the new feed.
    ReplaceFeed,
    /// The owner's correction that the bank's account of one feed belongs to the other of two stored accounts, the second one made by the first such step.
    CorrectAccount(usize),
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
    CorrectAccount,
);

/// The steps that stand for the batches of `operation`, each with its weight. The match has no wildcard arm, so a new operation with no steps here does not compile (#212). Syncs, imports, removals and classifications weigh more, so that runs often reach a link that moves from a copy with a category to one without.
fn steps_of(operation: Operation) -> Vec<(u32, BoxedStrategy<Step>)> {
    match operation {
        // The sub-cases of one provider update, the ProviderSync operation, listed by hand: new transactions, a removal, a transaction sent again, a replacement under a new identifier, and a correction. The provider also gives the account a new identifier, which ends its feed.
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
            (1, Just(Step::ReplaceFeed).boxed()),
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
        // The sub-cases of the Undo operation: the agent's undo and its redo, and the owner's undo of an exclusion.
        Operation::Undo => vec![
            (1, Just(Step::Undo).boxed()),
            (1, Just(Step::Redo).boxed()),
            (2, any::<usize>().prop_map(Step::Include).boxed()),
        ],
        // The removal of the connection, then the new connection to the same bank that Reconnect makes, which stands for ConnectBank too.
        Operation::RemoveConnection => vec![(1, Just(Step::Reconnect).boxed())],
        // The first connection is made before the steps; a new one is Reconnect's, under RemoveConnection.
        Operation::ConnectBank => vec![],
        Operation::CorrectAccount => {
            vec![(2, any::<usize>().prop_map(Step::CorrectAccount).boxed())]
        }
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
        // Ticket #371 ends these two: no client can start one any more.
        Operation::MarkDuplicate | Operation::SeparatePurchases => vec![],
    }
}

/// One step, chosen from the steps of every journal operation by their weights.
fn step() -> impl Strategy<Value = Step> {
    proptest::strategy::Union::new_weighted(OPERATIONS.into_iter().flat_map(steps_of).collect())
}

/// The first steps of a case in which links move: a file reports two to four equal purchases, a second file fewer of them, in half of the cases a third file up to three, and a feed two or three.
fn files_beside_a_feed() -> impl Strategy<Value = Vec<Step>> {
    let equal = |count| Step::Import(vec![(0, 1); count]);
    let third = prop::option::of(1_usize..4);
    (2_usize..5, any::<usize>(), third, 2_usize..4).prop_map(move |(rows, fewer, third, sent)| {
        let mut steps = vec![equal(rows), equal(1 + fewer % (rows - 1))];
        steps.extend(third.map(equal));
        steps.push(Step::Sync(vec![(0, 1, false); sent]));
        steps
    })
}

/// The steps of a case in which an exclusion moves a link: a file reports two to four equal purchases and a second file fewer, in half of the cases a third file up to three, and a feed as many as the first file. The feed withdraws one that the second file reports too, so the first file's exclusion moves a link of a later purchase onto that copy. The other files are excluded too, in half of the cases after the feed withdraws another purchase, and the exclusions are undone in any order, with a change by the agent after the first undo.
fn exclusions_that_move_a_link() -> impl Strategy<Value = Vec<Step>> {
    let any = any::<usize>;
    let equal = |count| Step::Import(vec![(0, 1); count]);
    let files = (2_usize..5, any(), prop::option::of(1_usize..4));
    let feed = (any(), any(), prop::option::of(any()));
    let change = prop_oneof![any().prop_map(Step::Correct), Just(Step::Undo)];
    (files, feed, change, prop::array::uniform3(any())).prop_map(
        move |((rows, fewer, third), (classified, removed, removed_later), change, undone)| {
            let fewer = 1 + fewer % (rows - 1);
            let removed = removed % fewer;
            let mut steps = vec![equal(rows), equal(fewer)];
            steps.extend(third.map(equal));
            steps.extend([
                Step::Sync(vec![(0, 1, false); rows]),
                Step::Classify(classified, false),
                Step::Remove(removed),
                Step::Exclude(0),
            ]);
            steps.extend(
                removed_later.map(|later| Step::Remove((removed + 1 + later % (rows - 1)) % rows)),
            );
            steps.push(Step::Exclude(1));
            steps.extend(third.map(|_| Step::Exclude(2)));
            let [first, others @ ..] = undone.map(Step::Include);
            steps.extend([first, change]);
            steps.extend(others);
            steps
        },
    )
}

/// The steps of a case in which a feed sends a purchase while its link is away from a copy: a file reports three or four equal purchases, a second file one fewer, a third file fewer again, and a feed as many as the first file. The feed withdraws every purchase but the last, whose copy holds a category in most of the cases. The first two files are excluded in either order, which moves the link of that last purchase to the first copy, and in half of the cases the agent corrects a category then. The feed sends one or two purchases, equal or not, before the first undo or after it, and the exclusions are undone in any order.
fn purchases_sent_between_exclusions_and_their_undos() -> impl Strategy<Value = Vec<Step>> {
    let equal = |count| Step::Import(vec![(0, 1); count]);
    let files = (3_usize..5, any::<usize>(), 0_usize..2);
    let agent = (
        prop::option::of(any::<usize>()),
        prop::option::of(any::<usize>()),
    );
    let sent = prop::collection::vec(prop_oneof![3 => Just(0_i64), 1 => Just(1)], 1..3);
    let undone = prop::array::uniform2(any::<usize>());
    (files, agent, sent, prop::bool::weighted(0.75), undone).prop_map(
        move |((rows, fewest, first), (classified, corrected), sent, early, undone)| {
            let mut steps = vec![equal(rows), equal(rows - 1), equal(1 + fewest % (rows - 2))];
            steps.extend([
                Step::Sync(vec![(0, 1, false); rows]),
                Step::Classify(classified.unwrap_or(rows - 1), false),
            ]);
            steps.extend((0..rows - 1).map(Step::Remove));
            steps.extend([Step::Exclude(first), Step::Exclude(1 - first)]);
            steps.extend(corrected.map(Step::Correct));
            let sent = Step::Sync(sent.into_iter().map(|amount| (amount, 1, false)).collect());
            let [undo, last] = undone.map(Step::Include);
            steps.extend(if early {
                [sent, undo, last]
            } else {
                [undo, sent, last]
            });
            steps
        },
    )
}

/// Whether a feed sends a purchase after an exclusion in `steps` and before a later undo of one.
fn sends_before_an_undo(steps: &[Step]) -> bool {
    steps
        .iter()
        .skip_while(|step| !matches!(step, Step::Exclude(_)))
        .skip_while(|step| !matches!(step, Step::Sync(_)))
        .any(|step| matches!(step, Step::Include(_)))
}

/// One step over purchases of one day that are nearly all equal, chosen from the steps that move a provider's links: the feeds of one account, files, exclusions and their undos, and a category to carry along.
fn step_over_equal_purchases() -> impl Strategy<Value = Step> {
    let any = any::<usize>;
    prop_oneof![
        2 => (1_usize..4).prop_map(|count| Step::Sync(vec![(0, 1, false); count])),
        4 => any().prop_map(Step::Remove),
        1 => any().prop_map(Step::Resend),
        1 => (any(), 0_i64..2).prop_map(|(modified, amount)| Step::Modify(modified, (amount, 1), None)),
        1 => Just(Step::Reconnect),
        1 => Just(Step::ReplaceFeed),
        1 => (1_usize..3).prop_map(|count| Step::Import(vec![(0, 1); count])),
        1 => any().prop_map(|chosen| Step::Classify(chosen, false)),
        4 => any().prop_map(Step::Exclude),
        2 => any().prop_map(Step::Include),
        1 => any().prop_map(Step::CorrectAccount),
    ]
}

/// Classifies `transaction` as the agent of `key` does, and returns the batch.
fn agent_classify(
    setup: &Setup,
    key: crate::storage::KeyId,
    transaction: TransactionId,
    category: i64,
) -> crate::storage::BatchId {
    let batch = NewBatch {
        actor: Actor::Agent(key),
        operation: Operation::Classify,
        now: now(),
    };
    let (batch, _) = setup
        .database
        .write(batch, Mode::Save, move |journal| {
            journal.classify(transaction, crate::storage::CategoryId(category), None)
        })
        .blocking_recv()
        .unwrap()
        .unwrap();
    batch.unwrap()
}

/// Corrects the category of `transaction` from `held` to each of `categories` in turn, as an agent does for the owner. Returns the category it ends with.
fn set_by_hand(
    setup: &Setup,
    key: crate::storage::KeyId,
    transaction: TransactionId,
    held: i64,
    categories: &[i64],
) -> Option<i64> {
    let mut held = held;
    for &category in categories {
        let batch = NewBatch {
            actor: Actor::Agent(key),
            operation: Operation::Correct,
            now: now(),
        };
        let (_, changed) = setup
            .database
            .write(batch, Mode::Save, move |journal| {
                journal.correct_transaction(
                    transaction,
                    crate::storage::CategoryId(held),
                    crate::storage::CategoryId(category),
                )
            })
            .blocking_recv()
            .unwrap()
            .unwrap();
        assert!(changed, "{held} to {category}");
        held = category;
    }
    Some(held)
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

/// What [`transactions`] reads, read on `conn`.
fn transactions_on(conn: &rusqlite::Connection) -> Vec<StoredTransaction> {
    let mut statement = conn
        .prepare(
            "SELECT id, account_id, amount, posted_date, authorized_date, description, state, replaced_pending_id,
                    category_id, category_set_by_batch_id, category_set_by_rule_id,
                    EXISTS (SELECT 1 FROM counted_transactions WHERE counted_transactions.id = transactions.id)
             FROM transactions ORDER BY id",
        )
        .unwrap();
    statement
        .query_map([], |row| {
            Ok(StoredTransaction {
                id: TransactionId(row.get(0)?),
                account: AccountId(row.get(1)?),
                amount: row.get(2)?,
                posted_date: row.get(3)?,
                authorized_date: row.get(4)?,
                description: row.get(5)?,
                state: row.get(6)?,
                replaced_pending: row.get::<_, Option<i64>>(7)?.map(TransactionId),
                category: row.get(8)?,
                category_set_by: row.get::<_, Option<i64>>(9)?.map(crate::storage::BatchId),
                category_set_by_rule: row.get::<_, Option<i64>>(10)?.map(crate::storage::RuleId),
                counted: row.get(11)?,
            })
        })
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

/// Each transaction's category and what set it, by its identifier.
fn categories(path: &Path) -> std::collections::BTreeMap<i64, Held> {
    categories_on(&rusqlite::Connection::open(path).unwrap())
}

/// Each transaction's category, by the transaction's identifier.
type Categories = std::collections::BTreeMap<i64, Held>;

/// [`categories`], read on `conn`.
fn categories_on(conn: &rusqlite::Connection) -> Categories {
    transactions_on(conn)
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
fn work_queue(conn: &rusqlite::Connection, pending: bool) -> Vec<i64> {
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
fn counted_by_id(
    conn: &rusqlite::Connection,
) -> std::collections::BTreeMap<i64, ((i64, u8), bool)> {
    transactions_on(conn)
        .into_iter()
        .filter(|stored| stored.state == "posted")
        .map(|stored| {
            let day: u8 = stored.posted_date[8..].parse().unwrap();
            (stored.id.0, ((stored.amount - 100, day), stored.counted))
        })
        .collect()
}

/// The agent's undo of `target`, itself the undo of a classification, and the batch it wrote, or none when it changed nothing.
///
/// Each purchase gets its category back, unless the journal holds a later change of it by a rule, or one carried over from another copy: that purchase is reported as left and keeps the category it holds (ADR-0003 decision 5). No direct classification or correction comes in between, since each one empties the list of undos to undo. Only when every purchase is left does the undo write no batch, and then nothing changes.
fn undo_an_undo(
    setup: &Setup,
    key: crate::storage::KeyId,
    target: crate::storage::BatchId,
) -> Result<Option<crate::storage::BatchId>, String> {
    let category = |text: &Option<String>| -> serde_json::Value {
        serde_json::from_str(text.as_deref().unwrap_or("null")).unwrap()
    };
    let journal = entries(path(setup));
    let before = setup.snapshot();
    let held_before = categories(path(setup));
    let (batch, undone) = agent_undo(setup, key, target);
    let held = categories(path(setup));
    let (mut restored, mut left) = (0, Vec::new());
    for entry in journal.iter().filter(|entry| {
        entry.batch == target.0
            && entry.record.0 == "transaction_id"
            && entry.field.as_deref() == Some("category")
    }) {
        let id = entry.record.1;
        let since = journal
            .iter()
            .rfind(|later| {
                later.batch > target.0 && later.record == entry.record && later.field == entry.field
            })
            .map(|later| category(&later.new))
            .filter(|now| {
                let undone = category(&entry.new);
                (&now["category"], &now["set_by"]) != (&undone["category"], &undone["set_by"])
            });
        if let Some(since) = since {
            if since["set_by"]["rule"].is_null() && since["carried_from"].is_null() {
                return Err(format!(
                    "neither a rule nor another copy gave {id} its category since: {since}"
                ));
            }
            if held[&id] != held_before[&id] {
                return Err(format!("the undo replaced the category set on {id} since"));
            }
            left.push(crate::storage::journal::Record::Transaction(TransactionId(
                id,
            )));
        } else {
            if held[&id].0 != category(&entry.old)["category"].as_i64() {
                return Err(format!(
                    "{id} did not get its category back: {:?}",
                    held[&id]
                ));
            }
            restored += 1;
        }
    }
    if undone.left != left {
        return Err(format!(
            "reported as left: {:?}, expected {left:?}",
            undone.left
        ));
    }
    if batch.is_some() != (restored > 0) {
        return Err(format!(
            "{restored} purchases restored by the batch {batch:?}"
        ));
    }
    if batch.is_none() && setup.snapshot() != before {
        return Err("an undo that wrote no batch changed something".into());
    }
    if provider_links(path(setup)) != before.1 {
        return Err("the undo of a category changed a link".into());
    }
    Ok(batch)
}

/// The agent's undo of `target`, and the batch it wrote, or none when it changed nothing.
fn agent_undo(
    setup: &Setup,
    key: crate::storage::KeyId,
    target: crate::storage::BatchId,
) -> (
    Option<crate::storage::BatchId>,
    crate::storage::undo::Undone,
) {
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
    (batch, undone)
}

/// Each batch whose undo stands: undone by a batch whose own undo does not stand.
fn standing_undone(
    conn: &rusqlite::Connection,
) -> std::collections::BTreeSet<crate::storage::BatchId> {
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

/// The links of `transaction` that belong to anything but the purchase that `connection` reports under `identifier`: those of a file import, excluded or not, or of another provider connection, whatever the state of its link, and the live ones of `connection` under another identifier.
fn other_source_links(
    conn: &rusqlite::Connection,
    transaction: i64,
    connection: crate::storage::ConnectionId,
    identifier: &str,
) -> std::collections::BTreeSet<i64> {
    let mut statement = conn
        .prepare(
            "SELECT id FROM transaction_links
             WHERE transaction_id = ?1
                 AND (provider_connection_id IS NOT ?2 OR (removed_at IS NULL AND source_identifier <> ?3))",
        )
        .unwrap();
    statement
        .query_map(
            rusqlite::params![transaction, connection.0, identifier],
            |row| row.get(0),
        )
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

/// The one count a query of the database returns.
fn count(path: &Path, sql: &str) -> i64 {
    count_on(&rusqlite::Connection::open(path).unwrap(), sql)
}

/// [`count`], read on `conn`.
fn count_on(conn: &rusqlite::Connection, sql: &str) -> i64 {
    conn.query_row(sql, [], |row| row.get(0)).unwrap()
}

/// A source of the property test: a provider's feed by its connection and the provider's identifier for the account, or a file import by its identifier.
type Source = (Option<i64>, Option<String>, Option<i64>);

/// How many posted transactions of each (amount, day) each source has live links to.
fn linked_counts(conn: &rusqlite::Connection) -> std::collections::BTreeMap<Source, Counts> {
    let mut statement = conn
        .prepare(
            "SELECT links.provider_connection_id, links.provider_account, links.file_import_id,
                 transactions.amount, transactions.posted_date
             FROM live_transaction_links AS links
                 JOIN transactions ON transactions.id = links.transaction_id
             WHERE transactions.state = 'posted'",
        )
        .unwrap();
    let rows: Vec<(Source, (i64, u8))> = statement
        .query_map([], |row| {
            let posted: String = row.get(4)?;
            Ok((
                (row.get(0)?, row.get(1)?, row.get(2)?),
                (row.get::<_, i64>(3)? - 100, posted[8..].parse().unwrap()),
            ))
        })
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    let mut linked = std::collections::BTreeMap::<Source, Counts>::new();
    for (source, key) in rows {
        *linked.entry(source).or_default().entry(key).or_default() += 1;
    }
    linked
}

/// How many transactions each stored account has, by the account and the (amount, day).
type AccountCounts = std::collections::BTreeMap<(i64, (i64, u8)), usize>;

/// How many transactions of each account and (amount, day) are counted.
fn counted_counts(conn: &rusqlite::Connection) -> AccountCounts {
    let mut statement = conn
        .prepare("SELECT account_id, amount, posted_date FROM counted_transactions")
        .unwrap();
    let counted: Vec<(i64, (i64, u8))> = statement
        .query_map([], |row| {
            let posted: String = row.get(2)?;
            let key = (row.get::<_, i64>(1)? - 100, posted[8..].parse().unwrap());
            Ok((row.get(0)?, key))
        })
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    let mut counts = AccountCounts::new();
    for key in counted {
        *counts.entry(key).or_default() += 1;
    }
    counts
}

/// For each account and (amount, day), the most transactions any live source of that account in `reports` reports. `accounts` holds the account of each source.
fn expected_counts(
    reports: &std::collections::BTreeMap<Source, Counts>,
    accounts: &std::collections::BTreeMap<Source, i64>,
) -> AccountCounts {
    let mut expected = AccountCounts::new();
    for (source, counts) in reports {
        for (&key, &count) in counts {
            let most = expected.entry((accounts[source], key)).or_default();
            *most = (*most).max(count);
        }
    }
    expected
}

/// What the reference model holds after a step: what each live source reports, by source; the stored account of each source, live or not; what each import reports, by its identifier, live or not; and each exclusion not undone, its batch with its import.
#[derive(Clone, Debug)]
struct Model {
    reports: std::collections::BTreeMap<Source, Counts>,
    accounts: std::collections::BTreeMap<Source, i64>,
    imports: std::collections::BTreeMap<i64, Counts>,
    exclusions: Vec<(crate::storage::BatchId, i64)>,
}

impl Model {
    /// The model of what `provided`, sent by `feeds`, and `imports` report, with the owner's `exclusions`, each with the place of its import.
    fn of(
        provided: &[Provided],
        feeds: &[TestFeed],
        imports: &[Import],
        exclusions: &[(crate::storage::BatchId, usize)],
    ) -> Self {
        let mut reports = std::collections::BTreeMap::new();
        for (number, (connection, account, _)) in feeds.iter().enumerate() {
            let reported: Vec<(i64, u8)> = provided
                .iter()
                .filter(|transaction| transaction.2 && transaction.3 && transaction.4 == number)
                .map(|transaction| transaction.1)
                .collect();
            reports.insert(
                (Some(connection.0), Some(account.clone()), None),
                tally(&reported),
            );
        }
        for import in imports.iter().filter(|import| import.2) {
            reports.insert((None, None, Some(import.0.0)), import.1.clone());
        }
        let of_feeds = feeds.iter().map(|(connection, account, stored)| {
            let source = (Some(connection.0), Some(account.clone()), None);
            (source, stored.0)
        });
        let of_imports = imports
            .iter()
            .map(|import| ((None, None, Some(import.0.0)), import.4.0));
        Self {
            reports,
            accounts: of_feeds.chain(of_imports).collect(),
            imports: imports
                .iter()
                .map(|import| (import.0.0, import.1.clone()))
                .collect(),
            exclusions: exclusions
                .iter()
                .map(|&(batch, place)| (batch, imports[place].0.0))
                .collect(),
        }
    }
}

/// Checks that the count at `path` holds, for each account, amount and day, exactly as many transactions as the live source of that account in `model` that reports the most of them, by [`expected_counts`]: no purchase is counted more often than a live source reports it, and none is left out (#212). `after` names the step, for a failure. Each live source also has live links to exactly as many transactions of each amount and day as it reports.
fn check_counts(
    conn: &rusqlite::Connection,
    model: &Model,
    after: &str,
) -> Result<(), TestCaseError> {
    let expected = expected_counts(&model.reports, &model.accounts);
    let mut reports = model.reports.clone();
    reports.retain(|_, counts| !counts.is_empty());
    prop_assert_eq!(
        linked_counts(conn),
        reports,
        "each live source has a live link to as many transactions as it reports, {}",
        after
    );
    let counted = counted_counts(conn);
    let keys: std::collections::BTreeSet<_> =
        expected.keys().chain(counted.keys()).copied().collect();
    for key in keys {
        let most = expected.get(&key).copied().unwrap_or_default();
        let held = counted.get(&key).copied().unwrap_or_default();
        prop_assert!(
            held == most,
            "{:?}: {} counted, where the live source that reports the most of them reports {}, {}",
            key,
            held,
            most,
            after
        );
    }
    Ok(())
}

/// Checks the count at `path` against bounds that hold whichever equal purchase the engine takes a report to be of, so they need no link to be right: for each amount and day of `account`, at least as many transactions are counted as the account's feed, or a live import, itself reports, and at most as many as all sources report together; and no more transactions are counted than there are reports. `feed` is what the account's feed reports, and `older` holds, for each posted purchase of an earlier feed that the provider did not remove by its own identifier, every (amount, day) its report can stand at. No source has two live links to one transaction. `after` names the step, for a failure.
fn check_bounds(
    conn: &rusqlite::Connection,
    account: AccountId,
    feed: &Counts,
    older: &[&std::collections::BTreeSet<(i64, u8)>],
    imports: &[Import],
    after: &str,
) -> Result<(), TestCaseError> {
    let counted: Counts = counted_counts(conn)
        .into_iter()
        .filter(|((held_by, _), _)| *held_by == account.0)
        .map(|((_, key), count)| (key, count))
        .collect();
    let live: Vec<&Counts> = std::iter::once(feed)
        .chain(
            imports
                .iter()
                .filter(|import| import.2 && import.4 == account)
                .map(|import| &import.1),
        )
        .collect();
    let keys: std::collections::BTreeSet<_> = live
        .iter()
        .flat_map(|counts| counts.keys())
        .chain(counted.keys())
        .collect();
    for key in keys {
        let held = counted.get(key).copied().unwrap_or_default();
        let reported = live
            .iter()
            .map(|counts| counts.get(key).copied().unwrap_or_default());
        let least = reported.clone().max().unwrap_or_default();
        let most = reported.sum::<usize>() + older.iter().filter(|keys| keys.contains(key)).count();
        prop_assert!(
            (least..=most).contains(&held),
            "{:?}: {} counted, where the sources report at least {} and at most {}, {}",
            key,
            held,
            least,
            most,
            after
        );
    }
    let reports = live
        .iter()
        .map(|counts| counts.values().sum::<usize>())
        .sum::<usize>()
        + older.len();
    prop_assert!(
        counted.values().sum::<usize>() <= reports,
        "more transactions are counted than the {} reports, {}",
        reports,
        after
    );
    prop_assert_eq!(
        count_on(
            conn,
            "SELECT count(*) FROM (
                 SELECT 1 FROM live_transaction_links
                 GROUP BY transaction_id, provider_connection_id, provider_account, file_import_id HAVING count(*) > 1
             )",
        ),
        0,
        "a source has two live links to one transaction, {}",
        after
    );
    Ok(())
}

/// An owner's step that a refusal's hint names, or a refused step sent again.
#[derive(Clone, Copy, Debug)]
enum OwnerStep {
    /// The exclusion of the import of this identifier.
    Exclude(i64),
    /// The owner's undo of this batch, an exclusion.
    Undo(crate::storage::BatchId),
}

/// Applies `step` with `database`, the one at `copy`, and, when it is accepted, brings `model` up to date. A refusal comes back as its error.
fn apply(
    database: &Database,
    copy: &Path,
    model: &mut Model,
    step: OwnerStep,
) -> Result<(), StorageError> {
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
                model.reports.remove(&(None, None, Some(import)));
                model.exclusions.push((batch, import));
            }
        }
        OwnerStep::Undo(target) => {
            let before = BeforeUndo::read(copy);
            let (_, undone) = database
                .write(owner(Operation::Undo), Mode::Save, move |journal| {
                    journal.owner_undo(target)
                })
                .blocking_recv()
                .unwrap()?;
            assert_changed_since(copy, &before, target, &left_transactions(undone.left));
            if let Some(place) = model
                .exclusions
                .iter()
                .position(|exclusion| exclusion.0 == target)
            {
                let (_, import) = model.exclusions.remove(place);
                let reported = model.imports[&import].clone();
                model.reports.insert((None, None, Some(import)), reported);
            }
        }
    }
    Ok(())
}

/// The owner's steps that the hint of `error`, the refusal of `refused`, names in the state `conn` reads (the hints in `crate::ops`, ADR-0006 decision 13), and whether the hint then sends the refused step again. No steps and no retry where no other import reports a copy named: the import stays as it is, and the count already holds what the sources report. Fails when the refusal is one no hint answers.
fn hinted(
    conn: &rusqlite::Connection,
    model: &Model,
    refused: OwnerStep,
    error: &StorageError,
) -> Result<(Vec<OwnerStep>, bool), String> {
    use rusqlite::OptionalExtension;
    let none = || format!("the hint of {error:?}, the refusal of {refused:?}, names no step");
    let (import, transactions) = match (refused, error) {
        (
            OwnerStep::Undo(batch),
            StorageError::UndoWouldCountTwice {
                transactions,
                cause: crate::storage::CountedTwice::Copies,
                ..
            },
        ) => {
            let (_, import) = model
                .exclusions
                .iter()
                .find(|exclusion| exclusion.0 == batch)
                .ok_or_else(|| format!("{batch:?} is no exclusion the model holds"))?;
            justified(conn, model, *import, transactions)?;
            (*import, transactions)
        }
        _ => return Err(none()),
    };
    // Exclude another import that reports one of them, then take the refused step again.
    let named: Vec<i64> = transactions
        .iter()
        .map(|transaction| transaction.0)
        .collect();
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
    Ok(match other {
        Some(other) => (vec![OwnerStep::Exclude(other)], true),
        None => (vec![], false),
    })
}

/// Fails unless the refusal to undo the exclusion of `import`, which names `transactions`, has its cause in the state `conn` reads (ADR-0006 decision 13): a file reports every copy named, another live import reports one of them, and they are more copies than the source in `model` that reports the most of the purchase reports, with `import` live again.
fn justified(
    conn: &rusqlite::Connection,
    model: &Model,
    import: i64,
    transactions: &[TransactionId],
) -> Result<(), String> {
    let mut statement = conn
        .prepare(
            "SELECT transactions.amount, transactions.posted_date,
                 EXISTS (SELECT 1 FROM transaction_links WHERE transaction_id = transactions.id AND file_import_id = ?2),
                 EXISTS (SELECT 1 FROM live_transaction_links WHERE transaction_id = transactions.id AND file_import_id IS NOT NULL),
                 transactions.account_id
             FROM transactions WHERE id = ?1",
        )
        .unwrap();
    let mut reports = model.reports.clone();
    reports.insert((None, None, Some(import)), model.imports[&import].clone());
    let most = expected_counts(&reports, &model.accounts);
    let mut beside = false;
    let mut named = AccountCounts::new();
    for transaction in transactions {
        let (amount, posted, own, other, account): (i64, String, bool, bool, i64) = statement
            .query_row([transaction.0, import], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            })
            .unwrap();
        if !own && !other {
            return Err(format!(
                "the refusal names {transaction:?}, which no file reports"
            ));
        }
        beside |= other;
        *named
            .entry((account, (amount - 100, posted[8..].parse().unwrap())))
            .or_default() += 1;
    }
    if !beside {
        return Err(format!(
            "no other live import reports one of {transactions:?}"
        ));
    }
    for (key, copies) in named {
        let reported = most.get(&key).copied().unwrap_or_default();
        if copies <= reported {
            return Err(format!(
                "the refusal names {copies} copies of {key:?}, and a source reports {reported}"
            ));
        }
    }
    Ok(())
}

/// Applies `step` and, when it is refused, follows the refusal's hint with [`follow`].
fn apply_hinted(
    database: &Database,
    copy: &Path,
    model: &mut Model,
    step: OwnerStep,
    depth: usize,
) -> Result<(), TestCaseError> {
    match apply(database, copy, model, step) {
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

/// Follows the hint of `error`, the engine's refusal of `refused` in the state at `path` that `model` describes, on a copy of the database, so nothing changes, then checks the copy's count with [`check_counts`]. A refusal passes only when its hint names another import to exclude first and the refused step then goes through, or when it names no step because ADR-0006 decision 13 lets the refusal stand (#212).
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
        &rusqlite::Connection::open(&copy).unwrap(),
        &model,
        &format!("{after}, once the hint of its refusal is followed"),
    )
}

/// The transactions with their categories, and the provider's live links, as [`counted_state`] reads them.
type CountedState = (Vec<StoredTransaction>, Vec<(i64, String, bool)>);

/// What the undo of an exclusion must give back: every transaction, with its category, and every live link. The links that ended stay as history.
fn counted_state(path: &Path) -> CountedState {
    counted_state_on(&rusqlite::Connection::open(path).unwrap())
}

/// [`counted_state`], read on `conn`.
fn counted_state_on(conn: &rusqlite::Connection) -> CountedState {
    let mut links = provider_links_on(conn);
    links.retain(|link| link.2);
    links.sort();
    (transactions_on(conn), links)
}

/// Undoes `exclusions`, the last batches, each with the state before it, on copies of the database `conn` is open on. Undone newest first, each gives back the state before it. Undone in any other order that [`undo_orders`] lists, they give back the state before all of them.
fn undo_gives_back(
    conn: &rusqlite::Connection,
    exclusions: &[(crate::storage::BatchId, CountedState)],
) -> Result<(), TestCaseError> {
    let newest_first: Vec<_> = exclusions.iter().rev().collect();
    undone_in_order(conn, &newest_first, |undone| Some(&newest_first[undone].1))?;
    let mut other_orders = undo_orders(exclusions.len());
    other_orders.retain(|order| !order.iter().rev().copied().eq(0..exclusions.len()));
    for order in other_orders {
        let order: Vec<_> = order.into_iter().map(|place| &exclusions[place]).collect();
        undone_in_order(conn, &order, |undone| {
            (undone + 1 == exclusions.len()).then_some(&exclusions[0].1)
        })?;
    }
    Ok(())
}

/// The orders in which [`undo_gives_back`] undoes `count` exclusions: every order of up to three, and of more those that start at any of them, go on to the newest, and then take the others from the oldest on.
fn undo_orders(count: usize) -> Vec<Vec<usize>> {
    if count > 3 {
        return (0..count)
            .map(|start| (start..count).chain(0..start).collect())
            .collect();
    }
    (0..count).fold(vec![vec![]], |orders, next| {
        orders
            .iter()
            .flat_map(|order| {
                (0..=order.len()).map(move |place| {
                    let mut longer = order.clone();
                    longer.insert(place, next);
                    longer
                })
            })
            .collect()
    })
}

/// Undoes the exclusions of `order` one after another on a copy of the database `conn` is open on, and checks after each, given its place, that the copy holds the state `expected` names, if any.
fn undone_in_order<'state>(
    conn: &rusqlite::Connection,
    order: &[&(crate::storage::BatchId, CountedState)],
    expected: impl Fn(usize) -> Option<&'state CountedState>,
) -> Result<(), TestCaseError> {
    let dir = tempfile::tempdir().unwrap();
    let copy = dir.path().join(DATABASE_FILE);
    conn.execute("VACUUM INTO ?1", [copy.to_str().unwrap()])
        .unwrap();
    let mut copy =
        crate::storage::connection::open(&copy, crate::storage::connection::Role::Writer).unwrap();
    for (undone, (exclusion, _)) in order.iter().enumerate() {
        let batch = owner(Operation::Undo);
        let (_, answer) =
            crate::storage::journal::write_batch(&mut copy, &batch, Mode::Save, |journal| {
                journal.owner_undo(*exclusion)
            })
            .map_err(|error| TestCaseError::fail(format!("the undo was refused: {error:?}")))?;
        if let Some(expected) = expected(undone) {
            prop_assert!(answer.left.is_empty(), "{:?}", answer.left);
            prop_assert_eq!(
                &counted_state_on(&copy),
                expected,
                "the undo of exclusions gives back every category and every live link"
            );
        }
    }
    Ok(())
}

proptest! {
    #![proptest_config(crate::proptest_cases::config(256))]

    /// Syncs, removals by the provider, transactions the provider sends again or under a new identifier, imports, exclusions, classifications, corrections, their undo, a rule, and corrections of the stored account a bank's account belongs to, in every order (ADR-0026 decision 1), as [`every_order`] checks them.
    #[test]
    fn syncs_removals_imports_and_exclusions_in_every_order_count_each_purchase_once(
        steps in prop::collection::vec(step(), 1..12),
    ) {
        every_order(steps)?;
    }
}

/// The checks of [`every_order`] where links move: feeds that follow each other withdraw some of the equal purchases two or three files report too, while the files are excluded and included again. Steps drawn from every operation seldom meet in this order, so the test also counts the cases in which the undo of an exclusion moved a link back, and fails when there are too few to prove anything.
#[test]
fn feeds_and_exclusions_over_equal_purchases_in_every_order_count_each_purchase_once() {
    let config = proptest::test_runner::Config {
        source_file: Some(file!()),
        ..crate::proptest_cases::config(256)
    };
    let cases = config.cases;
    let moved_back = std::cell::Cell::new(0);
    let sent_between = std::cell::Cell::new(0);
    let any_steps = (
        files_beside_a_feed(),
        prop::collection::vec(step_over_equal_purchases(), 2..9),
    )
        .prop_map(|(first, steps)| [first, steps].concat());
    let steps = prop_oneof![
        2 => any_steps,
        2 => exclusions_that_move_a_link(),
        1 => purchases_sent_between_exclusions_and_their_undos(),
    ];
    let mut runner = proptest::test_runner::TestRunner::new(config);
    let result = runner.run(&steps, |steps| {
        let sent = sends_before_an_undo(&steps);
        if every_order(steps)? {
            moved_back.set(moved_back.get() + 1);
            sent_between.set(sent_between.get() + u32::from(sent));
        }
        Ok(())
    });
    if let Err(error) = result {
        panic!("{error}\n{runner}");
    }
    let moved_back = moved_back.get();
    println!("the undo of an exclusion moved a link back in {moved_back} of {cases} cases");
    assert!(
        moved_back >= cases / 4,
        "the undo of an exclusion moved a link back in only {moved_back} of {cases} cases"
    );
    let sent_between = sent_between.get();
    println!("the feed sent a purchase before an undo in {sent_between} of those cases");
    assert!(
        sent_between >= cases / 16,
        "the feed sent a purchase before an undo in only {sent_between} of those cases"
    );
}

/// The bank withdraws a purchase of 5.00, its new feed for the account reports one again, and corrects that to 4.50, which the ended feed reports too. The corrected purchase keeps its transaction, and the older report joins it there: two feeds that report one each are one purchase.
#[test]
fn a_correction_to_what_an_ended_feed_reports_joins_that_report_to_the_corrected_purchase() {
    let setup = setup();
    let bank = setup.bank();
    setup.sync(
        &bank,
        vec![
            provider("p-1", 500, "2026-12-01", "BUS", false),
            provider("p-2", 450, "2026-12-01", "BUS", false),
        ],
    );
    setup.provider_update(&bank, vec![], &["p-1"]);
    setup.start_feed(&bank, "acct-2");
    let of_new_feed = |amount| crate::plaid::Transaction {
        account_id: "acct-2".to_owned(),
        ..provider("q-1", amount, "2026-12-01", "BUS", false)
    };
    setup.sync(&bank, vec![of_new_feed(500)]);
    assert_eq!(
        sorted_live_links(&setup),
        [(1, "q-1".to_owned()), (2, "p-2".to_owned())]
    );
    assert_eq!(setup.counted(), (2, 950));

    setup.provider_changes(&bank, vec![], vec![of_new_feed(450)], &[]);

    assert_eq!(
        sorted_live_links(&setup),
        [(1, "p-2".to_owned()), (1, "q-1".to_owned())]
    );
    assert_eq!(setup.counted(), (1, 450));
}

#[test]
fn every_order_accepts_an_exclusion_beside_a_second_file_and_a_provider_that_report_one_each() {
    every_order(vec![
        Step::Import(vec![(0, 1), (0, 1)]),
        Step::Import(vec![(0, 1)]),
        Step::Sync(vec![(0, 1, false), (0, 1, false)]),
        Step::Remove(0),
        Step::Exclude(0),
    ])
    .unwrap();
}

/// A file reports two purchases, and a removed connection reports one of them. The connection that replaced it reports both, then removes that one. The removal also ends the removed connection's report of that purchase (ADR-0013 decision 13), so the file's exclusion is accepted, and the purchase the new connection reports counts once.
#[test]
fn excluding_a_file_is_accepted_once_a_new_connection_removed_the_copy_a_removed_connection_reports()
 {
    let setup = setup();
    let bank = setup.bank();
    setup.sync(
        &bank,
        vec![provider("p-1", 450, "2026-12-01", "BUS", false)],
    );
    let import = two_file_purchases_at_450(&setup, &bank);
    let new = setup.reconnect(&bank, "item-2");
    setup.sync(
        &new,
        vec![
            provider("q-1", 450, "2026-12-01", "BUS", false),
            provider("q-2", 450, "2026-12-01", "BUS", false),
        ],
    );
    let of = |identifier: &str| {
        provider_links(path(&setup))
            .into_iter()
            .find(|(_, name, _)| name == identifier)
            .unwrap()
    };
    let shared = if of("q-1").0 == of("p-1").0 {
        "q-1"
    } else {
        "q-2"
    };
    assert_eq!(
        of(shared).0,
        of("p-1").0,
        "both connections report one copy"
    );
    setup.provider_update(&new, vec![], &[shared]);
    assert!(!of("p-1").2, "the removed connection's report ended too");
    assert_eq!(
        setup.counted(),
        (2, 900),
        "the file still reports two purchases"
    );
    setup.exclude(import).unwrap();
    assert_eq!(setup.counted(), (1, 450), "the new connection reports one");
}

/// The provider removes one of its two purchases and reports two on the next day, then a file reports the removed one: the steps of a random run that failed on the hints of a refused undo of a duplicate mark (issue #371), without the mark.
#[test]
fn every_order_counts_the_purchases_a_provider_reports_after_a_removal_beside_a_file_that_reports_the_removed_one()
 {
    every_order(vec![
        Step::Sync(vec![(0, 1, false), (0, 1, true), (0, 1, false)]),
        Step::Remove(0),
        Step::Sync(vec![(0, 2, false), (0, 2, false)]),
        Step::Import(vec![(0, 1)]),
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

/// The undo of a classification is undone after a rule categorized the purchase, which the provider sent again under a new identifier: the rule's category stays, and the purchase is reported as left.
#[test]
fn every_order_leaves_the_category_a_rule_set_since_when_an_undo_is_undone() {
    every_order(vec![
        Step::Sync(vec![(0, 1, false)]),
        Step::Classify(0, false),
        Step::Rule,
        Step::Undo,
        Step::Replace(0, 0),
        Step::Redo,
    ])
    .unwrap();
}

/// The same steps without the rule: nothing set the category since, so the undo of the undo writes a batch and gives it back.
#[test]
fn every_order_gives_a_category_back_when_an_undo_is_undone_and_no_rule_set_one_since() {
    every_order(vec![
        Step::Sync(vec![(0, 1, false)]),
        Step::Classify(0, false),
        Step::Undo,
        Step::Replace(0, 0),
        Step::Redo,
    ])
    .unwrap();
}

/// The undo of a classification is undone after the provider corrected another purchase onto the same copy, which carried that purchase's category over: the carried category stays, and the copy is reported as left.
#[test]
fn every_order_leaves_the_category_a_correction_carried_over_since_when_an_undo_is_undone() {
    every_order(vec![
        Step::Sync(vec![(0, 1, false)]),
        Step::Import(vec![(1, 1)]),
        Step::Classify(0, false),
        Step::Classify(0, false),
        Step::Undo,
        Step::Modify(0, (1, 1), None),
        Step::Redo,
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

/// Two purchases of $1.00, the bank connected again, and one of the two reported again: the bank corrects that one to $1.01 and back. The removed connection's report of it goes along both times, so the total is that of two purchases after every step (ADR-0006 decision 14).
#[test]
fn a_purchase_corrected_and_corrected_back_after_a_new_connection_keeps_the_total_of_both_purchases()
 {
    let setup = setup();
    let bank = setup.bank();
    setup.sync(
        &bank,
        vec![
            provider("p-0", 100, "2026-12-01", "SHOP", false),
            provider("p-1", 100, "2026-12-01", "SHOP", false),
        ],
    );
    assert_eq!(setup.counted(), (2, 200));
    let bank = setup.reconnect(&bank, "item-2");
    assert_eq!(setup.counted(), (2, 200));
    setup.sync(
        &bank,
        vec![provider("p-2", 100, "2026-12-01", "SHOP", false)],
    );
    assert_eq!(setup.counted(), (2, 200));

    for (amount, total) in [(101, 201), (100, 200)] {
        setup.provider_changes(
            &bank,
            vec![],
            vec![provider("p-2", amount, "2026-12-01", "SHOP", false)],
            &[],
        );
        assert_eq!(setup.counted(), (2, total));
    }
}

/// Two purchases of $1.00, the bank connected again, and one of the two reported again: the bank removes that one and sends it again. The removed connection's report of it ends and comes back with it (ADR-0006 decision 14).
#[test]
fn a_purchase_removed_and_sent_again_after_a_new_connection_keeps_the_total_of_both_purchases() {
    let setup = setup();
    let bank = setup.bank();
    setup.sync(
        &bank,
        vec![
            provider("p-0", 100, "2026-12-01", "SHOP", false),
            provider("p-1", 100, "2026-12-01", "SHOP", false),
        ],
    );
    assert_eq!(setup.counted(), (2, 200));
    let bank = setup.reconnect(&bank, "item-2");
    assert_eq!(setup.counted(), (2, 200));
    let again = || provider("p-2", 100, "2026-12-01", "SHOP", false);
    setup.sync(&bank, vec![again()]);
    assert_eq!(setup.counted(), (2, 200));

    setup.provider_update(&bank, vec![], &["p-2"]);
    assert_eq!(setup.counted(), (1, 100));

    setup.resend(&bank, again());
    assert_eq!(setup.counted(), (2, 200));
}

/// A correction takes the older reports of the purchase along at the corrected facts, so the removed connection still reports two equal purchases (ADR-0006 decision 14).
#[test]
fn every_order_corrects_the_reports_of_a_removed_connection_along_with_the_purchase() {
    every_order(vec![
        Step::Sync(vec![(0, 1, false), (0, 1, false)]),
        Step::Reconnect,
        Step::Sync(vec![(0, 1, false)]),
        Step::Modify(0, (1, 1), None),
        Step::Modify(0, (0, 1), None),
    ])
    .unwrap();
}

/// The bank corrects a purchase that a removed connection reported too: both reports move to the corrected purchase (ADR-0006 decision 14).
#[test]
fn every_order_moves_a_removed_connection_s_report_to_the_corrected_purchase() {
    every_order(vec![
        Step::Sync(vec![(0, 1, false)]),
        Step::Reconnect,
        Step::Sync(vec![(0, 1, false)]),
        Step::Modify(0, (1, 2), None),
    ])
    .unwrap();
}

/// A correction makes two purchases of the connection equal while a file reports one and a removed connection the corrected one: two are counted, and one after the bank removes the other (ADR-0006 decision 14).
#[test]
fn every_order_corrects_a_purchase_to_equal_one_that_a_file_reports() {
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

/// The bank corrects one purchase to equal another that only the removed connection reports: that connection then reports two equal purchases, and both stay counted (ADR-0006 decision 14).
#[test]
fn every_order_corrects_a_purchase_to_equal_one_that_only_a_removed_connection_reports() {
    every_order(vec![
        Step::Sync(vec![(0, 1, false), (1, 2, false)]),
        Step::Reconnect,
        Step::Sync(vec![(0, 1, false)]),
        Step::Modify(0, (1, 2), None),
    ])
    .unwrap();
}

/// A purchase of $5.00 and one of $6.00, the bank connected again, and the first reported again: the bank corrects that one to $6.00. The identifier the new connection keeps is the first purchase, now changed, and the other one is still there, so both stay counted (ADR-0006 decision 6). They stay two when the new connection then reports the other one itself.
#[test]
fn a_purchase_corrected_to_equal_another_of_the_removed_connection_leaves_both_counted() {
    let setup = setup();
    let bank = setup.bank();
    let sent = |identifier: &str, amount| provider(identifier, amount, "2026-12-01", "SHOP", false);
    setup.sync(&bank, vec![sent("p-0", 500), sent("p-1", 600)]);
    assert_eq!(setup.counted(), (2, 1100));
    let bank = setup.reconnect(&bank, "item-2");
    setup.sync(&bank, vec![sent("p-2", 500)]);
    assert_eq!(setup.counted(), (2, 1100), "p-2 is the purchase of p-0");

    setup.provider_changes(&bank, vec![], vec![sent("p-2", 600)], &[]);
    assert_eq!(
        setup.counted(),
        (2, 1200),
        "p-2 changed, p-1 is still there"
    );

    setup.sync(&bank, vec![sent("p-3", 600)]);
    assert_eq!(setup.counted(), (2, 1200), "p-3 is the purchase of p-1");
}

/// Both connections report the same two purchases, and the bank corrects one to equal the other: each connection then reports two equal purchases, and two are counted (ADR-0006 decision 6).
#[test]
fn every_order_corrects_a_purchase_to_equal_one_that_both_connections_report() {
    every_order(vec![
        Step::Sync(vec![(0, 1, false), (1, 2, false)]),
        Step::Reconnect,
        Step::Sync(vec![(0, 1, false), (1, 2, false)]),
        Step::Modify(0, (1, 2), None),
    ])
    .unwrap();
}

/// The bank corrects one purchase to equal two others that only the removed connection reports: that connection then reports three equal purchases, and all three stay counted (ADR-0006 decision 14).
#[test]
fn every_order_corrects_a_purchase_to_equal_two_that_only_a_removed_connection_reports() {
    every_order(vec![
        Step::Sync(vec![(1, 2, false), (0, 1, false), (0, 1, false)]),
        Step::Sync(vec![]),
        Step::Reconnect,
        Step::Sync(vec![(1, 2, false)]),
        Step::Modify(0, (0, 1), None),
    ])
    .unwrap();
}

/// A purchase the bank removed and sends again brings back the older reports that ended with it, so the removed connection reports two equal purchases again (ADR-0006 decision 14).
#[test]
fn every_order_brings_back_the_reports_of_a_removed_connection_with_a_purchase_sent_again() {
    every_order(vec![
        Step::Sync(vec![(0, 1, false), (0, 1, false)]),
        Step::Reconnect,
        Step::Sync(vec![(0, 1, false)]),
        Step::Remove(0),
        Step::Resend(0),
    ])
    .unwrap();
}

/// The account's feed is replaced on the same connection: the ended feed still reports one of two equal purchases and the new feed one, so the exclusion of the file that reports both leaves one counted (issue #410).
#[test]
fn every_order_settles_two_feeds_of_one_connection_when_the_file_of_both_purchases_is_excluded() {
    every_order(vec![
        Step::Sync(vec![(0, 1, false), (0, 1, false)]),
        Step::Import(vec![(0, 1), (0, 1)]),
        Step::ReplaceFeed,
        Step::Sync(vec![(0, 1, false)]),
        Step::Classify(0, false),
        Step::Remove(0),
        Step::Exclude(0),
        Step::Include(0),
    ])
    .unwrap();
}

/// The steps after which a purchase nobody sorted stands on a transaction with the category of a withdrawn one: the bank changes it until it equals that one (issue #649).
fn unsorted_in_the_place_of_a_sorted_one() -> Vec<Step> {
    vec![
        Step::Sync(vec![(1, 1, false)]),
        Step::Reconnect,
        Step::Sync(vec![(1, 1, false), (0, 1, false)]),
        Step::Classify(1, false),
        Step::Remove(1),
        Step::Modify(0, (0, 1), None),
    ]
}

/// A purchase nobody sorted takes the place of a withdrawn one with a category, by a change of the bank or because a copy was counted too often, and a correction of its account parts the two: it has no category then, as before (ADR-0006 decision 14, issue #649).
#[test]
fn every_order_parts_a_purchase_nobody_sorted_from_the_withdrawn_one_whose_place_it_took() {
    let mut changed_by_the_bank = unsorted_in_the_place_of_a_sorted_one();
    changed_by_the_bank.push(Step::CorrectAccount(1));
    let moved_from_a_copy = vec![
        Step::Import(vec![(0, 1)]),
        Step::Sync(vec![(0, 1, false), (0, 1, false)]),
        Step::Classify(0, false),
        Step::Remove(0),
        Step::Exclude(0),
        Step::CorrectAccount(0),
    ];
    // The bank gives the purchase a new identifier after it took the place.
    let mut replaced = moved_from_a_copy.clone();
    replaced.insert(4, Step::Replace(0, 0));
    for steps in [changed_by_the_bank, moved_from_a_copy, replaced] {
        every_order(steps).unwrap();
    }
}

/// The category that was set on a purchase itself goes with it when its account is corrected (ADR-0006 decision 14). Without a fault the checks pass, and they fail when the corrected purchase has lost that category: one set after the purchase took the place of a withdrawn one, and one it had from its arrival (issue #649).
#[test]
fn every_order_sees_that_a_correction_lost_a_category_set_on_the_purchase_itself() {
    let mut sorted_in_its_place = unsorted_in_the_place_of_a_sorted_one();
    sorted_in_its_place.extend([Step::Correct(0), Step::CorrectAccount(1)]);
    let had_from_its_arrival = vec![
        Step::Import(vec![(0, 1)]),
        Step::Classify(0, false),
        Step::Sync(vec![(0, 1, false)]),
        Step::Exclude(0),
        Step::CorrectAccount(0),
    ];
    for steps in [sorted_in_its_place, had_from_its_arrival] {
        every_order(steps.clone()).unwrap();
        let lost = |conn: &rusqlite::Connection| {
            // The corrected purchase is in the newest account.
            conn.execute(
                "UPDATE transactions SET category_id = NULL, category_set_by_batch_id = NULL, category_set_by_rule_id = NULL
                 WHERE account_id = (SELECT max(id) FROM accounts)",
                [],
            )
            .unwrap();
        };
        let error = every_order_where_a_correction_also(lost, steps).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("started being counted with no category while"),
            "{error}"
        );
    }
}

/// The new feed's removal, return and correction of a purchase each take the ended feed's report of it along, and an ended feed's removal ends only its own report (ADR-0006 decision 14).
#[test]
fn every_order_takes_an_ended_feed_s_report_along_with_the_purchase() {
    let start = [
        Step::Sync(vec![(0, 1, false), (0, 1, false)]),
        Step::ReplaceFeed,
        Step::Sync(vec![(0, 1, false)]),
    ];
    for steps in [
        vec![Step::Remove(2), Step::Resend(0)],
        vec![Step::Modify(0, (1, 1), None), Step::Modify(0, (0, 1), None)],
        vec![Step::Remove(0), Step::Remove(1), Step::Resend(0)],
    ] {
        every_order(start.iter().cloned().chain(steps).collect()).unwrap();
    }
}

/// The bank once its connection was removed and made again, or, without a `new_connection`, once the provider gave the account a new identifier on the connection it has. Returns it with the account's identifier.
fn reporting_anew(setup: &Setup, bank: Bank, new_connection: bool) -> (Bank, &'static str) {
    if new_connection {
        (setup.reconnect(&bank, "item-2"), "acct-1")
    } else {
        setup.start_feed(&bank, "acct-2");
        (bank, "acct-2")
    }
}

/// Two files report two purchases and one of them, and the bank reports one, which the exclusion of the first file moves to the copy of the second. The bank then reports that purchase anew, on the copy that holds its older report. The undo of the exclusion leaves both reports on that copy, so the bank's correction or removal of the purchase takes both along, and without the files the total is that of the bank alone (ADR-0006 decision 17).
#[test]
fn the_undo_of_an_exclusion_leaves_a_link_whose_purchase_the_bank_reported_anew_since() {
    for (new_connection, corrected) in [(true, true), (true, false), (false, true), (false, false)]
    {
        let setup = setup();
        let bank = setup.bank();
        let ([two, one], ..) = two_files_and_a_feed_left_on_the_second_copy(&setup, &bank);
        let exclusion = accepted_exclusion(&setup, two);
        let (bank, account) = reporting_anew(&setup, bank, new_connection);
        let sent = |amount| crate::plaid::Transaction {
            account_id: account.to_owned(),
            ..provider("p-3", amount, "2026-12-01", "BUS", false)
        };
        setup.sync(&bank, vec![sent(450)]);
        let mut seen = vec![setup.counted()];

        setup.undo_exclusion(exclusion).unwrap();

        let undone = each_copy(&setup);
        let again = accepted_exclusion(&setup, two);
        seen.push(setup.counted());
        setup.undo_exclusion(again).unwrap();
        assert_eq!(each_copy(&setup), undone);
        if corrected {
            setup.provider_changes(&bank, vec![], vec![sent(460)], &[]);
        } else {
            setup.provider_update(&bank, vec![], &["p-3"]);
        }
        seen.push(setup.counted());
        accepted_exclusion(&setup, two);
        accepted_exclusion(&setup, one);
        seen.push(setup.counted());
        let [changed, alone] = if corrected {
            [(3, 1360), (1, 460)]
        } else {
            [(2, 900), (0, 0)]
        };
        assert_eq!(
            (undone, seen),
            (
                (
                    named(&[(1, "p-2"), (1, "p-3")]),
                    vec![None, Some(1)],
                    (2, 900)
                ),
                vec![(1, 450), (1, 450), changed, alone]
            ),
            "new connection {new_connection}, corrected {corrected}"
        );
    }
}

/// A file reports three purchases of 4.50 and a second file one of them. The bank reports all three, then withdraws the one on the first copy, which both files report. Returns the files.
fn two_files_and_a_feed_left_on_two_copies(setup: &Setup, bank: &Bank) -> [ImportId; 2] {
    let files = [3, 1].map(|rows| equal_rows(setup, bank, rows));
    setup.sync(bank, equal_purchases("acct-1", &["p-1", "p-2", "p-3"]));
    setup.provider_update(bank, vec![], &["p-1"]);
    assert_eq!(
        (sorted_live_links(setup), setup.counted()),
        (named(&[(2, "p-2"), (3, "p-3")]), (3, 1350))
    );
    files
}

/// The bank reports two equal purchases anew while the first file is excluded, one on the copy that the exclusion moved a link to. After the undo each still has its older report, so when the bank corrects one of them, both purchases stay counted without the files, each once.
#[test]
fn two_equal_purchases_the_bank_reported_anew_stay_two_after_the_undo_of_an_exclusion() {
    for new_connection in [true, false] {
        let setup = setup();
        let bank = setup.bank();
        let files = two_files_and_a_feed_left_on_two_copies(&setup, &bank);
        let exclusion = accepted_exclusion(&setup, files[0]);
        let (bank, account) = reporting_anew(&setup, bank, new_connection);
        setup.sync(&bank, equal_purchases(account, &["q-2", "q-3"]));
        let mut seen = vec![setup.counted()];

        setup.undo_exclusion(exclusion).unwrap();

        seen.push(setup.counted());
        let links = sorted_live_links(&setup);
        let corrected = crate::plaid::Transaction {
            account_id: account.to_owned(),
            ..provider("q-2", 460, "2026-12-01", "BUS", false)
        };
        setup.provider_changes(&bank, vec![], vec![corrected], &[]);
        seen.push(setup.counted());
        for file in files {
            accepted_exclusion(&setup, file);
        }
        seen.push(setup.counted());
        assert_eq!(
            (links, seen),
            (
                named(&[(1, "p-3"), (1, "q-2"), (2, "p-2"), (2, "q-3")]),
                vec![(2, 900), (3, 1350), (4, 1810), (2, 910)]
            ),
            "new connection {new_connection}"
        );
    }
}

/// Two files report two purchases and one of them, on the first copy, and the bank reports the other. The bank reports that purchase anew at 4.60 and corrects it to 4.50. It settles on the copy that holds its older report, not on the one that only the files report, so its removal ends both reports, before or after the files are excluded (ADR-0006 decision 11).
#[test]
fn a_purchase_the_bank_corrects_back_settles_with_its_older_report() {
    for (new_connection, withdrawn_first) in
        [(true, true), (true, false), (false, true), (false, false)]
    {
        let setup = setup();
        let bank = setup.bank();
        let ([two, one], ..) = two_files_and_a_feed_left_on_the_second_copy(&setup, &bank);
        let (bank, account) = reporting_anew(&setup, bank, new_connection);
        let sent = |amount| crate::plaid::Transaction {
            account_id: account.to_owned(),
            ..provider("p-3", amount, "2026-12-01", "BUS", false)
        };
        setup.sync(&bank, vec![sent(460)]);
        let mut seen = vec![setup.counted()];

        setup.provider_changes(&bank, vec![], vec![sent(450)], &[]);

        seen.push(setup.counted());
        let links = sorted_live_links(&setup);
        if withdrawn_first {
            setup.provider_update(&bank, vec![], &["p-3"]);
            seen.push(setup.counted());
        }
        accepted_exclusion(&setup, two);
        accepted_exclusion(&setup, one);
        if !withdrawn_first {
            seen.push(setup.counted());
            setup.provider_update(&bank, vec![], &["p-3"]);
        }
        seen.push(setup.counted());
        let between = if withdrawn_first { (2, 900) } else { (1, 450) };
        assert_eq!(
            (links, seen),
            (
                named(&[(2, "p-2"), (2, "p-3")]),
                vec![(3, 1360), (2, 900), between, (0, 0)]
            ),
            "new connection {new_connection}, withdrawn first {withdrawn_first}"
        );
    }
}

/// The bank reports two equal purchases anew at 4.60 and corrects them to 4.50 one after the other. Two copies hold an older report and as many live sources as the copy that only the files report. Each purchase settles on one of those two, so without the files both are counted, and none once the bank withdraws them.
#[test]
fn two_equal_purchases_the_bank_corrects_back_settle_each_with_an_older_report() {
    for new_connection in [true, false] {
        let setup = setup();
        let bank = setup.bank();
        let files = two_files_and_a_feed_left_on_two_copies(&setup, &bank);
        let (bank, account) = reporting_anew(&setup, bank, new_connection);
        let sent = |identifier, amount| crate::plaid::Transaction {
            account_id: account.to_owned(),
            ..provider(identifier, amount, "2026-12-01", "BUS", false)
        };
        setup.sync(&bank, vec![sent("q-2", 460), sent("q-3", 460)]);
        let mut seen = vec![setup.counted()];

        for identifier in ["q-2", "q-3"] {
            setup.provider_changes(&bank, vec![], vec![sent(identifier, 450)], &[]);
            seen.push(setup.counted());
        }

        let links = sorted_live_links(&setup);
        for file in files {
            accepted_exclusion(&setup, file);
        }
        seen.push(setup.counted());
        for identifier in ["q-2", "q-3"] {
            setup.provider_update(&bank, vec![], &[identifier]);
            seen.push(setup.counted());
        }
        assert_eq!(
            (links, seen),
            (
                named(&[(2, "p-2"), (2, "q-2"), (3, "p-3"), (3, "q-3")]),
                vec![(5, 2270), (4, 1810), (3, 1350), (2, 900), (1, 450), (0, 0)]
            ),
            "new connection {new_connection}"
        );
    }
}

/// One provider transaction of the property test: its identifier, its (amount, day), whether it is posted, whether the provider still reports it, and the number of the feed that sent it, counted from 0.
type Provided = (String, (i64, u8), bool, bool, usize);

/// One feed of the property test: its connection, the provider's identifier for the account on it, and the stored account it belongs to.
type TestFeed = (crate::storage::ConnectionId, String, AccountId);

/// The transaction that `feed` sends under `identifier` for `key`, an (amount, day), pending or posted.
fn sent_from(
    feed: &TestFeed,
    identifier: &str,
    (amount, day): (i64, u8),
    pending: bool,
) -> crate::plaid::Transaction {
    crate::plaid::Transaction {
        account_id: feed.1.clone(),
        ..provider(
            identifier,
            100 + amount,
            &format!("2026-12-0{day}"),
            "SHOP",
            pending,
        )
    }
}

/// The identifiers of the older reports of the purchase that `feed` links live under `identifier`: the live links to its transaction from a removed connection, or from an ended feed of the same connection. A removal by `feed` ends them too, and a correction takes them along (ADR-0006 decision 14, ADR-0013 decision 13).
fn older_reports(conn: &rusqlite::Connection, feed: &TestFeed, identifier: &str) -> Vec<String> {
    let mut statement = conn
        .prepare(
            "SELECT old.source_identifier FROM transaction_links AS own
             JOIN transaction_links AS old ON old.transaction_id = own.transaction_id
             JOIN provider_connections ON provider_connections.id = old.provider_connection_id
             WHERE own.provider_connection_id = ?1 AND own.provider_account = ?2 AND own.source_identifier = ?3
                 AND own.removed_at IS NULL AND old.removed_at IS NULL
                 AND (provider_connections.removed_at IS NOT NULL
                     OR (old.provider_connection_id = ?1 AND old.provider_account <> ?2))",
        )
        .unwrap();
    statement
        .query_map(rusqlite::params![feed.0.0, feed.1, identifier], |row| {
            row.get(0)
        })
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

/// Sets whether each transaction of `provided` sent under one of `identifiers` is reported.
fn set_reported(provided: &mut [Provided], identifiers: &[String], reported: bool) {
    for transaction in provided {
        if identifiers.contains(&transaction.0) {
            transaction.3 = reported;
        }
    }
}

/// Brings `provided` up to date after a correction said the reports of several feeds again. Which equal purchase an older report is of can come out otherwise then, so the links say it, within what the feeds allow. A report that no later feed of its account can have changed stands as its own feed left it, the last (amount, day) of `stood_at`. Every other one stands at one of `can_stand_at`, and of each feed no more reports ended than later feeds of its account removed: `removed_itself` holds the places of those purchases.
fn reported_after_a_correction(
    conn: &rusqlite::Connection,
    provided: &mut [Provided],
    feeds: &[TestFeed],
    can_stand_at: &[std::collections::BTreeSet<(i64, u8)>],
    stood_at: &[Vec<(i64, u8)>],
    removed_itself: &std::collections::BTreeSet<usize>,
) -> Result<(), TestCaseError> {
    let mut ended = std::collections::BTreeMap::<(usize, (i64, u8)), Vec<usize>>::new();
    for (place, (identifier, key, posted, reported, number)) in provided.iter_mut().enumerate() {
        if !*posted || removed_itself.contains(&place) {
            continue;
        }
        let (connection, provider_account, account) = &feeds[*number];
        let mut statement = conn
            .prepare(
                "SELECT transactions.amount, transactions.posted_date, transactions.account_id
                 FROM live_transaction_links AS links
                     JOIN transactions ON transactions.id = links.transaction_id
                 WHERE links.provider_connection_id = ?1 AND links.provider_account = ?2 AND links.source_identifier = ?3",
            )
            .unwrap();
        let held: Vec<((i64, u8), i64)> = statement
            .query_map(
                rusqlite::params![connection.0, provider_account, *identifier],
                |row| {
                    let posted: String = row.get(1)?;
                    let key = (row.get::<_, i64>(0)? - 100, posted[8..].parse().unwrap());
                    Ok((key, row.get(2)?))
                },
            )
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        prop_assert!(
            held.len() <= 1,
            "{} has {} live links",
            identifier,
            held.len()
        );
        *reported = !held.is_empty();
        if let Some((now, held_by)) = held.first() {
            prop_assert_eq!(*held_by, account.0, "the account of {}", identifier);
            *key = *now;
        }
        let last = stood_at[place].last().unwrap();
        if feeds[*number + 1..].iter().all(|later| later.2 != *account) {
            prop_assert!(*reported, "no later feed ended {}", identifier);
            prop_assert_eq!(&*key, last, "no later feed changed {}", identifier);
        } else if *reported {
            prop_assert!(
                can_stand_at[place].contains(key),
                "{} stands at {:?}, which no feed gave it",
                identifier,
                key
            );
        } else {
            ended.entry((*number, *last)).or_default().push(place);
        }
    }
    for ((number, key), places) in ended {
        let removed = removed_itself
            .iter()
            .filter(|later| {
                let feed = provided[**later].4;
                provided[**later].2
                    && feed > number
                    && feeds[feed].2 == feeds[number].2
                    && places.iter().any(|place| {
                        stood_at[**later]
                            .iter()
                            .any(|key| can_stand_at[*place].contains(key))
                    })
            })
            .count();
        prop_assert!(
            places.len() <= removed,
            "{} purchases {:?} of feed {} ended, where later feeds of its account removed {}",
            places.len(),
            key,
            number,
            removed
        );
    }
    Ok(())
}

/// The places in `provided` of the transactions the feed numbered `feed` sent.
fn sent_by(provided: &[Provided], feed: usize) -> Vec<usize> {
    (0..provided.len())
        .filter(|place| provided[*place].4 == feed)
        .collect()
}

/// The provider's links, as [`provider_links_on`] reads them.
type ProviderLinks = [(i64, String, bool)];

/// The place in `links` of the provider's report under `identifier`: its live link, or else its last one.
fn place_of<'a>(links: &'a ProviderLinks, identifier: &str) -> Option<&'a (i64, String, bool)> {
    let mut own = links.iter().filter(|(_, name, _)| name == identifier);
    own.clone().find(|(_, _, live)| *live).or(own.next_back())
}

/// Whose purchase a category was set on: the one a provider reports under an identifier, or the one a file reports on a transaction.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Sorted {
    Provider(String),
    File(i64),
}

/// The categories set on each purchase, read from the steps and not from the engine's own notes, so that they can judge what a correction does with them (ADR-0006 decision 14).
#[derive(Default)]
struct SetOn(std::collections::BTreeMap<Sorted, Vec<Held>>);

impl SetOn {
    /// Notes what a step set that is not a correction of an account, by the provider's links and the categories before and after it.
    fn note(
        &mut self,
        (links_before, links): (&ProviderLinks, &ProviderLinks),
        (before, after): (&Categories, &Categories),
    ) {
        // A purchase that arrives on a transaction, new or sent again after it was withdrawn from another one, has what that one shows, or, when it replaces one withdrawn there in the same step, what was set on that one.
        for (transaction, identifier, live) in links {
            let arrives = match place_of(links_before, identifier) {
                Some((left, _, lived)) => !lived && left != transaction,
                None => true,
            };
            if !live || !arrives {
                continue;
            }
            let replaced = links_before.iter().rfind(|(on, name, lived)| {
                *lived && on == transaction && place_of(links, name).is_some_and(|(.., live)| !live)
            });
            let set = if let Some((_, name, _)) = replaced {
                self.0.get(&Sorted::Provider(name.clone())).cloned()
            } else {
                let shown = before.get(transaction).filter(|held| held.0.is_some());
                shown.map(|held| vec![*held])
            };
            self.0.insert(
                Sorted::Provider(identifier.clone()),
                set.unwrap_or_default(),
            );
        }
        for (transaction, held) in after {
            if held.0.is_none() || before.get(transaction) == Some(held) {
                continue;
            }
            // A withdrawn purchase is still where it was reported last.
            let reported = links.iter().filter(|(on, name, _)| {
                on == transaction && place_of(links, name).is_some_and(|(now, ..)| now == on)
            });
            let there: Vec<Sorted> = reported
                .map(|(_, name, _)| Sorted::Provider(name.clone()))
                .chain([Sorted::File(*transaction)])
                .collect();
            // One of them brought the category, or an undo gives it back to it: it is not set on the others.
            let known = |sorted| self.0.get(sorted).is_some_and(|set| set.contains(held));
            if !there.iter().any(known) {
                for sorted in there {
                    self.0.entry(sorted).or_default().push(*held);
                }
            }
        }
    }

    /// Whether a category was set on the purchase that a provider reports under `identifier`, and the batch that set it is not one of the `undone` ones.
    fn holds(
        &self,
        identifier: &str,
        undone: &std::collections::BTreeSet<crate::storage::BatchId>,
    ) -> bool {
        let set = self.0.get(&Sorted::Provider(identifier.to_owned()));
        set.into_iter()
            .flatten()
            .any(|(_, batch, _)| batch.is_none_or(|batch| !undone.contains(&batch)))
    }
}

/// Applies `steps` in order. After each step, for each account, amount and date, exactly as many transactions are counted as the live source of that account that reports the most of them, so two real purchases stay two and one purchase is never counted twice (ADR-0006 decisions 6, 11 and 13); no exclusion is refused (ADR-0006 decision 17), and an undo the engine refuses changes nothing, and its hint counts each purchase as often (ADR-0006 decision 13); a provider's correction of a transaction another source links never rewrites it, so every other source's report stays as it was, except the older reports of the same purchase, by a removed connection or an ended feed, which go along at the corrected facts, and a correction rewrites only a transaction no other source links (ADR-0006 decision 14); and the pending line holds exactly the pending transactions a connection not removed still reports (ADR-0013 decision 13). For the link a correction moves off a transaction another source links, the transaction it lands on keeps its own category if it has one; otherwise it takes the category the transaction the link left held before the update (ADR-0006 decision 14). A transaction any other link of the provider moved to in the step keeps its own category, or else, when the copy it moved from is no longer counted, holds the one that copy ends the update with; no step stops counting a transaction with a category while it starts counting one with none of the same amount and day, except a correction of an account that moves only purchases no category was set on (ADR-0006 decision 14); and no transaction holds a category set by an undone batch (ADR-0006 decisions 6 and 11, ADR-0023 decision 28, ADR-0003 decision 5). A purchase the feed removes takes its older reports along, and one it sends again brings them back (ADR-0006 decision 14). The count also keeps within the bounds of [`check_bounds`], which do not depend on the engine's links as the exact count does: which older reports belong to a purchase is read from them. No pending transaction has a link from a file. Returns whether an exclusion moved a link that its undo moved back.
fn every_order(steps: Vec<Step>) -> Result<bool, TestCaseError> {
    every_order_where_a_correction_also(|_| {}, steps)
}

/// [`every_order`], with `fault` applied to the data after each correction of an account and before the checks of that step. A test shows with it that the checks see the fault.
fn every_order_where_a_correction_also(
    fault: impl Fn(&rusqlite::Connection),
    steps: Vec<Step>,
) -> Result<bool, TestCaseError> {
    let mut moved_back = false;
    let setup = setup();
    let mut bank = setup.bank();
    let key = agent_key(&setup.path);
    // Every look at the data between the steps: opening a connection reads the whole schema again.
    let conn = rusqlite::Connection::open(&setup.path).unwrap();
    let mut provided: Vec<Provided> = Vec::new();
    // The number of the account's feed, the newest one.
    let mut current = 0;
    // Each import, what it reports, whether it is live, and the rows it was made of.
    let mut imports: Vec<Import> = Vec::new();
    // The agent's classify, correct, and redo batches not undone, oldest first.
    let mut classified: Vec<crate::storage::BatchId> = Vec::new();
    // The agent's undo batches not undone since the last classify or correct, oldest first.
    let mut undos: Vec<crate::storage::BatchId> = Vec::new();
    // Each exclusion not undone yet, with the place of its import.
    let mut exclusions: Vec<(crate::storage::BatchId, usize)> = Vec::new();
    // Each feed, by its number.
    let mut feeds: Vec<TestFeed> = vec![(bank.connection, "acct-1".to_owned(), bank.account)];
    crate::storage::testing::journal_feed(&setup.path, bank.account, bank.connection, "acct-1");
    // The stored accounts the bank's account can belong to.
    let mut accounts = vec![bank.account];
    // Whether the owner corrected the account of a feed.
    let mut account_corrected = false;
    // Whether a live connection got another identifier for its account.
    let mut identifier_replaced = false;
    // Every (amount, day) the feed itself gave each purchase, by the purchase's place, the last one last.
    let mut stood_at: Vec<Vec<(i64, u8)>> = Vec::new();
    // The older reports that ended when the feed removed a purchase, by the purchase's place, until it is sent again.
    let mut ended_along: std::collections::BTreeMap<usize, Vec<String>> =
        std::collections::BTreeMap::new();
    // For [`check_bounds`], by the place of each purchase: every (amount, day) its report can stand at, and whether the provider removed it by its own identifier.
    let mut can_stand_at: Vec<std::collections::BTreeSet<(i64, u8)>> = Vec::new();
    let mut removed_itself: std::collections::BTreeSet<usize> = std::collections::BTreeSet::new();
    let mut rule_made = false;
    let mut set_on = SetOn::default();
    // The exclusions since the last other step, each with the state before it.
    let mut standing: Vec<(crate::storage::BatchId, CountedState)> = Vec::new();
    for (done, step) in steps.into_iter().enumerate() {
        // Each update has its own time, by which a purchase sent again finds the reports that ended with it.
        setup
            .clock
            .set(now() + jiff::SignedDuration::from_secs(i64::try_from(done).unwrap()));
        // Only a removal, a match again, or an import excluded or included again moves a provider's link, and only these steps do those.
        let removes = matches!(
            step,
            Step::Remove(_)
                | Step::Replace(..)
                | Step::Exclude(_)
                | Step::Include(_)
                | Step::Modify(..)
        );
        let correcting = matches!(step, Step::CorrectAccount(_));
        let reports_before = provider_links_on(&conn);
        let links_before = reports_before.len();
        let categories_before = categories_on(&conn);
        let counted_before = counted_by_id(&conn);
        // What the sources report and the owner's steps stand for before this step, for the hint of a refusal.
        if !matches!(step, Step::Exclude(_)) {
            standing.clear();
        }
        let model_before = Model::of(&provided, &feeds, &imports, &exclusions);
        // The identifiers of the purchase a provider update corrects in this step, its own first, then its older reports', the transaction it is on, and the links other sources have to that one before the update.
        let mut corrected: Option<(Vec<String>, i64, std::collections::BTreeSet<i64>)> = None;
        match step {
            Step::Sync(added) => {
                let added: Vec<_> = added
                    .into_iter()
                    .map(|(amount, day, pending)| {
                        let id = format!("p-{}", provided.len());
                        provided.push((id.clone(), (amount, day), !pending, true, current));
                        can_stand_at.push([(amount, day)].into());
                        stood_at.push(vec![(amount, day)]);
                        sent_from(&feeds[current], &id, (amount, day), pending)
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
                let sent: Vec<usize> = (0..provided.len())
                    .filter(|place| {
                        let feed = provided[*place].4;
                        feed == current || (feeds[feed].0 == bank.connection && provided[*place].3)
                    })
                    .collect();
                if !sent.is_empty() {
                    let place = sent[chosen % sent.len()];
                    let removed = provided[place].0.clone();
                    // An ended feed's removal ends only its own report.
                    if provided[place].3 && provided[place].4 == current {
                        let ended = older_reports(&conn, &feeds[current], &removed);
                        set_reported(&mut provided, &ended, false);
                        ended_along.insert(place, ended);
                    }
                    setup.provider_update(&bank, vec![], &[removed.as_str()]);
                    provided[place].3 = false;
                    removed_itself.insert(place);
                }
            }
            Step::Resend(chosen) => {
                let sent = sent_by(&provided, current);
                if !sent.is_empty() {
                    let place = sent[chosen % sent.len()];
                    let (identifier, key, posted, ..) = provided[place].clone();
                    setup.resend(&bank, sent_from(&feeds[current], &identifier, key, !posted));
                    provided[place].3 = true;
                    removed_itself.remove(&place);
                    let returned = ended_along.remove(&place).unwrap_or_default();
                    set_reported(&mut provided, &returned, true);
                    if account_corrected {
                        reported_after_a_correction(
                            &conn,
                            &mut provided,
                            &feeds,
                            &can_stand_at,
                            &stood_at,
                            &removed_itself,
                        )?;
                    }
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
                    let key = provided[place].1;
                    let ended = older_reports(&conn, &feeds[current], &old);
                    provided[place].3 = false;
                    let id = format!("p-{}", provided.len());
                    provided.push((id.clone(), key, true, true, current));
                    can_stand_at.push([key].into());
                    stood_at.push(vec![key]);
                    removed_itself.insert(place);
                    let mut sent = sent_from(&feeds[current], &id, key, false);
                    sent.pending_transaction_id = pending_id;
                    setup.provider_update(&bank, vec![sent], &[old.as_str()]);
                    set_reported(&mut provided, &ended, false);
                    ended_along.insert(place, ended);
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
                    let before = counted_state_on(&conn);
                    let links = live_provider_links(&setup);
                    // The rows of equal purchases of every file match the same copies first, so the provider's links can always settle and no exclusion is refused (ADR-0006 decision 17).
                    let excluded = setup.exclude(import.0).map_err(|error| {
                        TestCaseError::fail(format!("step {done} was refused: {error:?}"))
                    })?;
                    if let (Some(batch), true) = excluded {
                        standing.push((batch, before));
                        undo_gives_back(&conn, &standing)?;
                        // Each undo just gave back the links as they were before the exclusion.
                        moved_back |= live_provider_links(&setup) != links;
                        exclusions.push((batch, place));
                    }
                    import.2 = false;
                }
            }
            Step::Include(chosen) => {
                if !exclusions.is_empty() {
                    let (batch, place) = exclusions[chosen % exclusions.len()];
                    let before = setup.snapshot();
                    let before_undo = BeforeUndo::read(&setup.path);
                    match setup.undo_exclusion_leaving(batch) {
                        Ok((_, left)) => {
                            assert_changed_since(&setup.path, &before_undo, batch, &left);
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
                    let identifier = provided[place].0.clone();
                    let older = older_reports(&conn, &feeds[current], &identifier);
                    let held = provider_links_on(&conn)
                        .into_iter()
                        .find(|link| link.1 == identifier && link.2)
                        .unwrap()
                        .0;
                    let others_links =
                        other_source_links(&conn, held, bank.connection, &identifier);
                    let removed_ids: Vec<String> = removed
                        .iter()
                        .map(|removed| provided[*removed].0.clone())
                        .collect();
                    let removed_refs: Vec<&str> = removed_ids.iter().map(String::as_str).collect();
                    if let Some(removed) = removed {
                        let ended = older_reports(&conn, &feeds[current], &provided[removed].0);
                        set_reported(&mut provided, &ended, false);
                        ended_along.insert(removed, ended);
                        provided[removed].3 = false;
                        removed_itself.insert(removed);
                    }
                    setup.provider_changes(
                        &bank,
                        vec![],
                        vec![sent_from(&feeds[current], &identifier, key, false)],
                        &removed_refs,
                    );
                    // The feed now reports the purchase at the corrected facts, and so do its older reports, which go along with it. Every other source's report stays as it was: a correction of a transaction another source links is the feed's removal of it and its new report of the corrected purchase (ADR-0006 decision 14).
                    let left = std::mem::replace(&mut provided[place].1, key);
                    stood_at[place].push(key);
                    for (other, keys) in can_stand_at.iter_mut().enumerate() {
                        if other == place {
                            *keys = [key].into();
                        } else if provided[other].4 != current && keys.contains(&left) {
                            keys.insert(key);
                        }
                    }
                    for transaction in &mut provided {
                        if older.contains(&transaction.0) {
                            transaction.1 = key;
                        }
                    }
                    let names = std::iter::once(identifier).chain(older).collect();
                    corrected = Some((names, held, others_links));
                }
            }
            Step::Correct(chosen) => {
                let held: Vec<(i64, i64)> = categories_on(&conn)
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
                let queue = work_queue(&conn, pending);
                if !queue.is_empty() {
                    let transaction = TransactionId(queue[chosen % queue.len()]);
                    classified.push(agent_classify(&setup, key, transaction, 1));
                    undos.clear();
                }
            }
            Step::Undo => {
                if let Some(target) = classified.pop() {
                    let (batch, undone) = agent_undo(&setup, key, target);
                    prop_assert!(undone.left.is_empty(), "{:?}", undone.left);
                    undos.push(batch.unwrap());
                }
            }
            Step::Redo => {
                if let Some(target) = undos.pop() {
                    let batch = undo_an_undo(&setup, key, target);
                    prop_assert!(batch.is_ok(), "{:?}", batch);
                    classified.extend(batch.unwrap());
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
                // The removed connection's posted transactions stay reported; its pending ones, of every feed, can never post.
                for transaction in &mut provided {
                    if !transaction.2 {
                        transaction.3 = false;
                    }
                }
                feeds.push((bank.connection, "acct-1".to_owned(), bank.account));
                current += 1;
            }
            Step::ReplaceFeed if !account_corrected => {
                identifier_replaced = true;
                let account = format!("acct-{}", feeds.len() + 1);
                setup.start_feed(&bank, &account);
                crate::storage::testing::journal_feed(
                    &setup.path,
                    bank.account,
                    bank.connection,
                    &account,
                );
                feeds.push((bank.connection, account, bank.account));
                current += 1;
            }
            Step::CorrectAccount(chosen) if !identifier_replaced => {
                let number = chosen % feeds.len();
                let (connection, provider_account, from) = feeds[number].clone();
                let to = accounts.iter().copied().find(|account| *account != from);
                // The provider names the bank of a connection at its next update.
                conn
                    .execute(
                        "UPDATE provider_connections SET provider_institution = 'bank-1' WHERE provider_institution IS NULL",
                        [],
                    )
                    .unwrap();
                let before = setup.snapshot();
                let answer = setup
                    .database
                    .write(
                        owner(Operation::CorrectAccount),
                        Mode::Save,
                        move |journal| {
                            journal.correct_account(connection, &provider_account, from, to)
                        },
                    )
                    .blocking_recv()
                    .unwrap();
                match answer {
                    Ok((batch, corrected)) => {
                        let account = corrected.account;
                        if account == from {
                            // No other source ever reported a purchase of the account, so a new account would be the same one.
                            prop_assert!(to.is_none() && batch.is_none());
                            prop_assert_eq!(feeds.len(), 1);
                            prop_assert!(imports.iter().all(|import| import.3.is_empty()));
                            prop_assert!(setup.snapshot() == before);
                        } else {
                            prop_assert!(batch.is_some(), "a new answer is journaled");
                            prop_assert_eq!(account, to.unwrap_or(account));
                            if to.is_none() {
                                accounts.push(account);
                            }
                            feeds[number].2 = account;
                            if number == current {
                                bank.account = account;
                            }
                            account_corrected = true;
                            reported_after_a_correction(
                                &conn,
                                &mut provided,
                                &feeds,
                                &can_stand_at,
                                &stood_at,
                                &removed_itself,
                            )?;
                        }
                    }
                    Err(error) => prop_assert!(false, "{error:?}"),
                }
            }
            // Until #375 no operation gives a live connection another identifier for its account. A correction after one can end a purchase that only the newer identifier withdrew, so a history has the one or the other.
            Step::CorrectAccount(_) | Step::ReplaceFeed => {}
        }
        if correcting {
            fault(&conn);
        }
        let pending_reported: Vec<(i64, u8)> = provided
            .iter()
            .filter(|transaction| !transaction.2 && transaction.3)
            .map(|transaction| transaction.1)
            .collect();
        let mut pending_line = Counts::new();
        for transaction in transactions_on(&conn) {
            let day: u8 = transaction.posted_date[8..].parse().unwrap();
            let live: bool = conn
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
        let categories_after = categories_on(&conn);
        let counted_after = counted_by_id(&conn);
        if let Some((names, held, others_links)) = &corrected {
            // A correction rewrites only a transaction no other source links, whatever the state of that link (ADR-0006 decision 14). A link this update ended does not hold it back, and one it made joined the purchase at its new facts.
            for (transaction, (key, _)) in &counted_after {
                if counted_before
                    .get(transaction)
                    .is_some_and(|(before, _)| before != key)
                {
                    prop_assert_eq!(
                        transaction,
                        held,
                        "only the corrected purchase is rewritten"
                    );
                    prop_assert!(
                        other_source_links(&conn, *transaction, bank.connection, &names[0])
                            .is_disjoint(others_links),
                        "{} was rewritten while another source links it",
                        transaction
                    );
                }
            }
        }
        let links = provider_links_on(&conn);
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
                // A link a correction moves off a transaction another source links (ADR-0006 decision 14).
                let shared = corrected.as_ref().is_some_and(|(names, _, others)| {
                    !others.is_empty() && names.contains(identifier)
                });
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
        let undone = standing_undone(&conn);
        for (transaction, (_, set_by, _)) in &categories_after {
            prop_assert!(
                !set_by.is_some_and(|batch| undone.contains(&batch)),
                "{} holds a category set by {:?}, whose undo stands",
                transaction,
                set_by
            );
        }
        // The counted copy holds the category: when a step stops counting a transaction with a category and starts counting one with none of the same amount and day, a transaction it starts counting, one for each that stopped, has that category.
        let counts_before = |transaction: &i64| {
            let before = counted_before.get(transaction);
            before.is_some_and(|before| before.1)
        };
        let with = |key: &(i64, u8), held: &Held, now: bool| {
            counted_after
                .iter()
                .filter(|(transaction, (other_key, counted))| {
                    other_key == key
                        && *counted == now
                        && counts_before(transaction) != now
                        && categories_after[*transaction] == *held
                })
                .count()
        };
        // A category belongs to the purchase it was set on, and a correction sets none (ADR-0006 decision 14).
        if !correcting {
            set_on.note(
                (&reports_before, &links),
                (&categories_before, &categories_after),
            );
        }
        // A correction can bring a report back to a transaction a file kept counted, with the category it has there. So what a correction stops counting has lost nothing when each report that was live on it now stands on a counted transaction with the same category, or is of a purchase that no category was set on, which has none once the correction parts it from the purchase that has one.
        let kept_by_a_correction = |other: &i64, held: &Held| {
            let mut reports = reports_before
                .iter()
                .filter(|(transaction, _, live)| *live && transaction == other)
                .peekable();
            correcting
                && reports.peek().is_some()
                && reports.all(|(_, identifier, _)| {
                    let kept = links.iter().any(|(now, name, live)| {
                        *live
                            && name == identifier
                            && counted_after[now].1
                            && categories_after[now] == *held
                    });
                    kept || !set_on.holds(identifier, &undone)
                })
        };
        for (transaction, (key, counted)) in &counted_after {
            if *counted && !counts_before(transaction) && categories_after[transaction].0.is_none()
            {
                let lost = counted_before.iter().find(|(other, (other_key, before))| {
                    let held = &categories_after[*other];
                    *before
                        && other_key == key
                        && !counted_after[*other].1
                        && held.0.is_some()
                        && with(key, held, false) > with(key, held, true)
                        && !kept_by_a_correction(other, held)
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
            &conn,
            &Model::of(&provided, &feeds, &imports, &exclusions),
            &format!("after step {done}"),
        )?;
        for account in &accounts {
            // No later feed changes what the newest feed of an account reports.
            let newest = feeds.iter().rposition(|feed| feed.2 == *account);
            let feed: Vec<(i64, u8)> = provided
                .iter()
                .filter(|transaction| {
                    transaction.2 && transaction.3 && Some(transaction.4) == newest
                })
                .map(|transaction| transaction.1)
                .collect();
            let older: Vec<&std::collections::BTreeSet<(i64, u8)>> = (0..provided.len())
                .filter(|place| {
                    provided[*place].2
                        && Some(provided[*place].4) != newest
                        && feeds[provided[*place].4].2 == *account
                        && !removed_itself.contains(place)
                })
                .map(|place| &can_stand_at[place])
                .collect();
            check_bounds(
                &conn,
                *account,
                &tally(&feed),
                &older,
                &imports,
                &format!("after step {done}"),
            )?;
        }
    }
    prop_assert_eq!(
            count_on(
                &conn,
                "SELECT count(*) FROM transaction_links JOIN transactions ON transactions.id = transaction_id
                 WHERE state = 'pending' AND file_import_id IS NOT NULL",
            ),
            0,
            "a pending transaction is never matched"
        );
    Ok(moved_back)
}

#[test]
fn each_match_query_reads_the_index_of_matching_across_sources() {
    let setup = setup();
    let conn = rusqlite::Connection::open(&setup.path).unwrap();
    let values: [&dyn rusqlite::ToSql; 4] = [&1, &645, &"2026-12-01", &1];
    for (query, bound) in [(super::MATCH, 4), (crate::storage::sync::MATCH, 3)] {
        let plan: Vec<String> = conn
            .prepare(&format!("EXPLAIN QUERY PLAN {query}"))
            .unwrap()
            .query_map(&values[..bound], |row| row.get(3))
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

#[test]
fn a_file_s_two_purchases_a_second_file_s_copy_of_one_and_a_provider_step_count_each_purchase_once_in_every_order()
 {
    let mut wrong = Vec::new();
    for provider_step in [ProviderStep::Corrects, ProviderStep::Resends] {
        for order in every_two_rows_order() {
            let setup = setup();
            let bank = setup.bank();
            setup.sync(
                &bank,
                vec![provider("p-1", 400, "2026-12-01", "BUS", false)],
            );
            let file = two_file_purchases_at_450(&setup, &bank);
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

/// #212, ADR-0006 decision 13: the provider corrects its copy onto the amount and day of a file's row while the file is excluded. The undo of the exclusion is accepted, and the purchase is counted once.
#[test]
fn every_order_counts_a_file_s_row_once_when_the_provider_corrected_its_copy_onto_it_while_the_file_was_excluded()
 {
    every_order(vec![
        Step::Sync(vec![(0, 1, false)]),
        Step::Import(vec![(1, 1)]),
        Step::Exclude(0),
        Step::Modify(0, (1, 1), None),
        Step::Include(0),
    ])
    .unwrap();
}

#[test]
fn a_file_links_the_copy_an_excluded_file_holds_so_a_later_correction_leaves_one_purchase() {
    let setup = setup();
    let bank = setup.bank();
    let file = |amount| vec![row(None, amount, "2026-12-01", "BUS")];
    let sent = |id: &str, amount| vec![provider(id, amount, "2026-12-01", "BUS", false)];
    setup.sync(&bank, sent("p-1", 600));
    let first = setup.import(bank.account, Format::Csv, file(500)).unwrap();
    let (Some(exclusion), true) = setup.exclude(first.import).unwrap() else {
        panic!("the import was not excluded");
    };
    setup.provider_changes(&bank, vec![], sent("p-1", 500), &[]);
    setup.import(bank.account, Format::Csv, file(500)).unwrap();
    setup.sync(&bank, sent("p-2", 500));
    setup.undo_exclusion(exclusion).unwrap();
    assert_eq!(setup.counted(), (2, 1000), "the bank reports two at 500");
    setup.provider_changes(&bank, vec![], sent("p-2", 600), &[]);
    assert_eq!(
        setup.counted(),
        (2, 1100),
        "the bank reports one at 500 and one at 600, and each file one at 500"
    );
}

#[test]
fn a_new_connection_that_sent_one_purchase_and_corrects_it_to_equal_another_leaves_both_counted() {
    let setup = setup();
    let bank = setup.bank();
    setup.sync(
        &bank,
        vec![
            provider("p-1", 400, "2026-12-01", "BUS", false),
            provider("p-2", 450, "2026-12-01", "BUS", false),
        ],
    );
    let new = setup.reconnect(&bank, "item-2");
    setup.sync(&new, vec![provider("q-1", 400, "2026-12-01", "BUS", false)]);
    setup.provider_changes(
        &new,
        vec![],
        vec![provider("q-1", 450, "2026-12-01", "BUS", false)],
        &[],
    );
    assert_eq!(setup.counted(), (2, 900), "the bank has two at 450");
}

/// Opens a folder of a development build that still held duplicate marks, so the upgrade ends them. `stored` holds its imports, numbered from 1, its transactions and their links; `counted` is what counted while the marks stood. No release stored a mark.
fn upgraded_from_marks(stored: &str, counted: (i64, i64)) -> Setup {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(DATABASE_FILE);
    let mut conn = rusqlite::Connection::open(&path).unwrap();
    let steps = crate::storage::upgrade::STEPS;
    let end = steps
        .iter()
        .position(|step| step.sql.contains("'end_duplicate_marks'"))
        .unwrap();
    crate::storage::upgrade::run(&mut conn, &steps[..end]).unwrap();
    conn.execute_batch("INSERT INTO accounts (id, name) VALUES (1, 'Checking');")
        .unwrap();
    conn.execute_batch(stored).unwrap();
    let before: (i64, i64) = conn
        .query_row(
            "SELECT count(*), coalesce(sum(amount), 0) FROM counted_transactions",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(before, counted, "the marks stand before the upgrade");
    drop(conn);
    let Opened::Ready(database) = open(&path).unwrap() else {
        panic!("the database is never newer than the engine");
    };
    Setup {
        _dir: dir,
        path,
        database,
        account: AccountId(1),
        clock: std::cell::Cell::new(now()),
    }
}

/// File A reports T1 at 4.00 and file B reports T2 at 4.50, marked as a duplicate of T1 (#338).
const A_MARKED_PURCHASE: &str = "
    INSERT INTO file_imports (id, account_id, file_name, format, imported_at) VALUES
        (1, 1, 'a.csv', 'csv', 1), (2, 1, 'b.csv', 'csv', 1);
    INSERT INTO transactions (id, account_id, amount, posted_date, description, state) VALUES
        (1, 1, 400, '2026-12-01', 'BUS', 'posted'), (2, 1, 450, '2026-12-01', 'BUS', 'posted');
    INSERT INTO transaction_links (transaction_id, file_import_id) VALUES (1, 1), (2, 2);
    UPDATE transactions SET duplicate_of_id = 1 WHERE id = 2;";

/// The steps of #338: while the mark stood, the last one left file B live and its purchase counted nowhere.
#[test]
fn a_purchase_marked_before_the_upgrade_counts_again_once_its_file_s_exclusion_is_undone() {
    let setup = upgraded_from_marks(A_MARKED_PURCHASE, (1, 400));
    assert_eq!(setup.counted(), (2, 850));
    let exclusion = accepted_exclusion(&setup, ImportId(2));
    assert_eq!(setup.counted(), (1, 400));
    accepted_exclusion(&setup, ImportId(1));
    assert_eq!(setup.counted(), (0, 0), "no live source is left");
    setup.undo_exclusion(exclusion).unwrap();
    assert_eq!(setup.counted(), (1, 450), "file B is live again");
}

/// The amounts of the rows of each file.
type FilesOfAmounts<'a> = &'a [&'a [i64]];

/// The steps of #337 and of the two states its review reported, without the marks that no longer exist: once the first file is excluded, each purchase of the files left is counted as often as the file that reports the most of it.
#[test]
fn excluding_a_file_beside_files_of_another_amount_imported_again_counts_their_purchases_as_reported()
 {
    let files: [(FilesOfAmounts, (i64, i64)); 3] = [
        (&[&[400], &[450], &[450]], (1, 450)),
        (&[&[400], &[450], &[450, 450]], (2, 900)),
        (&[&[400], &[450, 455], &[450], &[450, 450]], (3, 1355)),
    ];
    for (files, counted) in files {
        let setup = setup();
        let imports: Vec<ImportId> = files
            .iter()
            .map(|amounts| {
                let rows = amounts
                    .iter()
                    .map(|amount| row(None, *amount, "2026-12-01", "BUS"))
                    .collect();
                setup
                    .import(setup.account, Format::Csv, rows)
                    .unwrap()
                    .import
            })
            .collect();
        accepted_exclusion(&setup, imports[0]);
        assert_eq!(setup.counted(), counted, "{files:?}");
    }
}
