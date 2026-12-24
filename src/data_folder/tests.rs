use super::{DataFolderError, KEY_FILE, prepare};
use crate::storage::DATABASE_FILE;
use std::ffi::OsStr;
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;

/// Each permission bit that lets an account other than the owner's open a file or folder.
const OTHER_ACCOUNT_BITS: [u32; 6] = [0o040, 0o020, 0o010, 0o004, 0o002, 0o001];

fn mode(path: &Path) -> u32 {
    fs::metadata(path).unwrap().permissions().mode() & 0o777
}

fn set_mode(path: &Path, mode: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

/// A data folder that only the owner can open, inside a temporary folder.
fn private_folder() -> (tempfile::TempDir, PathBuf) {
    let root = tempfile::tempdir().unwrap();
    let data = root.path().join("data");
    fs::DirBuilder::new().mode(0o700).create(&data).unwrap();
    (root, data)
}

#[test]
fn a_missing_data_folder_is_created_for_the_owner_only() {
    let root = tempfile::tempdir().unwrap();
    let data = root.path().join("bagang");
    prepare(&data).unwrap();
    assert_eq!(mode(&data), 0o700);
}

#[test]
fn a_private_folder_with_no_database_and_no_key_file_is_accepted() {
    let (_root, data) = private_folder();
    prepare(&data).unwrap();
}

#[test]
fn a_private_folder_with_a_private_database_and_key_file_is_accepted() {
    let (_root, data) = private_folder();
    for file in [DATABASE_FILE, KEY_FILE] {
        fs::write(data.join(file), "").unwrap();
        set_mode(&data.join(file), 0o600);
    }
    prepare(&data).unwrap();
}

#[test]
fn a_data_folder_that_another_account_can_open_is_refused() {
    for bit in OTHER_ACCOUNT_BITS {
        let (_root, data) = private_folder();
        set_mode(&data, 0o700 | bit);
        let error = prepare(&data).unwrap_err();
        assert!(
            matches!(&error, DataFolderError::Exposed { path, .. } if *path == data),
            "{bit:o} {error:?}"
        );
        let message = error.to_string();
        assert!(message.contains(&data.display().to_string()), "{message}");
        assert!(message.contains("chmod 700"), "{message}");
    }
}

#[test]
fn a_database_or_key_file_that_another_account_can_open_is_refused() {
    for file in [DATABASE_FILE, KEY_FILE] {
        for bit in OTHER_ACCOUNT_BITS {
            let (_root, data) = private_folder();
            let path = data.join(file);
            fs::write(&path, "").unwrap();
            set_mode(&path, 0o600 | bit);
            let error = prepare(&data).unwrap_err();
            assert!(
                matches!(&error, DataFolderError::Exposed { path: exposed, .. } if *exposed == path),
                "{file} {bit:o} {error:?}"
            );
            let message = error.to_string();
            assert!(message.contains(&path.display().to_string()), "{message}");
            assert!(message.contains("chmod 600"), "{message}");
        }
    }
}

#[test]
fn the_check_follows_a_link_to_the_file_it_names() {
    let (root, data) = private_folder();
    let target = root.path().join("elsewhere.db");
    fs::write(&target, "").unwrap();
    set_mode(&target, 0o644);
    std::os::unix::fs::symlink(&target, data.join(DATABASE_FILE)).unwrap();
    assert!(matches!(
        prepare(&data),
        Err(DataFolderError::Exposed { .. })
    ));
}

#[test]
fn a_data_folder_path_that_is_a_file_is_refused() {
    let root = tempfile::tempdir().unwrap();
    let data = root.path().join("data");
    fs::write(&data, "").unwrap();
    assert!(matches!(prepare(&data), Err(DataFolderError::Io { .. })));
}

/// Runs the command that `error` prints with `sh`, from the folder `from`.
fn run_printed_command(error: &DataFolderError, from: &Path) {
    let message = error.to_string();
    let (_, command) = message.split_once(": run ").unwrap();
    let status = Command::new("sh")
        .args(["-c", command])
        .current_dir(from)
        .status()
        .unwrap();
    assert!(status.success(), "{command}");
}

#[test]
fn the_printed_command_changes_exactly_the_folder_it_names() {
    let root = tempfile::tempdir().unwrap();
    let names = ["owner's \"bank\" $HOME data", "owner's", "owners", "data"];
    for name in names {
        fs::create_dir(root.path().join(name)).unwrap();
        set_mode(&root.path().join(name), 0o755);
    }
    let error = prepare(&root.path().join(names[0])).unwrap_err();
    run_printed_command(&error, root.path());
    let modes = names.map(|name| mode(&root.path().join(name)));
    assert_eq!(modes, [0o700, 0o755, 0o755, 0o755]);
}

#[test]
fn the_printed_command_reads_a_leading_dash_as_part_of_the_path() {
    let root = tempfile::tempdir().unwrap();
    let data = root.path().join("-R data");
    fs::create_dir(&data).unwrap();
    set_mode(&data, 0o755);
    let error = DataFolderError::Exposed {
        path: PathBuf::from("-R data"),
        mode: 0o755,
        fix: 0o700,
    };
    run_printed_command(&error, root.path());
    assert_eq!(mode(&data), 0o700);
}

#[test]
fn a_path_that_is_not_utf_8_gets_the_mode_to_set_and_no_command() {
    let error = DataFolderError::Exposed {
        path: PathBuf::from(OsStr::from_bytes(b"bank-\xff")),
        mode: 0o755,
        fix: 0o700,
    };
    let message = error.to_string();
    assert!(message.contains("set its mode to 700"), "{message}");
    assert!(!message.contains("chmod"), "{message}");
}
