use super::{
    INTERNAL_ANSWER, OWNER_SOCKET, Refused, Server, ServerError, answer, bind_owner_socket,
    upgrade_from,
};
use crate::ops::OpError;
use crate::settings::Settings;
use crate::storage::{BatchId, CategoryId, DATABASE_FILE, RuleId, TransactionId};
use axum::http::StatusCode;
use std::path::Path;

fn settings(data_dir: &Path, port: u16) -> Settings {
    Settings {
        data_dir: data_dir.to_path_buf(),
        port,
        backups_dir: data_dir.join("backups"),
        plaid_stand_in: None,
    }
}

async fn body(response: axum::response::Response) -> (StatusCode, String) {
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    (status, String::from_utf8(bytes.to_vec()).unwrap())
}

#[tokio::test]
async fn a_server_binds_port_0_serves_until_stopped_and_removes_its_socket() {
    let data = tempfile::tempdir().unwrap();
    let server = Server::bind(&settings(data.path(), 0)).await.unwrap();
    let address = server.address();
    assert!(address.ip().is_loopback());
    assert_ne!(address.port(), 0);
    let socket = data.path().join(OWNER_SOCKET);
    assert_eq!(server.socket(), socket);
    assert!(data.path().join(DATABASE_FILE).exists());
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let running = tokio::spawn(server.run(async move {
        let _ = stopped.await;
    }));
    assert!(tokio::net::TcpStream::connect(address).await.is_ok());
    stop.send(()).unwrap();
    running.await.unwrap().unwrap();
    assert!(!socket.exists());
}

#[tokio::test]
async fn a_socket_path_of_104_bytes_is_refused_before_anything_is_bound() {
    let root = tempfile::tempdir().unwrap();
    let name = "d".repeat(104 - root.path().as_os_str().len() - 12);
    let data = root.path().join(name);
    std::fs::create_dir(&data).unwrap();
    let error = Server::bind(&settings(&data, 0)).await.err().unwrap();
    assert!(
        matches!(error, ServerError::SocketPathTooLong { length: 104, .. }),
        "{error}"
    );
    assert!(!data.join(DATABASE_FILE).exists());
}

#[tokio::test]
async fn a_taken_port_is_refused_and_names_the_port_and_the_settings_file() {
    let taken = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = taken.local_addr().unwrap().port();
    let data = tempfile::tempdir().unwrap();
    let error = Server::bind(&settings(data.path(), port))
        .await
        .err()
        .unwrap();
    let message = error.to_string();
    assert!(matches!(error, ServerError::PortTaken { .. }), "{message}");
    assert!(message.contains(&format!("port {port}")), "{message}");
    assert!(message.contains("settings.json"), "{message}");
    assert!(!data.path().join(OWNER_SOCKET).exists());
}

#[tokio::test]
async fn a_newer_database_starts_the_server_waiting_for_a_restore_and_leaves_the_file_as_it_was() {
    let data = tempfile::tempdir().unwrap();
    drop(Server::bind(&settings(data.path(), 0)).await.unwrap());
    let path = data.path().join(DATABASE_FILE);
    let mut bytes = std::fs::read(&path).unwrap();
    bytes[60..64].copy_from_slice(&99_u32.to_be_bytes());
    std::fs::write(&path, &bytes).unwrap();
    let server = Server::bind(&settings(data.path(), 0)).await.unwrap();
    let newer = server.database.newer().unwrap();
    assert_eq!(
        (newer.found, newer.known),
        (99, crate::storage::SCHEMA_VERSION)
    );
    assert!(server.upgrade.is_none());
    drop(server);
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
}

#[tokio::test]
async fn a_stale_socket_file_is_replaced_and_the_new_one_is_for_the_owner_only() {
    use std::os::unix::fs::PermissionsExt;
    let data = tempfile::tempdir().unwrap();
    let path = data.path().join(OWNER_SOCKET);
    drop(std::os::unix::net::UnixListener::bind(&path).unwrap());
    assert!(path.exists());
    let (_listener, _socket) = bind_owner_socket(path.clone()).unwrap();
    let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
}

#[tokio::test]
async fn a_socket_that_answers_belongs_to_a_running_server_and_is_refused() {
    let data = tempfile::tempdir().unwrap();
    let path = data.path().join(OWNER_SOCKET);
    let _running = std::os::unix::net::UnixListener::bind(&path).unwrap();
    let error = bind_owner_socket(path.clone()).err().unwrap();
    assert!(
        matches!(error, ServerError::OwnerSocketInUse { .. }),
        "{error}"
    );
    assert!(error.to_string().contains(&path.display().to_string()));
}

#[tokio::test]
async fn a_file_that_is_not_a_socket_is_left_alone() {
    let data = tempfile::tempdir().unwrap();
    let path = data.path().join(OWNER_SOCKET);
    std::fs::write(&path, "kept").unwrap();
    let error = bind_owner_socket(path.clone()).err().unwrap();
    assert!(matches!(error, ServerError::Io { .. }), "{error}");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "kept");
}

#[tokio::test]
async fn an_internal_error_answers_without_its_source_text() {
    let (status, text) = body(answer::<()>(Err(OpError::Internal(
        "disk full at /secret/path".into(),
    ))))
    .await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(text, INTERNAL_ANSWER);
    assert!(!text.contains("/secret/path"));
}

#[tokio::test]
async fn each_code_has_its_status() {
    let cases = [
        (OpError::KeyNameTaken, StatusCode::CONFLICT),
        (OpError::CategoryNameTaken, StatusCode::CONFLICT),
        (OpError::AccountClosed, StatusCode::CONFLICT),
        (OpError::ImportNotFound, StatusCode::NOT_FOUND),
        (OpError::PlaidOnly, StatusCode::FORBIDDEN),
        (
            OpError::FileUnreadable {
                file: "/tmp/march.ofx".into(),
            },
            StatusCode::BAD_REQUEST,
        ),
        (
            OpError::FileNotRegular {
                file: "/tmp/march.ofx".into(),
            },
            StatusCode::BAD_REQUEST,
        ),
        (
            OpError::FileTooLarge {
                file: "/tmp/march.ofx".into(),
            },
            StatusCode::BAD_REQUEST,
        ),
        (
            OpError::FileRefused {
                reason: "the file is not an OFX or QFX file".to_owned(),
            },
            StatusCode::BAD_REQUEST,
        ),
        (OpError::KeyNotFound, StatusCode::NOT_FOUND),
        (
            OpError::CategoryRequestNotFound {
                id: crate::storage::CategoryRequestId(3),
            },
            StatusCode::NOT_FOUND,
        ),
        (
            OpError::CategoryRequestNotWaiting {
                id: crate::storage::CategoryRequestId(3),
                state: crate::storage::RequestState::Approved,
            },
            StatusCode::CONFLICT,
        ),
        (
            OpError::RestoreLosesConnections {
                connections: vec![crate::storage::ConnectionId(4)],
            },
            StatusCode::CONFLICT,
        ),
        (
            OpError::RemovalNotConfirmed {
                connection: crate::storage::ConnectionId(4),
            },
            StatusCode::CONFLICT,
        ),
        (OpError::ConnectionReplaced, StatusCode::CONFLICT),
        (OpError::UnknownOperation, StatusCode::NOT_FOUND),
        (OpError::HostRefused, StatusCode::FORBIDDEN),
        (OpError::OriginRefused, StatusCode::FORBIDDEN),
        (OpError::InvalidRequest, StatusCode::BAD_REQUEST),
        (OpError::KeyNameInvalid, StatusCode::BAD_REQUEST),
        (OpError::KeyMissing, StatusCode::UNAUTHORIZED),
        (OpError::KeyUnknown, StatusCode::UNAUTHORIZED),
        (
            OpError::KeyRemoved {
                name: "claude".to_owned(),
            },
            StatusCode::UNAUTHORIZED,
        ),
        (OpError::NotAllowed, StatusCode::FORBIDDEN),
        (
            OpError::VersionMissing { server: "1" },
            StatusCode::BAD_REQUEST,
        ),
        (
            OpError::VersionMismatch {
                tool: "2".to_owned(),
                server: "1",
            },
            StatusCode::CONFLICT,
        ),
        (
            OpError::BackupsUnreachable {
                folder: "/Volumes/backup-disk".into(),
            },
            StatusCode::SERVICE_UNAVAILABLE,
        ),
        (
            OpError::DiskFull {
                folder: "/Volumes/backup-disk".into(),
                left: None,
                source: "full".into(),
            },
            StatusCode::INSUFFICIENT_STORAGE,
        ),
        (
            OpError::BackupInvalid {
                file: "/tmp/notes.txt".into(),
                reason: "it is not a database",
            },
            StatusCode::BAD_REQUEST,
        ),
        (
            OpError::BackupNewer { found: 2, known: 1 },
            StatusCode::CONFLICT,
        ),
        (
            OpError::DatabaseNewer { found: 2, known: 1 },
            StatusCode::SERVICE_UNAVAILABLE,
        ),
        (OpError::TooManyTransactions, StatusCode::BAD_REQUEST),
        (
            OpError::TransactionNotInQueue {
                transaction: TransactionId(4),
            },
            StatusCode::NOT_FOUND,
        ),
        (
            OpError::TransactionNotFound {
                transaction: TransactionId(4),
            },
            StatusCode::NOT_FOUND,
        ),
        (
            OpError::CategoryNotFound {
                category: CategoryId(9),
            },
            StatusCode::NOT_FOUND,
        ),
        (
            OpError::TransferNeedsFullKey {
                category: CategoryId(20),
            },
            StatusCode::FORBIDDEN,
        ),
        (OpError::RuleTextTooShort, StatusCode::BAD_REQUEST),
        (
            OpError::RuleTextDoesNotMatch {
                transaction: TransactionId(4),
            },
            StatusCode::BAD_REQUEST,
        ),
        (
            OpError::RuleExists { rule: RuleId(2) },
            StatusCode::CONFLICT,
        ),
        (
            OpError::MerchantCategoryConflict {
                first: TransactionId(4),
                second: TransactionId(5),
            },
            StatusCode::BAD_REQUEST,
        ),
        (
            OpError::DuplicateOfItself {
                transaction: TransactionId(4),
            },
            StatusCode::BAD_REQUEST,
        ),
        (
            OpError::KeptNotCounted {
                of: TransactionId(4),
            },
            StatusCode::CONFLICT,
        ),
        (
            OpError::TransactionPending {
                transaction: TransactionId(5),
            },
            StatusCode::CONFLICT,
        ),
        (
            OpError::AlreadyMarked {
                transaction: TransactionId(5),
                of: TransactionId(4),
            },
            StatusCode::CONFLICT,
        ),
        (
            OpError::NotSeparable {
                transaction: TransactionId(5),
                from: TransactionId(4),
            },
            StatusCode::CONFLICT,
        ),
        (
            OpError::SeparationWouldCountTwice {
                transaction: TransactionId(5),
                from: TransactionId(4),
                transactions: vec![TransactionId(5), TransactionId(6)],
                cause: crate::storage::CountedTwice::Reported,
            },
            StatusCode::CONFLICT,
        ),
        (
            OpError::UndoKeptNotCounted {
                batch: BatchId(3),
                transaction: TransactionId(5),
                of: TransactionId(4),
            },
            StatusCode::CONFLICT,
        ),
        (
            OpError::ExclusionWouldCountTwice {
                import: crate::storage::ImportId(2),
                transactions: vec![TransactionId(1), TransactionId(3)],
            },
            StatusCode::CONFLICT,
        ),
    ];
    for (error, expected) in cases {
        let code = error.code();
        let (status, text) = body(answer::<()>(Err(error))).await;
        assert_eq!(status, expected, "{code}");
        assert!(
            text.starts_with(&format!(r#"{{"ok":false,"error":{{"code":"{code}""#)),
            "{text}"
        );
    }
}

#[tokio::test]
async fn a_refusal_carries_its_code_for_the_log_and_a_failure_or_a_success_carries_none() {
    let refused = answer::<()>(Err(OpError::KeyUnknown));
    assert!(matches!(
        refused.extensions().get::<Refused>(),
        Some(Refused("key_unknown"))
    ));
    let failed = answer::<()>(Err(OpError::Internal("disk full".into())));
    assert!(failed.extensions().get::<Refused>().is_none());
    assert!(answer(Ok(1)).extensions().get::<Refused>().is_none());
}

#[test]
fn a_backup_is_made_before_an_upgrade_only_of_a_database_that_holds_a_schema() {
    use crate::storage::{NewerDatabase, Schema};
    assert_eq!(upgrade_from(&Schema::Behind { found: 0, known: 1 }), None);
    assert_eq!(
        upgrade_from(&Schema::Behind { found: 1, known: 3 }),
        Some((1, 3))
    );
    assert_eq!(upgrade_from(&Schema::Current), None);
    assert_eq!(
        upgrade_from(&Schema::Newer(NewerDatabase { found: 2, known: 1 })),
        None
    );
}

#[tokio::test]
async fn temporary_backup_files_are_removed_from_both_folders_at_start() {
    let data = tempfile::tempdir().unwrap();
    let backups = data.path().join("backups");
    std::fs::create_dir(&backups).unwrap();
    let left = [
        backups.join("bagang-backup-20251206T054640.000Z.db.tmp-0123456789abcdef"),
        data.path().join("bagang.db.tmp-0123456789abcdef"),
    ];
    for file in &left {
        std::fs::write(file, b"partial").unwrap();
    }
    let _server = Server::bind(&settings(data.path(), 0)).await.unwrap();
    for file in &left {
        assert!(!file.exists(), "{file:?}");
    }
}

#[tokio::test]
async fn no_refusal_on_the_rule_path_carries_the_merchant_text_in_its_answer_or_its_log_line() {
    use crate::bank_text::BankText;
    use crate::ops::{
        Agent, Caller, Classification, ClassifyRequest, CreateKeyRequest, classify, create_key,
    };
    use crate::storage::{KeyKind, Opened, testing};

    let (captured, _guard) = crate::captured_log::capture();

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(DATABASE_FILE);
    let Opened::Ready(database) = crate::storage::open(&path).unwrap() else {
        panic!("a new database is never newer");
    };
    let connection = testing::add_connection(&path, "item-1", "token");
    let account = testing::add_account(&path, connection, "account-1");
    let first = testing::add_transaction(
        &path,
        account,
        "2026-12-01",
        "SENTINEL MERCHANT 1",
        "posted",
    );
    let now = jiff::Timestamp::from_millisecond(1_765_000_000_000).unwrap();
    let request = CreateKeyRequest {
        name: "claude".to_owned(),
        kind: KeyKind::Full,
    };
    let key = create_key(&database, Caller::Owner, request, now)
        .await
        .unwrap();
    let caller = Caller::Agent(Agent {
        id: key.id,
        name: key.name,
        kind: KeyKind::Full,
    });
    let send = |transaction, text: &str| ClassifyRequest {
        transactions: vec![Classification::Merchant {
            transaction,
            category: CategoryId(1),
            merchant_text: BankText::new(text.to_owned()),
        }],
        preview: false,
    };
    let mut seen = String::new();
    let mut codes = Vec::new();
    for text in ["S\u{200b}E", "SENTINEL ELSEWHERE"] {
        let request = send(first, text);
        seen.push_str(&format!("{request:?}\n"));
        let error = classify(&database, caller.clone(), request, now)
            .await
            .unwrap_err();
        codes.push(error.code());
        seen.push_str(&format!("{error:?} {error} {}\n", error.hint()));
        seen.push_str(&body(answer::<()>(Err(error))).await.1);
    }
    classify(
        &database,
        caller.clone(),
        send(first, "sentinel merchant"),
        now,
    )
    .await
    .unwrap();
    let second = testing::add_transaction(
        &path,
        account,
        "2026-12-02",
        "SENTINEL MERCHANT 2",
        "posted",
    );
    let error = classify(&database, caller, send(second, "Sentinel  Merchant"), now)
        .await
        .unwrap_err();
    codes.push(error.code());
    seen.push_str(&format!("{error:?} {error} {}\n", error.hint()));
    seen.push_str(&body(answer::<()>(Err(error))).await.1);

    // The router writes the log line of a refusal, so the last one is sent through it too.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let router = super::agent::router(
        address,
        std::sync::Arc::new(database),
        std::sync::Arc::default(),
        super::TIME_LIMIT,
    );
    let serving = tokio::spawn(async move { axum::serve(listener, router).await });
    let answered = reqwest::Client::new()
        .post(format!("http://{address}/op/classify"))
        .header(super::VERSION_HEADER, crate::ops::VERSION)
        .bearer_auth(key.key.expose())
        .json(&serde_json::json!({ "transactions": [{
            "scope": "merchant",
            "transaction": second,
            "category": 1,
            "merchant_text": "Sentinel  Merchant",
        }] }))
        .send()
        .await
        .unwrap();
    seen.push_str(&answered.text().await.unwrap());
    serving.abort();
    let logged = captured.text();
    assert!(logged.contains("rule_exists"), "{logged}");
    seen.push_str(&logged);

    assert_eq!(
        codes,
        [
            "rule_text_too_short",
            "rule_text_does_not_match",
            "rule_exists"
        ]
    );
    assert!(!seen.to_lowercase().contains("sentinel"), "{seen}");
}

#[tokio::test]
async fn a_server_with_stored_plaid_keys_holds_a_client_of_their_environment() {
    let data = tempfile::tempdir().unwrap();
    crate::key_file::write(
        data.path(),
        &crate::key_file::PlaidKeys {
            environment: crate::plaid::Environment::Production,
            client_id: crate::secret::Secret::new("sentinel-client-id".to_owned()),
            secret: crate::secret::Secret::new("sentinel-plaid-secret".to_owned()),
        },
    )
    .unwrap();
    let server = Server::bind(&settings(data.path(), 0)).await.unwrap();
    let client = server.bank.client().expect("a client for the stored keys");
    assert_eq!(client.environment(), crate::plaid::Environment::Production);
}

#[tokio::test]
async fn a_server_with_no_plaid_keys_holds_no_client() {
    let data = tempfile::tempdir().unwrap();
    let server = Server::bind(&settings(data.path(), 0)).await.unwrap();
    assert!(server.bank.client().is_none());
}

#[tokio::test]
async fn a_key_file_that_cannot_be_read_stops_the_start_naming_the_file_and_none_of_its_text() {
    let data = tempfile::tempdir().unwrap();
    std::fs::write(
        data.path().join(crate::data_folder::KEY_FILE),
        "not json sentinel-plaid-secret",
    )
    .unwrap();
    let error = Server::bind(&settings(data.path(), 0)).await.err().unwrap();
    let message = format!("{error} {error:?}");
    assert!(matches!(error, ServerError::KeyFile(_)), "{message}");
    assert!(message.contains(crate::data_folder::KEY_FILE), "{message}");
    assert!(!message.contains("sentinel"), "{message}");
}

#[tokio::test]
async fn a_restore_on_a_running_server_removes_the_connections_it_brings_in_without_a_restart() {
    use crate::plaid::Bank;
    use crate::plaid::tests::{Reply, fixture, serve};
    use crate::sign_in::SignIns;
    use crate::storage::{self, Opened};
    use std::sync::Arc;
    use std::time::Duration;

    let data = tempfile::tempdir().unwrap();
    let path = data.path().join(DATABASE_FILE);
    let Opened::Ready(database) = storage::open(&path).unwrap() else {
        panic!("a new database is never newer");
    };
    let database = Arc::new(database);
    let sql = |text: &str| {
        rusqlite::Connection::open(&path)
            .unwrap()
            .execute_batch(text)
            .unwrap();
    };
    sql(
        "INSERT INTO connections_to_remove (access_token, environment) VALUES ('sentinel-token', 'sandbox')",
    );
    let saved = database
        .backup(&data.path().join("saved"), jiff::Timestamp::now())
        .await
        .unwrap();
    sql("DELETE FROM connections_to_remove");
    let fake = serve(vec![Reply::ok(fixture("item_remove.json"))]).await;
    let bank = Arc::new(Bank::new(Some(fake.client())));
    let sign_ins = Arc::new(SignIns::new(
        Arc::clone(&database),
        Arc::clone(&bank),
        Duration::from_millis(10),
    ));
    sign_ins.resume().await;
    let facts = super::owner::Facts {
        data_dir: data.path().to_path_buf(),
        backups: data.path().join("backups"),
        upgrade: None,
        bank,
        plaid_stand_in: None,
        sign_ins: Arc::clone(&sign_ins),
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let router = super::owner::router(Arc::clone(&database), facts);
    let serving = tokio::spawn(async move { axum::serve(listener, router).await });
    let answered = reqwest::Client::new()
        .post(format!("http://{address}/owner/restore"))
        .header(super::VERSION_HEADER, crate::ops::VERSION)
        .json(&serde_json::json!({ "file": saved }))
        .send()
        .await
        .unwrap();
    assert_eq!(answered.status(), StatusCode::OK);
    for _ in 0..1000 {
        if fake.received() == 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    sign_ins.stop().await;
    serving.abort();
    let requests = fake.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].path, "/item/remove");
    assert_eq!(requests[0].body["access_token"], "sentinel-token");
}

/// Sends `body` to `path` of the owner routes at `address`, and returns the open connection before any answer. Dropping it is a client that leaves.
async fn sent(address: std::net::SocketAddr, path: &str, body: &str) -> tokio::net::TcpStream {
    use tokio::io::AsyncWriteExt;

    let mut stream = tokio::net::TcpStream::connect(address).await.unwrap();
    let request = format!(
        "POST {path} HTTP/1.1\r\nhost: {address}\r\n{}: {}\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{body}",
        super::VERSION_HEADER,
        crate::ops::VERSION,
        body.len()
    );
    stream.write_all(request.as_bytes()).await.unwrap();
    stream
}

/// Serves the owner routes of `database`, whose data folder is `data`, and returns their address and the task that serves them.
async fn owner_server(
    database: &std::sync::Arc<crate::storage::Database>,
    data: &std::path::Path,
    bank: &std::sync::Arc<crate::plaid::Bank>,
    sign_ins: &std::sync::Arc<crate::sign_in::SignIns>,
) -> (
    std::net::SocketAddr,
    tokio::task::JoinHandle<std::io::Result<()>>,
) {
    let facts = super::owner::Facts {
        data_dir: data.to_path_buf(),
        backups: data.join("backups"),
        upgrade: None,
        bank: std::sync::Arc::clone(bank),
        plaid_stand_in: None,
        sign_ins: std::sync::Arc::clone(sign_ins),
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let router = super::owner::router(std::sync::Arc::clone(database), facts);
    let serving = tokio::spawn(async move { axum::serve(listener, router).await });
    (address, serving)
}

/// Restores, on a running server, a backup that holds one connection to remove. The client leaves while the restore runs when `disconnect`, and the data folder cannot be synced after the rename when `sync_fails`. Returns the status when the client waited, the connections to remove the database then holds, and how many removals Plaid was asked for.
async fn restored_on_a_running_server(
    disconnect: bool,
    sync_fails: bool,
) -> (Option<StatusCode>, i64, usize) {
    use crate::plaid::Bank;
    use crate::plaid::tests::{Reply, fixture, serve};
    use crate::sign_in::SignIns;
    use crate::storage::{self, Opened};
    use std::os::unix::fs::PermissionsExt;
    use std::sync::Arc;
    use std::time::Duration;

    let data = tempfile::tempdir().unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    let path = data.path().join(DATABASE_FILE);
    let Opened::Ready(database) = storage::open(&path).unwrap() else {
        panic!("a new database is never newer");
    };
    let database = Arc::new(database);
    let sql = |text: &str| {
        rusqlite::Connection::open(&path)
            .unwrap()
            .execute_batch(text)
            .unwrap();
    };
    sql(
        "INSERT INTO connections_to_remove (access_token, environment) VALUES ('sentinel-token', 'sandbox')",
    );
    let saved = database
        .backup(&elsewhere.path().join("saved"), jiff::Timestamp::now())
        .await
        .unwrap();
    sql("DELETE FROM connections_to_remove");
    let fake = serve(vec![
        Reply::status(500, "{}"),
        Reply::ok(fixture("item_remove.json")),
    ])
    .await;
    let bank = Arc::new(Bank::new(Some(fake.client())));
    let sign_ins = Arc::new(SignIns::new(
        Arc::clone(&database),
        Arc::clone(&bank),
        Duration::from_secs(60),
    ));
    let facts = super::owner::Facts {
        data_dir: data.path().to_path_buf(),
        backups: elsewhere.path().join("backups"),
        upgrade: None,
        bank,
        plaid_stand_in: None,
        sign_ins: Arc::clone(&sign_ins),
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let router = super::owner::router(Arc::clone(&database), facts);
    let serving = tokio::spawn(async move { axum::serve(listener, router).await });
    let mode = |mode| {
        std::fs::set_permissions(data.path(), std::fs::Permissions::from_mode(mode)).unwrap()
    };
    if sync_fails {
        // The folder can be entered and written, and not opened, so only its sync fails.
        mode(0o300);
    }
    let body = serde_json::json!({ "file": saved }).to_string();
    let status = if disconnect {
        // A read still running keeps the restore from closing the readers, so the client leaves while it runs.
        let slow = database.read(|_| std::thread::sleep(Duration::from_millis(1500)));
        let stream = sent(address, "/owner/restore", &body).await;
        tokio::time::sleep(Duration::from_millis(700)).await;
        drop(stream);
        slow.await.unwrap();
        None
    } else {
        let answered = reqwest::Client::new()
            .post(format!("http://{address}/owner/restore"))
            .header(super::VERSION_HEADER, crate::ops::VERSION)
            .body(body)
            .send()
            .await
            .unwrap();
        Some(answered.status())
    };
    for _ in 0..1000 {
        if fake.received() > 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    mode(0o700);
    let kept = rusqlite::Connection::open(&path)
        .unwrap()
        .query_row("SELECT count(*) FROM connections_to_remove", [], |row| {
            row.get(0)
        })
        .unwrap();
    let received = fake.received();
    sign_ins.stop().await;
    serving.abort();
    (status, kept, received)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_restore_whose_client_left_still_removes_the_connections_it_brings_in() {
    assert_eq!(
        restored_on_a_running_server(true, false).await,
        (None, 1, 1)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_restore_that_fails_after_the_rename_still_removes_the_connections_it_brings_in() {
    let (status, kept, asked) = restored_on_a_running_server(false, true).await;
    assert_eq!(status, Some(StatusCode::INTERNAL_SERVER_ERROR));
    assert_eq!((kept, asked), (1, 1));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_connect_whose_client_left_keeps_other_keys_out_until_its_sign_in_is_stored() {
    use crate::ops::{Caller, OpError, SetPlaidKeysRequest, set_plaid_keys};
    use crate::plaid::tests::{Reply, fixture, serve};
    use crate::plaid::{Bank, Environment};
    use crate::secret::Secret;
    use crate::sign_in::SignIns;
    use crate::storage::{self, Opened};
    use std::sync::Arc;
    use std::time::Duration;

    let data = tempfile::tempdir().unwrap();
    let path = data.path().join(DATABASE_FILE);
    let Opened::Ready(database) = storage::open(&path).unwrap() else {
        panic!("a new database is never newer");
    };
    let database = Arc::new(database);
    let created = |token: &str| {
        Reply::ok(
            fixture("link_token_create.json")
                .replace("link-token-placeholder-1", token)
                .replace("2026-12-08T10:30:00Z", "2099-01-01T00:00:00Z"),
        )
    };
    let old = serve(vec![
        created("link-sandbox-sentinel"),
        Reply::ok(fixture("link_token_get_waiting.json")),
    ])
    .await;
    let new = serve(vec![created("link-production-sentinel")]).await;
    let bank = Arc::new(Bank::new(Some(old.client())));
    let sign_ins = Arc::new(SignIns::new(
        Arc::clone(&database),
        Arc::clone(&bank),
        Duration::from_secs(60),
    ));
    let (address, serving) = owner_server(&database, data.path(), &bank, &sign_ins).await;
    // Another writer keeps the new sign-in waiting to be stored while the client leaves.
    let busy = rusqlite::Connection::open(&path).unwrap();
    busy.execute_batch("BEGIN IMMEDIATE").unwrap();
    let stream = sent(address, "/owner/connect_bank", "{}").await;
    for _ in 0..1000 {
        if old.received() == 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    drop(stream);
    tokio::time::sleep(Duration::from_millis(300)).await;
    let storing = set_plaid_keys(
        &database,
        Caller::Owner,
        SetPlaidKeysRequest {
            environment: Environment::Production,
            client_id: Secret::new("sentinel-client-id".to_owned()),
            secret: Secret::new("sentinel-secret".to_owned()),
        },
        &bank,
        data.path(),
        |keys| Ok(new.client_for(keys)),
        jiff::Timestamp::now(),
    );
    let freeing = async {
        tokio::time::sleep(Duration::from_millis(1000)).await;
        busy.execute_batch("COMMIT").unwrap();
    };
    let (stored, ()) = tokio::join!(storing, freeing);
    let refused = stored.unwrap_err();
    assert!(
        matches!(
            refused,
            OpError::PlaidEnvironmentMismatch {
                held: Environment::Sandbox
            }
        ),
        "{refused}"
    );
    // The stored sign-in is watched, although nobody waits for its address.
    for _ in 0..1000 {
        if old.received() == 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    sign_ins.stop().await;
    serving.abort();
    assert_eq!(old.received(), 2);
    assert_eq!(new.received(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_repair_whose_client_left_is_watched() {
    use crate::plaid::Bank;
    use crate::plaid::tests::{Reply, fixture, serve};
    use crate::sign_in::SignIns;
    use crate::storage::{self, Opened, testing};
    use std::sync::Arc;
    use std::time::Duration;

    let data = tempfile::tempdir().unwrap();
    let path = data.path().join(DATABASE_FILE);
    let Opened::Ready(database) = storage::open(&path).unwrap() else {
        panic!("a new database is never newer");
    };
    let database = Arc::new(database);
    let connection = testing::add_connection(&path, "item-1", "sentinel-access-token");
    let fake = serve(vec![
        Reply::ok(
            fixture("link_token_create.json")
                .replace("link-token-placeholder-1", "link-sandbox-sentinel")
                .replace("2026-12-08T10:30:00Z", "2099-01-01T00:00:00Z"),
        ),
        Reply::ok(fixture("link_token_get_repaired.json")),
    ])
    .await;
    let bank = Arc::new(Bank::new(Some(fake.client())));
    let sign_ins = Arc::new(SignIns::new(
        Arc::clone(&database),
        Arc::clone(&bank),
        Duration::from_secs(60),
    ));
    let (address, serving) = owner_server(&database, data.path(), &bank, &sign_ins).await;
    // Another writer keeps the new sign-in waiting to be stored while the client leaves.
    let busy = rusqlite::Connection::open(&path).unwrap();
    busy.execute_batch("BEGIN IMMEDIATE").unwrap();
    let body = serde_json::json!({ "connection": connection }).to_string();
    let stream = sent(address, "/owner/repair_connection", &body).await;
    for _ in 0..1000 {
        if fake.received() == 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    drop(stream);
    tokio::time::sleep(Duration::from_millis(300)).await;
    busy.execute_batch("COMMIT").unwrap();
    for _ in 0..1000 {
        if testing::sign_ins(&path) == [("finished".to_owned(), false)] {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    sign_ins.stop().await;
    serving.abort();
    assert_eq!(testing::sign_ins(&path), [("finished".to_owned(), false)]);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_answer_refused_for_a_connected_bank_removes_the_second_connection_with_no_restart() {
    use crate::plaid::Bank;
    use crate::plaid::tests::{Reply, fixture, serve};
    use crate::sign_in::SignIns;
    use crate::storage::{self, Opened, testing};
    use std::sync::Arc;
    use std::time::Duration;

    for (disconnect, gone) in [(false, false), (true, false), (false, true), (true, true)] {
        // Whether Plaid still knows the first connection decides what the refusal answers.
        let (state, code) = if gone {
            (
                Reply::status(400, fixture("error_item_not_found.json")),
                "connection_removed",
            )
        } else {
            (
                Reply::ok(fixture("item_get_healthy.json")),
                "bank_already_connected",
            )
        };
        let data = tempfile::tempdir().unwrap();
        let path = data.path().join(DATABASE_FILE);
        let Opened::Ready(database) = storage::open(&path).unwrap() else {
            panic!("a new database is never newer");
        };
        let database = Arc::new(database);
        testing::add_connection(&path, "item-1", "sentinel-first-token");
        testing::add_closed_account(&path, "Old", "Placeholder Bank", "0000");
        // The bank of the first connection was named while the second sign-in waited for the owner's answers.
        rusqlite::Connection::open(&path)
            .unwrap()
            .execute_batch(
                "UPDATE provider_connections SET provider_institution = 'institution-placeholder-1';
                 INSERT INTO sign_in_sessions (id, kind, link_token, url, created_at, expires_at, state, access_token, provider_item, provider_institution)
                     VALUES (5, 'connect', 'link-sandbox-sentinel', 'https://sentinel', 1, 2, 'answering', 'sentinel-second-token', 'item-placeholder-1', 'institution-placeholder-1');",
            )
            .unwrap();
        let fake = serve(vec![
            Reply::ok(fixture("accounts_get.json")).after(Duration::from_millis(500)),
            state,
            Reply::ok(fixture("item_remove.json")),
        ])
        .await;
        let bank = Arc::new(Bank::new(Some(fake.client())));
        let sign_ins = Arc::new(SignIns::new(
            Arc::clone(&database),
            Arc::clone(&bank),
            Duration::from_secs(60),
        ));
        let (address, serving) = owner_server(&database, data.path(), &bank, &sign_ins).await;
        let body = serde_json::json!({
            "id": 5,
            "answers": [{ "provider_account": "account-checking-1" }],
        })
        .to_string();
        if disconnect {
            let stream = sent(address, "/owner/answer_sign_in", &body).await;
            for _ in 0..1000 {
                if fake.received() == 1 {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            drop(stream);
        } else {
            let answered = reqwest::Client::new()
                .post(format!("http://{address}/owner/answer_sign_in"))
                .header(super::VERSION_HEADER, crate::ops::VERSION)
                .body(body)
                .send()
                .await
                .unwrap();
            assert_eq!(answered.status(), StatusCode::CONFLICT);
            let answered = answered.text().await.unwrap();
            assert!(answered.contains(code), "{answered}");
            assert!(!answered.contains("sentinel"), "{answered}");
        }
        let kept = || -> i64 {
            rusqlite::Connection::open(&path)
                .unwrap()
                .query_row("SELECT count(*) FROM connections_to_remove", [], |row| {
                    row.get(0)
                })
                .unwrap()
        };
        for _ in 0..1000 {
            if fake.received() == 3 && kept() == 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        sign_ins.stop().await;
        serving.abort();
        assert_eq!(kept(), 0);
        assert_eq!(testing::sign_ins(&path), [("expired".to_owned(), false)]);
        let asked = fake.requests();
        assert_eq!(asked[1].path, "/item/get");
        assert_eq!(asked[1].body["access_token"], "sentinel-first-token");
        assert_eq!(asked[2].path, "/item/remove");
        assert_eq!(asked[2].body["access_token"], "sentinel-second-token");
    }
}

/// The owner's command closes an account of a connected bank that its lists have left out for more than 24 hours, and not while no Plaid keys are stored, because the status then names no such account (ADR-0024 decision 13).
#[tokio::test(flavor = "multi_thread")]
async fn the_owner_route_closes_an_unlisted_account_only_while_plaid_keys_are_stored() {
    use crate::plaid::Bank;
    use crate::plaid::tests::serve;
    use crate::sign_in::SignIns;
    use crate::storage::{self, Opened, testing};
    use std::sync::Arc;
    use tokio::io::AsyncReadExt;

    let fake = serve(vec![]).await;
    for (client, status, answer) in [
        (Some(fake.client()), "200", "\"closed\":true"),
        (None, "409", "\"account_connected\""),
    ] {
        let data = tempfile::tempdir().unwrap();
        let path = data.path().join(DATABASE_FILE);
        let Opened::Ready(database) = storage::open(&path).unwrap() else {
            panic!("a new database is never newer");
        };
        let database = Arc::new(database);
        let connection = testing::add_connection(&path, "item-1", "sentinel-access-token");
        let account = testing::add_account(&path, connection, "account-1");
        let now = jiff::Timestamp::now();
        rusqlite::Connection::open(&path)
            .unwrap()
            .execute(
                "UPDATE provider_connections SET history_complete = 1, last_ok_at = ?1",
                [now.as_millisecond()],
            )
            .unwrap();
        let since = now - jiff::SignedDuration::from_hours(25);
        testing::set_left_out(&path, connection, account, since, now);
        let bank = Arc::new(Bank::new(client));
        let sign_ins = Arc::new(SignIns::new(
            Arc::clone(&database),
            Arc::clone(&bank),
            std::time::Duration::from_secs(60),
        ));
        let (address, serving) = owner_server(&database, data.path(), &bank, &sign_ins).await;
        let body = serde_json::json!({ "id": account }).to_string();
        let mut stream = sent(address, "/owner/close_account", &body).await;
        let mut response = Vec::new();
        // The server keeps the connection open, and the answer ends with its JSON object.
        while !response.ends_with(b"}") {
            assert_ne!(stream.read_buf(&mut response).await.unwrap(), 0);
        }
        let response = String::from_utf8(response).unwrap();
        assert!(
            response.starts_with(&format!("HTTP/1.1 {status} ")) && response.contains(answer),
            "{response}"
        );
        assert_eq!(testing::account_closed(&path, account), status == "200");
        serving.abort();
    }
}
