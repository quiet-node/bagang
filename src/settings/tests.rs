use super::{DEFAULT_PORT, Settings, SettingsError, default_data_dir, load};
use crate::plaid::StandIn;
use std::fs;
use std::path::{Path, PathBuf};
use tempfile::TempDir;

const DEVELOPMENT: bool = false;
const RELEASE: bool = true;

fn write_settings(dir: &Path, text: &str) -> PathBuf {
    let path = dir.join("settings.json");
    fs::write(&path, text).unwrap();
    path
}

fn folder() -> TempDir {
    tempfile::tempdir().unwrap()
}

#[test]
fn a_development_build_needs_the_data_folder_variable() {
    let home = folder();
    let error = load(None, Some(home.path()), DEVELOPMENT).unwrap_err();
    assert!(matches!(error, SettingsError::DataDirRequired), "{error:?}");
    assert!(error.to_string().contains("BAGANG_DATA_DIR"));
    assert_eq!(fs::read_dir(home.path()).unwrap().count(), 0);
}

#[test]
fn an_empty_data_folder_variable_counts_as_unset() {
    let error = load(Some(Path::new("")), None, DEVELOPMENT).unwrap_err();
    assert!(matches!(error, SettingsError::DataDirRequired), "{error:?}");
}

#[test]
fn a_development_build_stops_without_a_settings_file_and_never_writes_one() {
    let data = folder();
    let error = load(Some(data.path()), None, DEVELOPMENT).unwrap_err();
    let path = data.path().join("settings.json");
    assert!(
        matches!(&error, SettingsError::SettingsMissing { path: p } if *p == path),
        "{error:?}"
    );
    let message = error.to_string();
    assert!(message.contains(&path.display().to_string()), "{message}");
    assert!(message.contains(r#"{"port": 12508}"#), "{message}");
    assert!(!path.exists());
}

#[test]
fn a_development_build_refuses_the_default_port() {
    let data = folder();
    let path = write_settings(data.path(), r#"{"port": 12507}"#);
    let error = load(Some(data.path()), None, DEVELOPMENT).unwrap_err();
    assert!(
        matches!(&error, SettingsError::DefaultPortRefused { path: p } if *p == path),
        "{error:?}"
    );
    let message = error.to_string();
    assert!(message.contains(&path.display().to_string()), "{message}");
    assert!(message.contains(r#"{"port": 12508}"#), "{message}");
}

#[test]
fn a_development_build_refuses_a_settings_file_that_names_no_port() {
    let data = folder();
    write_settings(data.path(), "{}");
    let error = load(Some(data.path()), None, DEVELOPMENT).unwrap_err();
    assert!(
        matches!(error, SettingsError::DefaultPortRefused { .. }),
        "{error:?}"
    );
}

#[test]
fn a_development_build_refuses_the_default_data_folder_named_by_the_variable() {
    let home = folder();
    let default = default_data_dir(home.path());
    fs::create_dir_all(&default).unwrap();
    write_settings(&default, r#"{"port": 12508}"#);
    let error = load(Some(&default), Some(home.path()), DEVELOPMENT).unwrap_err();
    assert!(
        matches!(error, SettingsError::DefaultDataDirRefused { .. }),
        "{error:?}"
    );
    let spelled_differently = home
        .path()
        .join(".")
        .join(default.strip_prefix(home.path()).unwrap());
    let error = load(Some(&spelled_differently), Some(home.path()), DEVELOPMENT).unwrap_err();
    assert!(
        matches!(error, SettingsError::DefaultDataDirRefused { .. }),
        "{error:?}"
    );
}

#[test]
fn a_development_build_runs_with_its_own_folder_and_port() {
    let data = folder();
    write_settings(data.path(), r#"{"port": 12508}"#);
    let settings = load(Some(data.path()), Some(folder().path()), DEVELOPMENT).unwrap();
    assert_eq!(
        settings,
        Settings {
            data_dir: data.path().to_path_buf(),
            port: 12508,
            backups_dir: data.path().join("backups"),
            plaid_stand_in: None,
        }
    );
}

#[test]
fn port_zero_is_accepted_for_tests() {
    let data = folder();
    write_settings(data.path(), r#"{"port": 0}"#);
    let settings = load(Some(data.path()), None, DEVELOPMENT).unwrap();
    assert_eq!(settings.port, 0);
}

#[test]
fn the_backups_folder_is_read_from_the_settings_file() {
    let data = folder();
    let elsewhere = folder();
    write_settings(
        data.path(),
        &format!(
            r#"{{"port": 12508, "backups_folder": {}}}"#,
            serde_json::to_string(&elsewhere.path()).unwrap()
        ),
    );
    let settings = load(Some(data.path()), None, DEVELOPMENT).unwrap();
    assert_eq!(settings.backups_dir, elsewhere.path());

    write_settings(data.path(), r#"{"port": 12508, "backups_folder": "old"}"#);
    let settings = load(Some(data.path()), None, DEVELOPMENT).unwrap();
    assert_eq!(settings.backups_dir, data.path().join("old"));
}

#[test]
fn a_settings_file_that_is_not_the_expected_json_is_refused_with_its_path() {
    let data = folder();
    for text in [
        "not json",
        r#"{"port": "12508"}"#,
        r#"{"port": 70000}"#,
        r#"{"port": -1}"#,
        r#"{"port": 12508, "key": "bagang_full_0000"}"#,
        r#"{"port": 12508, "backups": "typo"}"#,
    ] {
        let path = write_settings(data.path(), text);
        let error = load(Some(data.path()), None, DEVELOPMENT).unwrap_err();
        assert!(
            matches!(&error, SettingsError::Invalid { path: p, .. } if *p == path),
            "{text}: {error:?}"
        );
        assert!(
            error.to_string().contains(&path.display().to_string()),
            "{text}"
        );
    }
}

#[test]
fn a_release_build_uses_the_default_folder_and_port() {
    let home = folder();
    let settings = load(None, Some(home.path()), RELEASE).unwrap();
    let default = default_data_dir(home.path());
    assert_eq!(
        settings,
        Settings {
            data_dir: default.clone(),
            port: DEFAULT_PORT,
            backups_dir: default.join("backups"),
            plaid_stand_in: None,
        }
    );
    assert!(!default.exists());
}

#[test]
fn a_release_build_accepts_the_default_port_in_its_settings_file() {
    let data = folder();
    write_settings(data.path(), r#"{"port": 12507}"#);
    let settings = load(Some(data.path()), None, RELEASE).unwrap();
    assert_eq!(settings.port, DEFAULT_PORT);
    assert_eq!(settings.data_dir, data.path());
}

#[test]
fn a_release_build_with_no_home_and_no_variable_stops() {
    let error = load(None, None, RELEASE).unwrap_err();
    assert!(matches!(error, SettingsError::NoHome), "{error:?}");
}

#[test]
fn the_default_data_folder_is_the_system_folder_for_application_data() {
    let folder = default_data_dir(Path::new("/home/owner"));
    if cfg!(target_os = "macos") {
        assert_eq!(
            folder,
            Path::new("/home/owner/Library/Application Support/bagang")
        );
    } else {
        assert_eq!(folder, Path::new("/home/owner/.local/share/bagang"));
    }
}

#[test]
fn a_development_build_reads_the_local_stand_in_for_plaid() {
    let data = folder();
    for address in ["127.0.0.1:9000", "[::1]:9000"] {
        write_settings(
            data.path(),
            &format!(r#"{{"port": 12508, "plaid_stand_in": "{address}"}}"#),
        );
        let settings = load(Some(data.path()), None, DEVELOPMENT).unwrap();
        assert!(settings.plaid_stand_in.is_some(), "{address}");
        assert_eq!(settings.plaid_stand_in, StandIn::parse(address));
    }
}

/// Arrays nested deeper than the limit of the JSON reader.
fn nested() -> String {
    format!("{}{}", "[".repeat(1000), "]".repeat(1000))
}

#[test]
fn a_stand_in_that_is_not_a_loopback_address_with_a_port_is_refused_and_never_printed() {
    let data = folder();
    for value in [
        r#""localhost:9000""#,
        r#""sentinel.example.com:9000""#,
        r#""192.168.1.10:9000""#,
        r#""0.0.0.0:9000""#,
        r#""127.0.0.1""#,
        r#""127.0.0.1:0""#,
        r#""127.0.0.1:12507""#,
        r#""http://127.0.0.1:9000""#,
        r#""sentinel-client-id:sentinel-plaid-secret@127.0.0.1:9000""#,
        r#""""#,
        "null",
        "9000",
        "true",
        r#"["sentinel-plaid-secret"]"#,
        r#"{"sentinel-plaid-secret": 1}"#,
        "1e999",
        r#""\ud800""#,
        &nested(),
    ] {
        let path = write_settings(
            data.path(),
            &format!(r#"{{"port": 12508, "plaid_stand_in": {value}}}"#),
        );
        let error = load(Some(data.path()), None, DEVELOPMENT).unwrap_err();
        assert!(
            matches!(&error, SettingsError::StandInInvalid { path: p } if *p == path),
            "{value}: {error:?}"
        );
        let message = error.to_string();
        assert!(message.contains(&path.display().to_string()), "{message}");
        assert!(message.contains("plaid_stand_in"), "{message}");
        assert!(
            message.contains("a port other than 0 and 12507"),
            "{message}"
        );
        for printed in [message, format!("{error:?}")] {
            assert!(!printed.contains("sentinel"), "{printed}");
            assert!(!printed.contains("192.168.1.10"), "{printed}");
        }
    }
}

#[test]
fn a_release_build_refuses_the_stand_in_whatever_its_value() {
    let data = folder();
    for value in [
        r#""127.0.0.1:9000""#,
        r#""[::1]:9000""#,
        r#""sentinel-client-id:sentinel-plaid-secret@127.0.0.1:9000""#,
        r#""""#,
        "null",
        "9000",
        "1e999",
        r#""\ud800""#,
        &nested(),
    ] {
        let path = write_settings(data.path(), &format!(r#"{{"plaid_stand_in": {value}}}"#));
        let error = load(Some(data.path()), None, RELEASE).unwrap_err();
        assert!(
            matches!(&error, SettingsError::StandInRefused { path: p } if *p == path),
            "{value}: {error:?}"
        );
        let message = error.to_string();
        assert!(message.contains(&path.display().to_string()), "{message}");
        assert!(message.contains("plaid_stand_in"), "{message}");
        assert!(!message.contains("sentinel"), "{message}");
    }
}
