use super::{KeyFileError, PlaidKeys, read, write};
use crate::data_folder::KEY_FILE;
use crate::plaid::Environment;
use crate::secret::Secret;
use std::error::Error as _;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

const CLIENT_ID: &str = "sentinel-client-id";
const SECRET: &str = "sentinel-plaid-secret";

fn keys(environment: Environment) -> PlaidKeys {
    PlaidKeys {
        environment,
        client_id: Secret::new(CLIENT_ID.to_owned()),
        secret: Secret::new(SECRET.to_owned()),
    }
}

fn mode(path: &Path) -> u32 {
    fs::metadata(path).unwrap().permissions().mode() & 0o777
}

/// Everything an error can print: its message, its `Debug`, and every source in its chain.
fn everything_printed(error: &KeyFileError) -> String {
    let mut printed = format!("{error} {error:?}");
    let mut source = error.source();
    while let Some(cause) = source {
        printed.push_str(&format!(" {cause} {cause:?}"));
        source = cause.source();
    }
    printed
}

#[test]
fn a_data_folder_with_no_key_file_holds_no_keys() {
    let dir = tempfile::tempdir().unwrap();
    assert!(read(dir.path()).unwrap().is_none());
}

#[test]
fn written_keys_are_read_back_with_their_environment() {
    for environment in [Environment::Sandbox, Environment::Production] {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), &keys(environment)).unwrap();
        let read = read(dir.path()).unwrap().unwrap();
        assert_eq!(read.environment, environment);
        assert_eq!(read.client_id.expose(), CLIENT_ID);
        assert_eq!(read.secret.expose(), SECRET);
    }
}

#[test]
fn the_key_file_is_for_the_owners_account_only_and_no_temporary_file_is_left() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), &keys(Environment::Sandbox)).unwrap();
    assert_eq!(mode(&dir.path().join(KEY_FILE)), 0o600);
    let names: Vec<_> = fs::read_dir(dir.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(names, [KEY_FILE]);
}

#[test]
fn a_key_file_the_owner_placed_by_hand_is_read() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join(KEY_FILE),
        r#"{"environment": "production", "client_id": "sentinel-client-id", "secret": "sentinel-plaid-secret"}"#,
    )
    .unwrap();
    let read = read(dir.path()).unwrap().unwrap();
    assert_eq!(read.environment, Environment::Production);
    assert_eq!(read.client_id.expose(), CLIENT_ID);
    assert_eq!(read.secret.expose(), SECRET);
}

#[test]
fn a_file_that_is_not_a_key_file_is_refused_by_its_name_printing_none_of_it() {
    for text in [
        "not json sentinel-plaid-secret",
        r#"{"environment": "sandbox", "client_id": "sentinel-client-id"}"#,
        r#"{"environment": "development", "client_id": "sentinel-client-id", "secret": "sentinel-plaid-secret"}"#,
        r#"{"environment": "sandbox", "client_id": "sentinel-client-id", "secret": "sentinel-plaid-secret", "sentinel-extra": 1}"#,
        r#"{"environment": "sandbox", "client_id": "", "secret": "sentinel-plaid-secret"}"#,
        r#"{"environment": "sandbox", "client_id": "sentinel-client-id", "secret": ""}"#,
        r#"{"environment": "sandbox", "client_id": ["sentinel-client-id"], "secret": "sentinel-plaid-secret"}"#,
    ] {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(KEY_FILE), text).unwrap();
        let error = read(dir.path()).unwrap_err();
        let printed = everything_printed(&error);
        assert!(printed.contains(KEY_FILE), "{printed}");
        assert!(!printed.contains("sentinel"), "{text}: {printed}");
    }
}

#[test]
fn new_keys_replace_the_stored_ones() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), &keys(Environment::Sandbox)).unwrap();
    let replacement = PlaidKeys {
        environment: Environment::Sandbox,
        client_id: Secret::new("sentinel-other-id".to_owned()),
        secret: Secret::new("sentinel-other-secret".to_owned()),
    };
    write(dir.path(), &replacement).unwrap();
    let read = read(dir.path()).unwrap().unwrap();
    assert_eq!(read.client_id.expose(), "sentinel-other-id");
    assert_eq!(read.secret.expose(), "sentinel-other-secret");
    assert_eq!(mode(&dir.path().join(KEY_FILE)), 0o600);
}

#[test]
fn a_temporary_file_left_by_an_interrupted_write_is_never_reused() {
    let dir = tempfile::tempdir().unwrap();
    let left = dir.path().join(format!("{KEY_FILE}.new"));
    fs::write(&left, "left over").unwrap();
    fs::set_permissions(&left, fs::Permissions::from_mode(0o644)).unwrap();
    write(dir.path(), &keys(Environment::Sandbox)).unwrap();
    assert!(!left.exists());
    assert_eq!(mode(&dir.path().join(KEY_FILE)), 0o600);
    assert!(read(dir.path()).unwrap().is_some());
}

#[test]
fn a_key_file_that_cannot_be_written_is_reported_by_its_folder() {
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("missing");
    let error = write(&missing, &keys(Environment::Sandbox)).unwrap_err();
    assert!(matches!(error, KeyFileError::Io { .. }), "{error:?}");
    assert!(!everything_printed(&error).contains("sentinel"));
}

#[test]
fn keys_print_no_secret() {
    let printed = format!("{:?}", keys(Environment::Sandbox));
    assert!(!printed.contains("sentinel"), "{printed}");
}
