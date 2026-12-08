use super::{Caller, OpError, Status, StatusRequest, VERSION, status};
use crate::storage::StorageError;

/// Every variant, so that adding one fails to compile here until it is listed.
fn every_error() -> Vec<OpError> {
    let all = vec![
        OpError::Internal("disk full".into()),
        OpError::KeyNameTaken,
        OpError::KeyNotFound,
        OpError::HostRefused,
        OpError::OriginRefused,
        OpError::UnknownOperation,
        OpError::InvalidRequest,
        OpError::VersionMissing { server: "0.0.1" },
        OpError::VersionMismatch {
            tool: "0.0.2".to_owned(),
            server: "0.0.1",
        },
    ];
    for error in &all {
        match error {
            OpError::Internal(_)
            | OpError::KeyNameTaken
            | OpError::KeyNotFound
            | OpError::HostRefused
            | OpError::OriginRefused
            | OpError::UnknownOperation
            | OpError::InvalidRequest
            | OpError::VersionMissing { .. }
            | OpError::VersionMismatch { .. } => {}
        }
    }
    all
}

#[test]
fn codes_are_stable() {
    let mut codes: Vec<&str> = every_error().iter().map(OpError::code).collect();
    codes.sort_unstable();
    assert_eq!(
        codes,
        [
            "host_refused",
            "internal",
            "invalid_request",
            "key_name_taken",
            "key_not_found",
            "origin_refused",
            "unknown_operation",
            "version_mismatch",
            "version_missing",
        ]
    );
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

#[test]
fn every_error_has_a_hint() {
    for error in every_error() {
        assert!(!error.hint().is_empty(), "{}", error.code());
    }
}

#[test]
fn a_version_mismatch_names_both_versions_and_the_restart_command() {
    let error = OpError::VersionMismatch {
        tool: "0.0.2".to_owned(),
        server: "0.0.1",
    };
    let message = error.to_string();
    assert!(
        message.contains("0.0.2") && message.contains("0.0.1"),
        "{message}"
    );
    assert!(error.hint().contains("brew services restart bagang"));
    let error = OpError::VersionMissing { server: "0.0.1" };
    assert!(error.to_string().contains("0.0.1"));
}

#[test]
fn status_reports_the_engine_version_to_the_owner() {
    assert_eq!(
        status(Caller::Owner, StatusRequest {}).unwrap(),
        Status { version: VERSION }
    );
    assert_eq!(VERSION, env!("CARGO_PKG_VERSION"));
}

#[test]
fn the_status_request_refuses_an_unknown_field() {
    assert!(serde_json::from_str::<StatusRequest>("{}").is_ok());
    assert!(serde_json::from_str::<StatusRequest>(r#"{"extra": 1}"#).is_err());
}
