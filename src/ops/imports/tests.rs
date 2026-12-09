use super::{ImportOfxRequest, ImportReport, import_ofx};
use crate::ops::{
    Caller, CloseAccountRequest, CreateAccountRequest, OpError, UnreadableRow, close_account,
    create_account,
};
use crate::storage::testing::{StoredBatch, batches, file_imports, file_links, transactions};
use crate::storage::{self, AccountId, DATABASE_FILE, Database, ImportId, Opened};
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
