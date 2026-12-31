//! Runs the built `bagang` program, which tests compile without the release mark: its refusals at start (ADR-0017 decisions 2 and 17, ADR-0010 decision 6), its exit codes (ADR-0015 decision 5, ADR-0025 decision 7), and `bagang status` over the owner socket.

use crate::common::{
    Folders, START, Server, VERSION, command, logs, mode, newest_schema_version, set_mode, status,
    stderr, stdout,
};
use crate::seed;
use std::fs;
use std::os::unix::fs::DirBuilderExt;

#[test]
fn an_unmarked_build_refuses_the_default_data_folder() {
    let home = tempfile::tempdir().unwrap();
    let output = command(home.path(), None, &["serve"]).output().unwrap();
    assert!(!output.status.success());
    assert!(
        stderr(&output).contains("BAGANG_DATA_DIR"),
        "{}",
        stderr(&output)
    );
    assert_eq!(fs::read_dir(home.path()).unwrap().count(), 0);
}

#[test]
fn an_unmarked_build_stops_without_a_settings_file_and_prints_the_line_to_add() {
    let home = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let output = command(home.path(), Some(data.path()), &["serve"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    let path = data.path().join("settings.json");
    let message = stderr(&output);
    assert!(message.contains(&path.display().to_string()), "{message}");
    assert!(message.contains(r#"{"port": 12508}"#), "{message}");
    assert!(!path.exists());
}

#[test]
fn an_unmarked_build_refuses_the_default_port() {
    let folders = Folders::with_port(12507);
    let output = folders.run(&["serve"]);
    assert!(!output.status.success());
    assert!(stderr(&output).contains("12507"), "{}", stderr(&output));
}

#[test]
fn no_command_is_a_usage_error() {
    let folders = Folders::new();
    let output = folders.run(&[]);
    assert_eq!(output.status.code(), Some(2), "{}", stderr(&output));
}

#[test]
fn a_deliberate_stop_exits_zero_and_removes_the_owner_socket() {
    let folders = Folders::new();
    let server = Server::start(&folders);
    assert!(folders.socket().exists());
    let status = server.stop();
    assert_eq!(status.code(), Some(0), "{status:?}");
    assert!(!folders.socket().exists());
}

/// Where SQLite keeps the schema version in the database file's header: 4 bytes, big-endian, at offset 60.
const USER_VERSION_OFFSET: usize = 60;

#[test]
fn the_server_creates_the_database_for_the_owner_only_and_starts_again() {
    let folders = Folders::new();
    for _ in 0..2 {
        let server = Server::start(&folders);
        for file in ["bagang.db", "bagang.db-wal", "bagang.db-shm"] {
            assert_eq!(mode(&folders.data.join(file)), 0o600, "{file}");
        }
        assert_eq!(server.stop().code(), Some(0));
    }
    let header = fs::read(folders.data.join("bagang.db")).unwrap();
    assert_eq!(
        header[USER_VERSION_OFFSET..USER_VERSION_OFFSET + 4],
        newest_schema_version().to_be_bytes()
    );
}

#[test]
fn a_newer_database_is_left_as_it_was_and_status_names_both_versions() {
    let folders = Folders::new();
    drop(Server::start(&folders));
    let path = folders.data.join("bagang.db");
    let mut bytes = fs::read(&path).unwrap();
    bytes[USER_VERSION_OFFSET..USER_VERSION_OFFSET + 4].copy_from_slice(&99_u32.to_be_bytes());
    fs::write(&path, &bytes).unwrap();

    let server = Server::start(&folders);
    let reported = status(&folders);
    assert_eq!(reported["database_newer"]["found"], 99, "{reported}");
    assert_eq!(
        reported["database_newer"]["known"],
        newest_schema_version(),
        "{reported}"
    );
    let message = reported["database_newer"]["message"].as_str().unwrap();
    assert!(message.contains("schema version 99"), "{message}");
    assert_eq!(server.stop().code(), Some(0));
    assert_eq!(fs::read(&path).unwrap(), bytes);
}

#[test]
fn the_server_stops_with_a_clear_error_when_the_port_is_taken() {
    let taken = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = taken.local_addr().unwrap().port();
    let folders = Folders::with_port(port);
    let output = folders.run(&["serve"]);
    assert!(!output.status.success());
    let message = stderr(&output);
    assert!(message.contains(&format!("port {port}")), "{message}");
    assert!(message.contains("taken"), "{message}");
    assert!(!folders.data.join("bagang.db").exists());
}

#[test]
fn the_server_refuses_a_socket_path_of_104_bytes_or_more() {
    let root = tempfile::tempdir().unwrap();
    // The socket's path is `<root>/<name>/owner.sock`: the two separators and `owner.sock` take 12 bytes.
    let name = "y".repeat(104 - root.path().as_os_str().len() - 12);
    let data = root.path().join(name);
    assert_eq!(data.join("owner.sock").as_os_str().len(), 104);
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&data)
        .unwrap();
    fs::write(data.join("settings.json"), r#"{"port": 0}"#).unwrap();
    let home = tempfile::tempdir().unwrap();
    let output = command(home.path(), Some(&data), &["serve"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    let message = stderr(&output);
    assert!(message.contains("104"), "{message}");
    assert!(!data.join("owner.sock").exists());
    assert!(!data.join("bagang.db").exists());
}

#[test]
fn the_server_refuses_a_data_folder_that_another_account_can_open() {
    for folder_mode in [0o750, 0o705, 0o755, 0o777] {
        let folders = Folders::new();
        set_mode(&folders.data, folder_mode);
        let output = folders.run(&["serve"]);
        assert!(!output.status.success(), "{folder_mode:o}");
        let message = stderr(&output);
        assert!(
            message.contains(&folders.data.display().to_string()),
            "{message}"
        );
        assert!(message.contains("chmod 700"), "{message}");
        assert!(!folders.data.join("bagang.db").exists());
    }
}

#[test]
fn the_server_refuses_a_database_or_key_file_that_another_account_can_open() {
    for file in ["bagang.db", "plaid-keys.json"] {
        for file_mode in [0o640, 0o604, 0o644] {
            let folders = Folders::new();
            drop(Server::start(&folders));
            let path = folders.data.join(file);
            if !path.exists() {
                fs::write(&path, "{}").unwrap();
            }
            set_mode(&path, file_mode);
            let output = folders.run(&["serve"]);
            assert!(!output.status.success(), "{file} {file_mode:o}");
            let message = stderr(&output);
            assert!(message.contains(&path.display().to_string()), "{message}");
            assert!(message.contains("chmod 600"), "{message}");
        }
    }
}

#[test]
fn status_reports_the_server_version_over_the_owner_socket() {
    let folders = Folders::new();
    let _server = Server::start(&folders);
    let output = folders.run(&["status"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let answer: serde_json::Value = serde_json::from_str(&stdout(&output)).unwrap();
    assert_eq!(answer["ok"], true, "{answer}");
    assert_eq!(answer["data"]["version"], VERSION, "{answer}");
}

#[test]
fn status_without_a_server_exits_3_and_says_how_to_start_it() {
    let folders = Folders::new();
    let output = folders.run(&["status"]);
    assert_eq!(output.status.code(), Some(3), "{}", stderr(&output));
    let message = stderr(&output);
    assert!(message.contains("bagang serve"), "{message}");
    assert!(
        message.contains(&folders.socket().display().to_string()),
        "{message}"
    );
}

#[test]
fn the_server_writes_its_log_to_the_logs_folder() {
    let folders = Folders::new();
    let server = Server::start(&folders);
    let address = server.address.clone();
    assert_eq!(server.stop().code(), Some(0));
    let logs = folders.data.join("logs");
    assert_eq!(mode(&logs), 0o700);
    let files: Vec<_> = fs::read_dir(&logs)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    assert_eq!(files.len(), 1, "{files:?}");
    assert!(
        files[0].starts_with("bagang.") && files[0].ends_with(".log"),
        "{files:?}"
    );
    let log = fs::read_to_string(logs.join(&files[0])).unwrap();
    assert!(log.contains(&address), "{log}");
}

#[test]
fn a_deliberate_stop_does_not_wait_for_a_request_that_never_finishes() {
    use std::io::Write;
    let folders = Folders::new();
    let server = Server::start(&folders);
    let mut stream = std::net::TcpStream::connect(&server.address).unwrap();
    write!(stream, "POST /mcp HTTP/1.1\r\nHost: {}\r\n", server.address).unwrap();
    let mut owner = std::os::unix::net::UnixStream::connect(folders.socket()).unwrap();
    write!(owner, "POST /owner/status HTTP/1.1\r\n").unwrap();
    std::thread::sleep(std::time::Duration::from_millis(200));
    let started = std::time::Instant::now();
    assert_eq!(server.stop().code(), Some(0));
    assert!(
        started.elapsed() < std::time::Duration::from_secs(15),
        "{:?}",
        started.elapsed()
    );
}

#[test]
fn an_owner_command_with_no_server_names_the_service_that_starts_it() {
    let folders = Folders::new();
    let output = folders.run(&["status"]);
    assert_eq!(output.status.code(), Some(3), "{}", stderr(&output));
    assert!(stderr(&output).contains(START), "{}", stderr(&output));
}

#[test]
fn an_agent_command_with_no_server_names_the_service_that_starts_it() {
    let folders = Folders::new();
    let output = folders
        .command(&["history"])
        .env("BAGANG_API_KEY", "bgk_test")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(3), "{}", stderr(&output));
    assert!(stderr(&output).contains(START), "{}", stderr(&output));
}

#[test]
fn a_start_with_a_live_bank_connection_and_no_plaid_keys_writes_one_log_line_about_it() {
    let folders = Folders::new();
    let warnings = || {
        let log = logs(&folders);
        log.lines()
            .filter(|line| line.contains("no Plaid keys are stored"))
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    let server = Server::start(&folders);
    seed::bank(&folders, Some("SENTINEL BANK"), true);
    assert!(server.stop().success());
    assert!(Server::start(&folders).stop().success());
    assert_eq!(
        warnings(),
        Vec::<String>::new(),
        "a start with no connection, and one with a removed connection"
    );

    seed::bank(&folders, Some("SENTINEL BANK"), false);
    assert!(Server::start(&folders).stop().success());
    let lines = warnings();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].contains("WARN"), "{lines:?}");
    assert!(lines[0].contains("count=1"), "{lines:?}");
    assert!(lines[0].contains("bagang bank keys"), "{lines:?}");
    assert!(!lines[0].to_lowercase().contains("sentinel"), "{lines:?}");
}

// Measurement of the loaded rerun.
