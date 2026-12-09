use super::{
    INTERNAL_ANSWER, OWNER_SOCKET, Refused, Server, ServerError, answer, bind_owner_socket,
    upgrade_from,
};
use crate::ops::OpError;
use crate::settings::Settings;
use crate::storage::DATABASE_FILE;
use axum::http::StatusCode;
use std::path::Path;

fn settings(data_dir: &Path, port: u16) -> Settings {
    Settings {
        data_dir: data_dir.to_path_buf(),
        port,
        backups_dir: data_dir.join("backups"),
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
        (
            OpError::FileUnreadable {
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
