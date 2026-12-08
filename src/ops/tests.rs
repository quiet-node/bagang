use super::OpError;
use crate::storage::StorageError;

/// Every variant, so that adding one fails to compile here until it is listed.
fn every_error() -> Vec<OpError> {
    let all = vec![
        OpError::Internal("disk full".into()),
        OpError::KeyNameTaken,
        OpError::KeyNotFound,
    ];
    for error in &all {
        match error {
            OpError::Internal(_) | OpError::KeyNameTaken | OpError::KeyNotFound => {}
        }
    }
    all
}

#[test]
fn codes_are_stable() {
    let mut codes: Vec<&str> = every_error().iter().map(OpError::code).collect();
    codes.sort_unstable();
    assert_eq!(codes, ["internal", "key_name_taken", "key_not_found"]);
}

#[test]
fn codes_are_lower_snake_case() {
    for error in every_error() {
        let code = error.code();
        assert!(
            !code.is_empty() && code.bytes().all(|b| b.is_ascii_lowercase() || b == b'_'),
            "{code}"
        );
    }
}

#[test]
fn a_storage_error_maps_to_its_code() {
    let code = |error: StorageError| OpError::from(error).code();
    assert_eq!(code(StorageError::Internal("disk full".into())), "internal");
    assert_eq!(
        code(StorageError::UpgradeViolation { version: 2 }),
        "internal"
    );
    assert_eq!(code(StorageError::KeyNameTaken), "key_name_taken");
    assert_eq!(code(StorageError::KeyNotFound), "key_not_found");
}

#[test]
fn an_internal_error_carries_no_source_text() {
    let error = OpError::from(StorageError::Internal("disk full at /var/data".into()));
    assert_eq!(error.to_string(), "internal error");
    let error = OpError::from(StorageError::UpgradeViolation { version: 2 });
    assert_eq!(error.to_string(), "internal error");
}
