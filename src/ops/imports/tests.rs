use super::{
    ExcludeImportRequest, ExcludedImport, ImportCsvRequest, ImportOfxRequest, ImportReport,
    exclude_import, import_csv, import_ofx,
};
use crate::import::csv::{AmountColumns, DateFormat, Layout, SignRule};
use crate::ops::{
    Caller, CloseAccountRequest, CreateAccountRequest, OpError, UnreadableRow, close_account,
    create_account,
};
use crate::storage::testing::{StoredBatch, batches, file_imports, file_links, transactions};
use crate::storage::{self, AccountId, BatchId, DATABASE_FILE, Database, ImportId, Opened};
use std::path::PathBuf;
use tempfile::TempDir;

struct Fixture {
    database: Database,
    path: PathBuf,
    dir: TempDir,
    account: AccountId,
}

fn now() -> jiff::Timestamp {
    jiff::Timestamp::from_millisecond(1_765_000_000_000).unwrap()
}

async fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(DATABASE_FILE);
    let Opened::Ready(database) = storage::open(&path).unwrap() else {
        panic!("a new database is never newer");
    };
    let request = CreateAccountRequest {
        name: "Credit union checking".to_owned(),
    };
    let account = create_account(&database, Caller::Owner, request, now())
        .await
        .unwrap()
        .id;
    Fixture {
        database,
        path,
        dir,
        account,
    }
}

/// An OFX 1 file holding one statement in `curdef` with each transaction given as (TRNAMT, DTPOSTED, FITID, NAME).
fn ofx(curdef: &str, transactions: &[(&str, &str, &str, &str)]) -> String {
    let mut file = format!(
        "OFXHEADER:100\nDATA:OFXSGML\nVERSION:102\n\n<OFX>\n<BANKMSGSRSV1>\n<STMTTRNRS>\n<STMTRS>\n<CURDEF>{curdef}\n<BANKTRANLIST>\n"
    );
    for (amount, posted, id, name) in transactions {
        file.push_str(&format!(
            "<STMTTRN>\n<TRNTYPE>OTHER\n<DTPOSTED>{posted}\n<TRNAMT>{amount}\n<FITID>{id}\n<NAME>{name}\n</STMTTRN>\n"
        ));
    }
    file.push_str("</BANKTRANLIST>\n</STMTRS>\n</STMTTRNRS>\n</BANKMSGSRSV1>\n</OFX>\n");
    file
}

impl Fixture {
    /// Writes `content` to a file named `name` in the fixture's folder and returns its path.
    fn file(&self, name: &str, content: &[u8]) -> PathBuf {
        let file = self.dir.path().join(name);
        std::fs::write(&file, content).unwrap();
        file
    }

    async fn import(&self, file: PathBuf, account: AccountId) -> Result<ImportReport, OpError> {
        import_ofx(
            &self.database,
            Caller::Owner,
            ImportOfxRequest { file, account },
            now(),
        )
        .await
    }

    /// Asserts that nothing was imported: no import, no transaction, and no batch past the account's.
    fn nothing_stored(&self) {
        assert!(file_imports(&self.path).is_empty());
        assert!(transactions(&self.path).is_empty());
        assert_eq!(batches(&self.path).len(), 1);
    }
}

#[tokio::test]
async fn a_second_file_that_overlaps_the_first_reports_its_rows_as_linked_not_added() {
    let fixture = fixture().await;
    let march = || {
        ofx(
            "USD",
            &[
                ("-12.34", "20261201", "F-1", "COFFEE SHOP"),
                ("-4.00", "20261202", "F-2", "BUS"),
            ],
        )
    };
    let first = fixture.file("march.ofx", march().as_bytes());
    fixture.import(first, fixture.account).await.unwrap();
    let again = fixture.file("march-again.ofx", march().as_bytes());
    let report = fixture.import(again, fixture.account).await.unwrap();
    assert_eq!(
        report,
        ImportReport {
            import: ImportId(2),
            added: 0,
            linked: 2,
            skipped: 0
        }
    );
    assert_eq!(transactions(&fixture.path).len(), 2);
    assert_eq!(
        serde_json::to_value(&report).unwrap(),
        serde_json::json!({"import": 2, "added": 0, "linked": 2, "skipped": 0})
    );
}

#[tokio::test]
async fn the_owner_imports_an_ofx_file_into_an_open_account_and_not_into_a_closed_one() {
    let fixture = fixture().await;
    let file = fixture.file(
        "march.qfx",
        ofx(
            "USD",
            &[
                ("-12.34", "20261201", "F-1", "COFFEE SHOP"),
                ("2500.00", "20261202", "F-2", "PAYROLL"),
            ],
        )
        .as_bytes(),
    );
    for (import, added, linked) in [(1, 2, 0), (2, 0, 2)] {
        let report = fixture.import(file.clone(), fixture.account).await;
        assert_eq!(
            report.unwrap(),
            ImportReport {
                import: ImportId(import),
                added,
                linked,
                skipped: 0
            }
        );
    }
    let missing = fixture.dir.path().join("april.ofx");
    let missing = fixture.import(missing, fixture.account).await.unwrap_err();
    assert_eq!(missing.code(), "file_unreadable");
    let request = CloseAccountRequest {
        id: fixture.account,
    };
    close_account(&fixture.database, Caller::Owner, request, now())
        .await
        .unwrap();
    let closed = fixture.import(file, fixture.account).await.unwrap_err();
    assert_eq!(closed.code(), "account_closed");
}

#[tokio::test]
async fn an_ofx_file_is_imported_into_the_named_account_with_each_sign_reversed() {
    let fixture = fixture().await;
    let file = fixture.file(
        "march.qfx",
        ofx(
            "USD",
            &[
                ("-12.34", "20261201120000", "F-1", "COFFEE SHOP"),
                ("2500.00", "20261202", "F-2", "PAYROLL"),
            ],
        )
        .as_bytes(),
    );
    let report = fixture.import(file, fixture.account).await.unwrap();
    assert_eq!(
        report,
        ImportReport {
            import: ImportId(1),
            added: 2,
            linked: 0,
            skipped: 0
        }
    );
    let stored = transactions(&fixture.path);
    assert_eq!(
        stored
            .iter()
            .map(|row| (
                row.amount,
                row.posted_date.as_str(),
                row.description.as_str()
            ))
            .collect::<Vec<_>>(),
        [
            (1234, "2026-12-01", "COFFEE SHOP"),
            (-250_000, "2026-12-02", "PAYROLL")
        ]
    );
    assert!(
        stored
            .iter()
            .all(|row| row.state == "posted" && row.counted)
    );
    let identifiers: Vec<Option<String>> = file_links(&fixture.path)
        .into_iter()
        .map(|link| link.identifier)
        .collect();
    assert_eq!(
        identifiers,
        [Some("F-1".to_owned()), Some("F-2".to_owned())]
    );
    let import = &file_imports(&fixture.path)[0];
    assert_eq!(
        (import.file_name.as_str(), import.format.as_str()),
        ("march.qfx", "ofx")
    );
    assert_eq!(
        batches(&fixture.path)[1],
        StoredBatch {
            actor: "owner".to_owned(),
            operation: "import_file".to_owned()
        }
    );
}

#[tokio::test]
async fn a_transaction_not_in_us_dollars_is_not_stored_and_is_counted_as_skipped() {
    let fixture = fixture().await;
    let file = fixture.file(
        "euro.ofx",
        ofx("EUR", &[("-12.34", "20261201", "F-1", "CAFE")]).as_bytes(),
    );
    let report = fixture.import(file, fixture.account).await.unwrap();
    assert_eq!((report.added, report.skipped), (0, 1));
    assert!(transactions(&fixture.path).is_empty());
    assert_eq!(file_imports(&fixture.path).len(), 1);
}

#[tokio::test]
async fn a_file_with_an_unreadable_row_stores_nothing_and_names_each_row_by_its_line() {
    let fixture = fixture().await;
    let file = fixture.file(
        "march.ofx",
        ofx(
            "USD",
            &[
                ("-12.34", "20261201", "F-1", "COFFEE"),
                ("-1.234", "20261201", "F-2", "TEA"),
                ("-5.00", "20261301", "F-3", "BUS"),
            ],
        )
        .as_bytes(),
    );
    let Err(OpError::UnreadableRows { rows }) = fixture.import(file, fixture.account).await else {
        panic!("the file was imported");
    };
    assert_eq!(
        rows,
        [
            UnreadableRow {
                row: 18,
                reason: "the amount (TRNAMT) is not a plain decimal number with at most two decimal places"
            },
            UnreadableRow {
                row: 25,
                reason: "the posted date (DTPOSTED) is not a calendar date"
            },
        ]
    );
    fixture.nothing_stored();
}

#[tokio::test]
async fn one_identifier_given_to_two_transactions_refuses_the_file_and_names_both_rows() {
    let fixture = fixture().await;
    let file = fixture.file(
        "march.ofx",
        ofx(
            "USD",
            &[
                ("-4.50", "20261201", "F-1", "COFFEE"),
                ("-4.50", "20261201", "F-1", "COFFEE"),
            ],
        )
        .as_bytes(),
    );
    let Err(OpError::UnreadableRows { rows }) = fixture.import(file, fixture.account).await else {
        panic!("the file was imported");
    };
    let reason = "another transaction of the file has the same bank identifier (FITID)";
    assert_eq!(
        rows,
        [
            UnreadableRow { row: 11, reason },
            UnreadableRow { row: 18, reason }
        ]
    );
    fixture.nothing_stored();
}

#[tokio::test]
async fn a_file_that_is_not_one_ofx_statement_is_refused_with_its_reason() {
    let fixture = fixture().await;
    let statement = ofx("USD", &[]);
    let body =
        &statement[statement.find("<BANKMSGSRSV1>").unwrap()..statement.find("</OFX>").unwrap()];
    for (content, reason) in [
        (
            "Date,Description,Amount\n".to_owned(),
            "the file is not an OFX or QFX file",
        ),
        (
            statement.replace("</OFX>\n", ""),
            "the file is not well formed",
        ),
        (
            "<OFX>\n</OFX>\n".to_owned(),
            "the file holds no bank or credit card statement",
        ),
        (
            format!("<OFX>\n{body}{body}</OFX>\n"),
            "the file holds more than one statement",
        ),
    ] {
        let file = fixture.file("bad.ofx", content.as_bytes());
        let refused = fixture.import(file, fixture.account).await.unwrap_err();
        assert_eq!(refused.code(), "file_refused", "{reason}");
        assert_eq!(
            refused.to_string(),
            format!("the file cannot be imported: {reason}")
        );
    }
    fixture.nothing_stored();
}

#[tokio::test]
async fn any_bytes_give_a_report_or_a_refusal() {
    let fixture = fixture().await;
    let mut bytes = ofx("USD", &[("-1.00", "20261201", "F-1", "X")]).into_bytes();
    bytes.extend([0xFF, 0x00, b'<', 0xC3]);
    let file = fixture.file("noise.ofx", &bytes);
    let _ = fixture.import(file, fixture.account).await;
}

#[tokio::test]
async fn a_file_that_cannot_be_read_is_refused_with_its_path() {
    let fixture = fixture().await;
    let missing = fixture.dir.path().join("missing.ofx");
    let refused = fixture
        .import(missing.clone(), fixture.account)
        .await
        .unwrap_err();
    assert_eq!(refused.code(), "file_unreadable");
    assert!(
        refused.to_string().contains(&missing.display().to_string()),
        "{refused}"
    );
    let folder = fixture
        .import(fixture.dir.path().to_path_buf(), fixture.account)
        .await
        .unwrap_err();
    assert_eq!(folder.code(), "file_unreadable");
    fixture.nothing_stored();
}

#[tokio::test]
async fn an_import_names_an_account_that_exists_and_is_open() {
    let fixture = fixture().await;
    let content = ofx("USD", &[("-1.00", "20261201", "F-1", "X")]);
    let file = fixture.file("march.ofx", content.as_bytes());
    let unknown = fixture
        .import(file.clone(), AccountId(9))
        .await
        .unwrap_err();
    assert_eq!(unknown.code(), "account_not_found");
    close_account(
        &fixture.database,
        Caller::Owner,
        CloseAccountRequest {
            id: fixture.account,
        },
        now(),
    )
    .await
    .unwrap();
    let closed = fixture.import(file, fixture.account).await.unwrap_err();
    assert_eq!(closed.code(), "account_closed");
    assert!(file_imports(&fixture.path).is_empty());
    assert!(transactions(&fixture.path).is_empty());
}

#[tokio::test]
async fn importing_a_file_again_is_a_new_source() {
    let fixture = fixture().await;
    let content = ofx("USD", &[("-1.00", "20261201", "F-1", "X")]);
    let file = fixture.file("march.ofx", content.as_bytes());
    let first = fixture.import(file.clone(), fixture.account).await.unwrap();
    let second = fixture.import(file, fixture.account).await.unwrap();
    assert_eq!((first.import, second.import), (ImportId(1), ImportId(2)));
    assert_eq!(file_imports(&fixture.path).len(), 2);
}

#[test]
fn the_request_names_the_file_and_the_account_and_nothing_else() {
    let request: ImportOfxRequest =
        serde_json::from_str(r#"{"file": "/tmp/march.ofx", "account": 2}"#).unwrap();
    assert_eq!(
        (request.file, request.account),
        (PathBuf::from("/tmp/march.ofx"), AccountId(2))
    );
    for invalid in [
        r#"{"file": "/tmp/march.ofx"}"#,
        r#"{"account": 2}"#,
        r#"{"file": "/tmp/march.ofx", "account": 2, "preview": true}"#,
    ] {
        assert!(
            serde_json::from_str::<ImportOfxRequest>(invalid).is_err(),
            "{invalid}"
        );
    }
}

/// The layout of a file with a `Date` column in `MM/DD/YYYY`, a `Description` column, and a `Debit` and a `Credit` column.
fn debit_credit() -> Layout {
    Layout {
        currency: "USD".to_owned(),
        date_column: "Date".to_owned(),
        date_format: DateFormat::MonthDayYear,
        description_column: "Description".to_owned(),
        amount: AmountColumns::DebitCredit {
            debit: "Debit".to_owned(),
            credit: "Credit".to_owned(),
        },
    }
}

impl Fixture {
    async fn import_csv(&self, file: PathBuf, layout: Layout) -> Result<ImportReport, OpError> {
        let request = ImportCsvRequest {
            file,
            account: self.account,
            layout,
        };
        import_csv(&self.database, Caller::Owner, request, now()).await
    }

    async fn exclude(&self, import: ImportId) -> Result<ExcludedImport, OpError> {
        exclude_import(
            &self.database,
            Caller::Owner,
            ExcludeImportRequest { import },
            now(),
        )
        .await
    }
}

#[tokio::test]
async fn a_csv_file_stores_a_debit_as_positive_and_a_credit_as_negative() {
    let fixture = fixture().await;
    let file = fixture.file(
        "april.csv",
        b"Date,Description,Debit,Credit\n12/1/2026,COFFEE,12.34,\n12/02/2026,PAYROLL,,2500.00\n",
    );
    let report = fixture.import_csv(file, debit_credit()).await.unwrap();
    assert_eq!(
        report,
        ImportReport {
            import: ImportId(1),
            added: 2,
            linked: 0,
            skipped: 0
        }
    );
    let stored = transactions(&fixture.path);
    assert_eq!(
        stored
            .iter()
            .map(|row| (
                row.amount,
                row.posted_date.as_str(),
                row.state.as_str(),
                row.counted
            ))
            .collect::<Vec<_>>(),
        [
            (1234, "2026-12-01", "posted", true),
            (-250_000, "2026-12-02", "posted", true)
        ]
    );
    assert!(
        file_links(&fixture.path)
            .iter()
            .all(|link| link.identifier.is_none())
    );
    let import = &file_imports(&fixture.path)[0];
    assert_eq!(
        (import.file_name.as_str(), import.format.as_str()),
        ("april.csv", "csv")
    );
    assert_eq!(batches(&fixture.path)[1].operation, "import_file");
}

#[tokio::test]
async fn a_signed_column_is_read_by_its_stated_sign_rule() {
    let fixture = fixture().await;
    let content = b"Posted,Memo,Amount\n2026-12-01,COFFEE,-12.34\n";
    for (sign, stored) in [
        (SignRule::PositiveEntered, 1234),
        (SignRule::PositiveLeft, -1234),
    ] {
        let layout = Layout {
            date_column: "Posted".to_owned(),
            date_format: DateFormat::YearMonthDay,
            description_column: "Memo".to_owned(),
            amount: AmountColumns::Signed {
                column: "Amount".to_owned(),
                sign,
            },
            ..debit_credit()
        };
        let file = fixture.file("signed.csv", content);
        fixture.import_csv(file, layout).await.unwrap();
        assert_eq!(transactions(&fixture.path).last().unwrap().amount, stored);
    }
}

#[tokio::test]
async fn a_negative_number_in_the_debit_or_the_credit_column_refuses_the_file_whole() {
    for (content, line) in [
        "Date,Description,Debit,Credit\n12/01/2026,COFFEE,12.34,\n12/02/2026,REFUND,-5.00,\n",
        "Date,Description,Debit,Credit\n12/01/2026,COFFEE,12.34,\n12/02/2026,REFUND,,-5.00\n",
    ]
    .into_iter()
    .zip([3, 3])
    {
        let fixture = fixture().await;
        let file = fixture.file("april.csv", content.as_bytes());
        let Err(OpError::UnreadableRows { rows }) = fixture.import_csv(file, debit_credit()).await
        else {
            panic!("the file was imported");
        };
        assert_eq!(
            rows,
            [UnreadableRow {
                row: line,
                reason: "the debit or credit column holds a negative number"
            }]
        );
        fixture.nothing_stored();
    }
}

#[tokio::test]
async fn a_row_with_an_amount_in_both_or_neither_column_or_three_decimal_places_refuses_the_file() {
    let fixture = fixture().await;
    let file = fixture.file(
        "april.csv",
        b"Date,Description,Debit,Credit\n12/01/2026,A,1.00,2.00\n12/01/2026,B,,\n12/01/2026,C,1.234,\n",
    );
    let Err(OpError::UnreadableRows { rows }) = fixture.import_csv(file, debit_credit()).await
    else {
        panic!("the file was imported");
    };
    assert_eq!(
        rows,
        [
            UnreadableRow {
                row: 2,
                reason: "both the debit and the credit column hold an amount"
            },
            UnreadableRow {
                row: 3,
                reason: "neither the debit nor the credit column holds an amount"
            },
            UnreadableRow {
                row: 4,
                reason: "the amount has more than two decimal places"
            },
        ]
    );
    fixture.nothing_stored();
}

#[tokio::test]
async fn a_stated_currency_other_than_usd_refuses_the_file_and_stores_nothing() {
    let fixture = fixture().await;
    let file = fixture.file(
        "april.csv",
        b"Date,Description,Debit,Credit\n12/01/2026,COFFEE,12.34,\n",
    );
    let layout = Layout {
        currency: "EUR".to_owned(),
        ..debit_credit()
    };
    let refused = fixture.import_csv(file, layout).await.unwrap_err();
    assert_eq!(refused.code(), "currency_not_usd");
    fixture.nothing_stored();
}

#[tokio::test]
async fn a_csv_import_names_a_readable_file_and_an_open_account() {
    let fixture = fixture().await;
    let missing = fixture.dir.path().join("missing.csv");
    let refused = fixture
        .import_csv(missing, debit_credit())
        .await
        .unwrap_err();
    assert_eq!(refused.code(), "file_unreadable");
    let file = fixture.file("april.csv", b"Date,Description,Debit,Credit\n");
    let request = ImportCsvRequest {
        file,
        account: AccountId(9),
        layout: debit_credit(),
    };
    let unknown = import_csv(&fixture.database, Caller::Owner, request, now())
        .await
        .unwrap_err();
    assert_eq!(unknown.code(), "account_not_found");
    fixture.nothing_stored();
}

#[test]
fn a_csv_request_states_every_part_of_the_layout_and_the_engine_never_guesses() {
    let full = serde_json::json!({
        "file": "/tmp/april.csv",
        "account": 1,
        "layout": {
            "currency": "USD",
            "date_column": "Date",
            "date_format": "MM/DD/YYYY",
            "description_column": "Description",
            "amount": {"debit_credit": {"debit": "Debit", "credit": "Credit"}}
        }
    });
    let request: ImportCsvRequest = serde_json::from_value(full.clone()).unwrap();
    assert_eq!(request.layout, debit_credit());
    for part in [
        "currency",
        "date_column",
        "date_format",
        "description_column",
        "amount",
    ] {
        let mut missing = full.clone();
        missing["layout"].as_object_mut().unwrap().remove(part);
        assert!(
            serde_json::from_value::<ImportCsvRequest>(missing).is_err(),
            "{part}"
        );
    }
    let mut no_sign = full;
    no_sign["layout"]["amount"] = serde_json::json!({"signed": {"column": "Amount"}});
    assert!(serde_json::from_value::<ImportCsvRequest>(no_sign).is_err());
}

#[tokio::test]
async fn excluding_an_import_stops_counting_its_transactions_and_keeps_them() {
    let fixture = fixture().await;
    let file = fixture.file(
        "april.csv",
        b"Date,Description,Debit,Credit\n12/01/2026,COFFEE,12.34,\n",
    );
    let report = fixture.import_csv(file, debit_credit()).await.unwrap();
    assert_eq!(
        fixture.exclude(report.import).await.unwrap(),
        ExcludedImport {
            excluded: true,
            batch: Some(BatchId(3))
        }
    );
    let stored = transactions(&fixture.path);
    assert_eq!(stored.len(), 1);
    assert!(!stored[0].counted);
    assert_eq!(file_links(&fixture.path).len(), 1);
    assert_eq!(
        batches(&fixture.path)[2],
        StoredBatch {
            actor: "owner".to_owned(),
            operation: "exclude_import".to_owned()
        }
    );
    assert_eq!(
        fixture.exclude(report.import).await.unwrap(),
        ExcludedImport {
            excluded: false,
            batch: None
        },
        "sent twice, the second changes nothing"
    );
    assert_eq!(batches(&fixture.path).len(), 3);
    let unknown = fixture.exclude(ImportId(9)).await.unwrap_err();
    assert_eq!(unknown.code(), "import_not_found");
}

#[tokio::test]
async fn the_owner_excludes_a_csv_import_and_imports_the_file_again_into_the_right_account() {
    let fixture = fixture().await;
    let request = CreateAccountRequest {
        name: "Savings".to_owned(),
    };
    let right = create_account(&fixture.database, Caller::Owner, request, now())
        .await
        .unwrap()
        .id;
    let file = fixture.file(
        "april.csv",
        b"Date,Description,Debit,Credit\n12/1/2026,COFFEE SHOP,12.34,\n12/02/2026,PAYROLL,,2500.00\n",
    );
    let wrong = fixture.import_csv(file.clone(), debit_credit()).await;
    let wrong = wrong.unwrap().import;
    assert!(fixture.exclude(wrong).await.unwrap().excluded);
    assert!(!fixture.exclude(wrong).await.unwrap().excluded);

    let request = ImportCsvRequest {
        file,
        account: right,
        layout: debit_credit(),
    };
    let moved = import_csv(&fixture.database, Caller::Owner, request, now())
        .await
        .unwrap();
    assert_ne!(moved.import, wrong);
    assert_eq!(moved.added, 2);
    let counted: Vec<_> = transactions(&fixture.path)
        .iter()
        .map(|row| row.counted)
        .collect();
    assert_eq!(counted, [false, false, true, true]);
}

#[test]
fn an_exclude_request_names_the_import_and_nothing_else() {
    let request: ExcludeImportRequest = serde_json::from_str(r#"{"import": 3}"#).unwrap();
    assert_eq!(request.import, ImportId(3));
    assert!(
        serde_json::from_str::<ExcludeImportRequest>(r#"{"import": 3, "preview": true}"#).is_err()
    );
}

#[tokio::test]
async fn excluding_the_only_source_of_the_transaction_a_live_row_is_marked_onto_is_refused_with_its_code_and_hint()
 {
    let fixture = fixture().await;
    let kept = fixture.file(
        "first.csv",
        b"Date,Description,Debit,Credit\n12/01/2026,SHOP,4.00,\n",
    );
    let kept = fixture.import_csv(kept, debit_credit()).await.unwrap();
    let marked = fixture.file(
        "second.csv",
        b"Date,Description,Debit,Credit\n12/02/2026,SHOP,4.50,\n",
    );
    fixture.import_csv(marked, debit_credit()).await.unwrap();
    let stored = transactions(&fixture.path);
    let (first, second) = (stored[0].id, stored[1].id);
    crate::ops::mark_duplicate(
        &fixture.database,
        Caller::Owner,
        crate::ops::MarkDuplicateRequest {
            transaction: second,
            of: first,
        },
        now(),
    )
    .await
    .unwrap();
    let batches_before = batches(&fixture.path).len();
    let refused = fixture.exclude(kept.import).await.unwrap_err();
    assert_eq!(refused.code(), "exclusion_leaves_uncounted");
    assert!(
        matches!(
            refused,
            OpError::ExclusionLeavesUncounted { import, transaction, of }
                if import == kept.import && transaction == second && of == first
        ),
        "{refused:?}"
    );
    assert!(refused.hint().contains("bagang undo <batch> --owner"));
    assert!(
        refused.hint().contains(
            "then exclude the import again. When that undo is refused, follow its hint, but mark nothing more when it says that the transactions named already count the marked transaction's row. When the mark stays and the exclusion is refused again for the same transaction, stop: these steps do not exclude the import, it stays live, and no purchase is lost. A mark undone on the way can be made again only while the transaction it was a duplicate of is counted; when it is not, mark the transaction as a duplicate of the counted copy of its purchase instead"
        ),
        "the hint ends where the mark has to stay"
    );
    assert_eq!(
        batches(&fixture.path).len(),
        batches_before,
        "no batch is written"
    );
    assert!(
        file_imports(&fixture.path)
            .iter()
            .all(|import| !import.excluded),
        "the import stays live"
    );
}
