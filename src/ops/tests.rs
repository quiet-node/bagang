use super::backup::{BackupMade, NOTICE};
use super::{
    Agent, BackupFailure, BackupRequest, Backups, BeforeChange, Caller, CategoriesRequest, Change,
    Classification, ClassifyRequest, CloseAccountRequest, CreateAccountRequest, CreateKeyRequest,
    EditCategoriesRequest, ExcludeImportRequest, HistoryRequest, ImportCsvRequest,
    ImportOfxRequest, ListAccountsRequest, ListKeysRequest, NewerReport, OpError, OpenSignIn,
    RemoveKeyRequest, RestoreRequest, Status, StatusRequest, UnreadableRow, VERSION,
    WorkQueueRequest, backup, categories_and_rules, check_restore, classify, close_account,
    create_account, create_key, edit_categories, exclude_import, history, import_csv, import_ofx,
    list_accounts, list_keys, remove_key, restore, status, work_queue,
};
use super::{CorrectRequest, Correction, correct};
use super::{FindRequest, SyncStatusRequest, accounts_and_sync_status, find_transactions};
use super::{OverviewRequest, overview};
use super::{OwnerUndoRequest, UndoRequest, owner_undo, undo};
use crate::import::csv::{CsvError, Problem, Unreadable};
use crate::money::ParseAmountError;
use crate::plaid::{Environment, PlaidCode};
use crate::storage::{
    self, BackupError, BatchId, CategoryId, CategoryKind, CategoryRequestId, ConnectionId,
    DATABASE_FILE, Database, KeyId, KeyKind, NewerDatabase, Opened, RestoreError, RuleId,
    SafetyBackup, SignInId, SignInKind, SignInState, StorageError, TransactionId,
};
use std::collections::BTreeSet;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;

/// Every variant, so that adding one fails to compile here until it is listed.
fn every_error() -> Vec<OpError> {
    let all = vec![
        OpError::Internal("disk full".into()),
        OpError::KeyNameTaken,
        OpError::KeyNotFound,
        OpError::KeyNameInvalid,
        OpError::KeyMissing,
        OpError::KeyUnknown,
        OpError::KeyRemoved {
            name: "claude".to_owned(),
        },
        OpError::NotAllowed,
        OpError::HostRefused,
        OpError::OriginRefused,
        OpError::UnknownOperation,
        OpError::InvalidRequest,
        OpError::VersionMissing { server: "0.0.1" },
        OpError::VersionMismatch {
            tool: "0.0.2".to_owned(),
            server: "0.0.1",
        },
        OpError::BackupsUnreachable {
            folder: PathBuf::from("/Volumes/backup-disk"),
        },
        OpError::DiskFull {
            folder: PathBuf::from("/Volumes/backup-disk"),
            left: None,
            source: "full".into(),
        },
        OpError::BackupInvalid {
            file: PathBuf::from("/tmp/notes.txt"),
            reason: "it is not a database",
        },
        OpError::BackupNewer { found: 2, known: 1 },
        OpError::BackupEnvironmentMismatch {
            backup: Environment::Sandbox,
            keys: Environment::Production,
        },
        OpError::DatabaseNewer { found: 2, known: 1 },
        OpError::RestoreLosesConnections {
            connections: vec![ConnectionId(4), ConnectionId(7)],
        },
        OpError::RemovalNotConfirmed {
            connection: ConnectionId(4),
        },
        OpError::CategoryNameInvalid,
        OpError::CategoryNameTaken,
        OpError::CategoryRequestWaiting {
            id: CategoryRequestId(3),
        },
        OpError::CategoryRequestNotFound {
            id: CategoryRequestId(3),
        },
        OpError::CategoryRequestNotWaiting {
            id: CategoryRequestId(3),
            state: crate::storage::RequestState::Lapsed,
        },
        OpError::RequestTooLarge,
        OpError::TimedOut,
        OpError::AccountNameInvalid,
        OpError::AccountNotFound,
        OpError::AccountClosed,
        OpError::ImportNotFound,
        OpError::PlaidOnly,
        OpError::FileUnreadable {
            file: PathBuf::from("/tmp/march.ofx"),
        },
        OpError::FileNotRegular {
            file: PathBuf::from("/tmp/march.ofx"),
        },
        OpError::FileTooLarge {
            file: PathBuf::from("/tmp/march.ofx"),
        },
        OpError::FileRefused {
            reason: "the file is not an OFX or QFX file".to_owned(),
        },
        OpError::AccountConnected,
        OpError::CurrencyNotUsd,
        OpError::UnreadableRows {
            rows: vec![UnreadableRow {
                row: 3,
                reason: "the date is not a real date in the stated format",
            }],
        },
        OpError::TooManyTransactions,
        OpError::TransactionNotInQueue {
            transaction: TransactionId(4),
        },
        OpError::TransactionNotFound {
            transaction: TransactionId(4),
        },
        OpError::CategoryNotFound {
            category: CategoryId(9),
        },
        OpError::TransferNeedsFullKey {
            category: CategoryId(20),
        },
        OpError::RuleTextTooShort,
        OpError::RuleTextDoesNotMatch {
            transaction: TransactionId(4),
        },
        OpError::RuleExists { rule: RuleId(2) },
        OpError::MerchantCategoryConflict {
            first: TransactionId(4),
            second: TransactionId(5),
        },
        OpError::PlaidKeysRefused {
            code: PlaidCode::parse("INVALID_API_KEYS"),
        },
        OpError::PlaidUnreachable,
        OpError::PlaidTrialConnectionLimit,
        OpError::PlaidEnvironmentMismatch {
            held: Environment::Sandbox,
        },
        OpError::PlaidKeysMissing,
        OpError::SignInWaiting {
            id: SignInId(1),
            stands: None,
        },
        OpError::SignInNotFound,
        OpError::SignInNotWaiting {
            id: SignInId(1),
            state: SignInState::Expired,
        },
        OpError::SignInAnswersInvalid,
        OpError::BankAlreadyConnected {
            connection: ConnectionId(3),
        },
        OpError::ConnectionNotFound,
        OpError::ConnectionReplaced,
        OpError::ConnectionRemoved,
        OpError::AccountOfAnotherBank,
        OpError::AccountReportedAlready,
        OpError::BankAccountChanged,
        OpError::BatchNotFound { batch: BatchId(9) },
        OpError::BatchNotUndoable {
            batch: BatchId(2),
            reason: "an agent undoes only a batch that an agent made with classify, correct, or undo",
        },
        OpError::AlreadyUndone {
            batch: BatchId(2),
            by: BatchId(3),
        },
        OpError::UndoWouldCountTwice {
            batch: BatchId(2),
            transactions: vec![TransactionId(1), TransactionId(2)],
            cause: crate::storage::CountedTwice::Copies,
        },
        OpError::UndoWouldCountTwice {
            batch: BatchId(2),
            transactions: vec![TransactionId(1), TransactionId(2)],
            cause: crate::storage::CountedTwice::Reported,
        },
        OpError::UndoWouldCountTwice {
            batch: BatchId(2),
            transactions: vec![TransactionId(1), TransactionId(2)],
            cause: crate::storage::CountedTwice::KeptCopies,
        },
        OpError::UndoWouldCountTwice {
            batch: BatchId(2),
            transactions: vec![TransactionId(1), TransactionId(2)],
            cause: crate::storage::CountedTwice::Kept,
        },
        OpError::UndoWouldCountTwice {
            batch: BatchId(2),
            transactions: vec![TransactionId(1), TransactionId(2)],
            cause: crate::storage::CountedTwice::Moved,
        },
        OpError::DuplicateOfItself {
            transaction: TransactionId(5),
        },
        OpError::KeptNotCounted {
            of: TransactionId(4),
        },
        OpError::TransactionPending {
            transaction: TransactionId(5),
        },
        OpError::AlreadyMarked {
            transaction: TransactionId(5),
            of: TransactionId(4),
        },
        OpError::NotSeparable {
            transaction: TransactionId(5),
            from: TransactionId(4),
        },
        OpError::SeparationWouldCountTwice {
            transaction: TransactionId(5),
            from: TransactionId(4),
            transactions: vec![TransactionId(5), TransactionId(6)],
            cause: crate::storage::CountedTwice::Reported,
        },
        OpError::SeparationWouldCountTwice {
            transaction: TransactionId(5),
            from: TransactionId(4),
            transactions: vec![TransactionId(4), TransactionId(6)],
            cause: crate::storage::CountedTwice::KeptCopies,
        },
        OpError::UndoKeptNotCounted {
            batch: BatchId(3),
            transaction: TransactionId(5),
            of: TransactionId(4),
        },
        OpError::ExclusionWouldCountTwice {
            import: crate::storage::ImportId(2),
            transactions: vec![TransactionId(1), TransactionId(3)],
        },
        OpError::RuleNotFound { rule: RuleId(4) },
        OpError::CategoryDiffers {
            current: Some(CategoryId(2)),
        },
        OpError::CategoryKindsDiffer {
            category: CategoryId(1),
            into: CategoryId(17),
        },
        OpError::CategoryKindUnchanged {
            category: CategoryId(17),
        },
        OpError::CategoryChanged {
            category: CategoryId(1),
            batch: BatchId(4),
        },
        OpError::CategoryMerged {
            category: CategoryId(18),
            merge: BatchId(5),
        },
        OpError::OldNameTaken {
            category: CategoryId(1),
        },
        OpError::CategoryHoldsMerge {
            category: CategoryId(1),
            merged: CategoryId(3),
            merge: BatchId(6),
        },
    ];
    for error in &all {
        match error {
            OpError::Internal(_)
            | OpError::KeyNameTaken
            | OpError::KeyNotFound
            | OpError::KeyNameInvalid
            | OpError::KeyMissing
            | OpError::KeyUnknown
            | OpError::KeyRemoved { .. }
            | OpError::NotAllowed
            | OpError::HostRefused
            | OpError::OriginRefused
            | OpError::UnknownOperation
            | OpError::InvalidRequest
            | OpError::VersionMissing { .. }
            | OpError::VersionMismatch { .. }
            | OpError::BackupsUnreachable { .. }
            | OpError::DiskFull { .. }
            | OpError::BackupInvalid { .. }
            | OpError::BackupNewer { .. }
            | OpError::BackupEnvironmentMismatch { .. }
            | OpError::DatabaseNewer { .. }
            | OpError::RestoreLosesConnections { .. }
            | OpError::RemovalNotConfirmed { .. } => {}
            OpError::CategoryNameInvalid
            | OpError::CategoryNameTaken
            | OpError::CategoryRequestWaiting { .. }
            | OpError::CategoryRequestNotFound { .. }
            | OpError::CategoryRequestNotWaiting { .. }
            | OpError::RequestTooLarge
            | OpError::TimedOut
            | OpError::CurrencyNotUsd
            | OpError::FileUnreadable { .. }
            | OpError::FileNotRegular { .. }
            | OpError::FileTooLarge { .. }
            | OpError::FileRefused { .. }
            | OpError::UnreadableRows { .. } => {}
            OpError::TooManyTransactions
            | OpError::TransactionNotInQueue { .. }
            | OpError::TransactionNotFound { .. }
            | OpError::CategoryNotFound { .. }
            | OpError::TransferNeedsFullKey { .. }
            | OpError::RuleTextTooShort
            | OpError::RuleTextDoesNotMatch { .. }
            | OpError::RuleExists { .. }
            | OpError::MerchantCategoryConflict { .. } => {}
            OpError::AccountNameInvalid
            | OpError::AccountNotFound
            | OpError::AccountClosed
            | OpError::AccountConnected
            | OpError::ImportNotFound
            | OpError::PlaidOnly => {}
            OpError::PlaidKeysRefused { .. }
            | OpError::PlaidUnreachable
            | OpError::PlaidTrialConnectionLimit
            | OpError::PlaidEnvironmentMismatch { .. } => {}
            OpError::PlaidKeysMissing
            | OpError::SignInWaiting { .. }
            | OpError::SignInNotFound
            | OpError::SignInNotWaiting { .. }
            | OpError::SignInAnswersInvalid => {}
            OpError::BankAlreadyConnected { .. }
            | OpError::ConnectionNotFound
            | OpError::ConnectionReplaced
            | OpError::ConnectionRemoved
            | OpError::AccountOfAnotherBank
            | OpError::AccountReportedAlready
            | OpError::BankAccountChanged => {}
            OpError::BatchNotFound { .. }
            | OpError::BatchNotUndoable { .. }
            | OpError::AlreadyUndone { .. }
            | OpError::UndoWouldCountTwice { .. } => {}
            OpError::DuplicateOfItself { .. }
            | OpError::KeptNotCounted { .. }
            | OpError::TransactionPending { .. }
            | OpError::AlreadyMarked { .. }
            | OpError::NotSeparable { .. }
            | OpError::SeparationWouldCountTwice { .. }
            | OpError::UndoKeptNotCounted { .. }
            | OpError::ExclusionWouldCountTwice { .. } => {}
            OpError::RuleNotFound { .. } | OpError::CategoryDiffers { .. } => {}
            OpError::CategoryKindsDiffer { .. }
            | OpError::CategoryKindUnchanged { .. }
            | OpError::CategoryChanged { .. }
            | OpError::CategoryMerged { .. }
            | OpError::OldNameTaken { .. }
            | OpError::CategoryHoldsMerge { .. } => {}
        }
    }
    all
}

#[test]
fn codes_are_stable() {
    // One entry per code: `every_error` lists `UndoWouldCountTwice` and `SeparationWouldCountTwice` once per cause.
    let mut codes: Vec<&str> = every_error()
        .iter()
        .filter(|error| {
            !matches!(
                error,
                OpError::UndoWouldCountTwice {
                    cause: crate::storage::CountedTwice::Reported
                        | crate::storage::CountedTwice::KeptCopies
                        | crate::storage::CountedTwice::Kept
                        | crate::storage::CountedTwice::Moved,
                    ..
                } | OpError::SeparationWouldCountTwice {
                    cause: crate::storage::CountedTwice::KeptCopies,
                    ..
                }
            )
        })
        .map(OpError::code)
        .collect();
    codes.sort_unstable();
    assert_eq!(
        codes,
        [
            "account_closed",
            "account_connected",
            "account_name_invalid",
            "account_not_found",
            "account_of_another_bank",
            "account_reported_already",
            "already_marked",
            "already_undone",
            "backup_environment_mismatch",
            "backup_invalid",
            "backup_newer",
            "backups_unreachable",
            "bank_account_changed",
            "bank_already_connected",
            "batch_not_found",
            "batch_not_undoable",
            "category_changed",
            "category_differs",
            "category_holds_merge",
            "category_kind_unchanged",
            "category_kinds_differ",
            "category_merged",
            "category_name_invalid",
            "category_name_taken",
            "category_not_found",
            "category_request_not_found",
            "category_request_not_waiting",
            "category_request_waiting",
            "connection_not_found",
            "connection_removed",
            "connection_replaced",
            "currency_not_usd",
            "database_newer",
            "disk_full",
            "duplicate_of_itself",
            "exclusion_would_count_twice",
            "file_not_regular",
            "file_refused",
            "file_too_large",
            "file_unreadable",
            "host_refused",
            "import_not_found",
            "internal",
            "invalid_request",
            "kept_not_counted",
            "key_missing",
            "key_name_invalid",
            "key_name_taken",
            "key_not_found",
            "key_removed",
            "key_unknown",
            "merchant_category_conflict",
            "not_allowed",
            "not_separable",
            "old_name_taken",
            "origin_refused",
            "plaid_environment_mismatch",
            "plaid_keys_missing",
            "plaid_keys_refused",
            "plaid_only",
            "plaid_trial_connection_limit",
            "plaid_unreachable",
            "removal_not_confirmed",
            "request_too_large",
            "restore_loses_connections",
            "rule_exists",
            "rule_not_found",
            "rule_text_does_not_match",
            "rule_text_too_short",
            "separation_would_count_twice",
            "sign_in_answers_invalid",
            "sign_in_not_found",
            "sign_in_not_waiting",
            "sign_in_waiting",
            "timed_out",
            "too_many_transactions",
            "transaction_not_found",
            "transaction_not_in_queue",
            "transaction_pending",
            "transfer_needs_full_key",
            "undo_kept_not_counted",
            "undo_would_count_twice",
            "unknown_operation",
            "unreadable_rows",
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
fn a_csv_refusal_maps_to_its_code() {
    assert_eq!(
        OpError::from(CsvError::CurrencyNotUsd).code(),
        "currency_not_usd"
    );
    let error = OpError::from(CsvError::UnreadableRows(vec![
        Unreadable {
            row: 3,
            problem: Problem::NegativeInColumn,
        },
        Unreadable {
            row: 7,
            problem: Problem::Amount(ParseAmountError::TooManyDecimals),
        },
    ]));
    assert_eq!(error.code(), "unreadable_rows");
    assert_eq!(
        error.to_string(),
        "the file cannot be imported, because these rows cannot be read: row 3 (the debit or credit column holds a negative number), row 7 (the amount has more than two decimal places)"
    );
}

#[test]
fn a_report_of_unreadable_rows_names_the_first_twenty_and_counts_the_rest() {
    let rows = (1..=25)
        .map(|row| UnreadableRow {
            row,
            reason: "the date is not a real date in the stated format",
        })
        .collect();
    let message = OpError::UnreadableRows { rows }.to_string();
    assert!(message.contains("row 20 (the date"), "{message}");
    assert!(!message.contains("row 21 "), "{message}");
    assert!(message.ends_with(", and 5 more rows"), "{message}");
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
    assert_eq!(
        code(StorageError::AccountOfAnotherBank),
        "account_of_another_bank"
    );
    assert_eq!(
        code(StorageError::AccountReportedAlready),
        "account_reported_already"
    );
    assert_eq!(
        code(StorageError::BankAccountChanged),
        "bank_account_changed"
    );
    assert_eq!(code(StorageError::KeyNotFound), "key_not_found");
    assert_eq!(
        code(StorageError::CategoryRequestWaiting(CategoryRequestId(3))),
        "category_request_waiting"
    );
    assert_eq!(code(StorageError::CategoryNameTaken), "category_name_taken");
    assert_eq!(
        code(StorageError::DuplicateOfItself(TransactionId(5))),
        "duplicate_of_itself"
    );
    assert_eq!(
        code(StorageError::KeptNotCounted(TransactionId(4))),
        "kept_not_counted"
    );
    assert_eq!(
        code(StorageError::TransactionPending(TransactionId(5))),
        "transaction_pending"
    );
    assert_eq!(
        code(StorageError::AlreadyMarked {
            transaction: TransactionId(5),
            of: TransactionId(4),
        }),
        "already_marked"
    );
    assert_eq!(
        code(StorageError::NotSeparable {
            transaction: TransactionId(5),
            from: TransactionId(4),
        }),
        "not_separable"
    );
    assert_eq!(
        code(StorageError::UndoKeptNotCounted {
            batch: BatchId(3),
            transaction: TransactionId(5),
            of: TransactionId(4),
        }),
        "undo_kept_not_counted"
    );
    assert_eq!(
        code(StorageError::ExclusionWouldCountTwice {
            import: crate::storage::ImportId(2),
            transactions: vec![TransactionId(1), TransactionId(3)],
        }),
        "exclusion_would_count_twice"
    );
    assert_eq!(
        OpError::from(StorageError::ExclusionWouldCountTwice {
            import: crate::storage::ImportId(2),
            transactions: vec![TransactionId(1), TransactionId(3)],
        })
        .to_string(),
        "excluding import 2 would count one purchase more often than a live source reports it, on transactions 1, 3"
    );
    let hint = OpError::ExclusionWouldCountTwice {
        import: crate::storage::ImportId(2),
        transactions: vec![TransactionId(1), TransactionId(3)],
    }
    .hint();
    for said in [
        "exclude another import that reports one of them first, then exclude this import again",
        "when each of those exclusions is refused too, the import stays live and the count stays as it is",
    ] {
        assert!(hint.contains(said), "{hint}");
    }
    let separation = OpError::from(StorageError::SeparationWouldCountTwice {
        transaction: TransactionId(1),
        from: TransactionId(3),
        transactions: vec![TransactionId(1), TransactionId(4)],
        cause: crate::storage::CountedTwice::Reported,
    });
    assert_eq!(separation.code(), "separation_would_count_twice");
    assert_eq!(
        separation.to_string(),
        "separating transaction 1 from transaction 3 would count one purchase more often than a live source reports it, on transactions 1, 4"
    );
    let refused = OpError::from(StorageError::UndoWouldCountTwice {
        batch: BatchId(7),
        transactions: vec![TransactionId(1), TransactionId(2)],
        cause: crate::storage::CountedTwice::Kept,
    });
    assert_eq!(refused.code(), "undo_would_count_twice");
    let merged = OpError::from(StorageError::CategoryMerged {
        category: CategoryId(18),
        batch: BatchId(5),
    });
    assert_eq!(merged.code(), "category_merged");
    assert_eq!(
        merged.to_string(),
        "undoing the batch would restore category 18, which batch 5 merged into another since"
    );
    assert_eq!(
        refused.to_string(),
        "undoing batch 7 would count one purchase twice, on transactions 1, 2"
    );
}

#[test]
fn a_waiting_request_s_refusal_names_its_identifier() {
    let error = OpError::CategoryRequestWaiting {
        id: CategoryRequestId(3),
    };
    assert!(error.to_string().contains(", 3,"), "{error}");
}

#[test]
fn a_timeout_says_the_outcome_is_unknown_and_a_repeat_is_safe() {
    assert!(OpError::TimedOut.to_string().contains("outcome is unknown"));
    assert!(OpError::TimedOut.hint().contains("again: it is safe"));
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
    let restart = if cfg!(target_os = "macos") {
        "launchctl kickstart -k gui/$(id -u)/com.github.quiet-node.bagang"
    } else {
        "systemctl --user restart bagang.service"
    };
    assert!(error.hint().contains(restart), "{}", error.hint());
    let error = OpError::VersionMissing { server: "0.0.1" };
    assert!(error.to_string().contains("0.0.1"));
}

fn ready(dir: &tempfile::TempDir) -> Database {
    let Opened::Ready(database) = storage::open(&dir.path().join(DATABASE_FILE)).unwrap() else {
        panic!("a new database is never newer");
    };
    database
}

fn now() -> jiff::Timestamp {
    jiff::Timestamp::from_millisecond(1_765_000_000_000).unwrap()
}

#[tokio::test]
async fn status_reports_the_engine_version_and_no_backup_before_the_first() {
    let dir = tempfile::tempdir().unwrap();
    let database = ready(&dir);
    assert_eq!(
        status(&database, Caller::Owner, StatusRequest {}, None)
            .await
            .unwrap(),
        Status {
            version: VERSION,
            database_newer: None,
            backups: Backups::default(),
        }
    );
    assert_eq!(VERSION, env!("CARGO_PKG_VERSION"));
}

#[tokio::test]
async fn status_reports_the_last_backup_the_last_failure_and_the_backup_before_an_upgrade() {
    let dir = tempfile::tempdir().unwrap();
    let database = ready(&dir);
    let backups = dir.path().join("backups");
    backup(&database, Caller::Owner, BackupRequest {}, &backups, now())
        .await
        .unwrap();
    let unreachable = dir.path().join("Volumes/backup-disk/bagang");
    let later = now() + jiff::SignedDuration::from_hours(1);
    backup(
        &database,
        Caller::Owner,
        BackupRequest {},
        &unreachable,
        later,
    )
    .await
    .unwrap_err();
    let upgrade = SafetyBackup {
        file: dir.path().join("bagang-before-upgrade-x.db"),
        in_data_folder: true,
    };
    let reported = status(&database, Caller::Owner, StatusRequest {}, Some(&upgrade))
        .await
        .unwrap();
    assert_eq!(
        reported.backups,
        Backups {
            last_backup_at: Some(now()),
            last_failure: Some(BackupFailure {
                at: later,
                reason: format!(
                    "the backups folder {} cannot be reached",
                    unreachable.display()
                ),
            }),
            before_upgrade: Some(BeforeChange {
                file: upgrade.file.clone(),
                in_data_folder: true,
            }),
        }
    );
}

#[tokio::test]
async fn the_backup_command_names_the_file_and_states_what_it_holds() {
    let dir = tempfile::tempdir().unwrap();
    let database = ready(&dir);
    let backups = dir.path().join("backups");
    let made = backup(&database, Caller::Owner, BackupRequest {}, &backups, now())
        .await
        .unwrap();
    assert_eq!(
        made,
        BackupMade {
            file: backups.join("bagang-backup-20251206T054640.000Z.db"),
            notice: NOTICE,
        }
    );
    assert!(made.file.exists());
    assert!(NOTICE.contains("full transaction history") && NOTICE.contains("encrypted storage"));
}

#[tokio::test]
async fn a_backup_to_a_folder_that_cannot_be_reached_is_refused_with_its_code() {
    let dir = tempfile::tempdir().unwrap();
    let database = ready(&dir);
    let unreachable = dir.path().join("Volumes/backup-disk/bagang");
    let error = backup(
        &database,
        Caller::Owner,
        BackupRequest {},
        &unreachable,
        now(),
    )
    .await
    .unwrap_err();
    assert_eq!(error.code(), "backups_unreachable");
    assert!(error.to_string().contains("Volumes/backup-disk/bagang"));
}

#[test]
fn a_full_disk_names_its_folder_and_what_to_do() {
    let error = OpError::DiskFull {
        folder: PathBuf::from("/Volumes/backup-disk"),
        left: None,
        source: "full".into(),
    };
    assert_eq!(
        error.to_string(),
        "there is not enough free space in /Volumes/backup-disk, so nothing was changed"
    );
    assert_eq!(
        error.hint(),
        "free space on the disk that holds this folder, then run the command again"
    );
}

#[test]
fn a_full_disk_names_the_backup_that_stays_and_never_says_nothing_was_changed_then() {
    let folder = PathBuf::from("/data");
    let left = Some(PathBuf::from("/data/backups/new.db"));
    let full = || StorageError::Internal("no room".into());
    for error in [
        OpError::from(BackupError::DiskFull {
            folder: folder.clone(),
            left: left.clone(),
            source: full(),
        }),
        OpError::from(RestoreError::DiskFull {
            folder: folder.clone(),
            left: left.clone(),
            source: full(),
        }),
    ] {
        assert_eq!(
            error.to_string(),
            "there is not enough free space in /data, so the command did not finish, and the backup it made stays: /data/backups/new.db"
        );
    }
}

#[test]
fn a_full_disk_keeps_its_reason_for_the_log() {
    let full = || StorageError::Internal("no room".into());
    let folder = PathBuf::from("/data");
    for error in [
        OpError::from(BackupError::DiskFull {
            folder: folder.clone(),
            left: None,
            source: full(),
        }),
        OpError::from(RestoreError::DiskFull {
            folder: folder.clone(),
            left: None,
            source: full(),
        }),
        OpError::from(BackupError::Unreachable {
            folder: folder.clone(),
            source: std::io::Error::new(std::io::ErrorKind::StorageFull, "no room"),
        }),
    ] {
        let OpError::DiskFull { source, .. } = &error else {
            panic!("{error:?}")
        };
        assert!(
            crate::scheduler::sources(source.as_ref()).contains("no room"),
            "{error:?}"
        );
        assert!(!error.to_string().contains("no room"), "{error}");
    }
}

#[test]
fn a_backup_error_maps_to_its_code() {
    let code = |error: BackupError| OpError::from(error).code();
    assert_eq!(
        code(BackupError::Unreachable {
            folder: PathBuf::from("/x"),
            source: std::io::ErrorKind::NotFound.into(),
        }),
        "backups_unreachable"
    );
    assert_eq!(
        code(BackupError::Unreachable {
            folder: PathBuf::from("/x"),
            source: std::io::ErrorKind::StorageFull.into(),
        }),
        "disk_full"
    );
    assert_eq!(
        code(BackupError::DiskFull {
            folder: PathBuf::from("/x"),
            left: None,
            source: StorageError::Internal("disk".into()),
        }),
        "disk_full"
    );
    assert_eq!(code(BackupError::CheckFailed), "internal");
    assert_eq!(
        code(BackupError::Storage(StorageError::Internal("disk".into()))),
        "internal"
    );
}

#[tokio::test]
async fn status_reports_a_database_newer_than_the_engine_with_both_versions() {
    let dir = tempfile::tempdir().unwrap();
    let newer = NewerDatabase { found: 9, known: 1 };
    let database = Database::waiting_for_restore(&dir.path().join(DATABASE_FILE), newer);
    let reported = status(&database, Caller::Owner, StatusRequest {}, None)
        .await
        .unwrap();
    assert_eq!(
        reported.database_newer,
        Some(NewerReport {
            found: 9,
            known: 1,
            message: newer.to_string(),
        })
    );
    assert_eq!(reported.backups, Backups::default());
}

#[tokio::test]
async fn the_restore_command_names_the_backup_it_made_and_lists_every_active_key() {
    let dir = tempfile::tempdir().unwrap();
    let database = Arc::new(ready(&dir));
    let backups = dir.path().join("backups");
    let kept = |name: &str| CreateKeyRequest {
        name: name.to_owned(),
        kind: KeyKind::Sorter,
    };
    create_key(&database, Caller::Owner, kept("kept"), now())
        .await
        .unwrap();
    let removed = create_key(&database, Caller::Owner, kept("removed"), now())
        .await
        .unwrap();
    let made = backup(&database, Caller::Owner, BackupRequest {}, &backups, now())
        .await
        .unwrap();
    remove_key(
        &database,
        Caller::Owner,
        RemoveKeyRequest { id: removed.id },
        now(),
    )
    .await
    .unwrap();
    create_key(&database, Caller::Owner, kept("later"), now())
        .await
        .unwrap();
    let later = now() + jiff::SignedDuration::from_mins(1);
    let done = restore(
        &database,
        Caller::Owner,
        RestoreRequest {
            file: made.file,
            lose_connections: Vec::new(),
        },
        dir.path(),
        &backups,
        later,
    )
    .await
    .unwrap();
    let active: Vec<&str> = done
        .active_keys
        .iter()
        .map(|key| key.name.as_str())
        .collect();
    assert_eq!(active, ["kept"]);
    assert!(done.active_keys.iter().all(|key| key.removed_at.is_none()));
    assert!(!done.before_restore.in_data_folder);
    assert!(done.before_restore.file.starts_with(&backups));
    assert!(done.notice.contains("cannot be undone"));
}

#[tokio::test]
async fn a_restore_of_a_file_that_is_not_a_backup_is_refused_with_its_code() {
    let dir = tempfile::tempdir().unwrap();
    let database = Arc::new(ready(&dir));
    let backups = dir.path().join("backups");
    let notes = dir.path().join("notes.txt");
    std::fs::write(&notes, "text").unwrap();
    let error = restore(
        &database,
        Caller::Owner,
        RestoreRequest {
            file: notes,
            lose_connections: Vec::new(),
        },
        dir.path(),
        &backups,
        now(),
    )
    .await
    .unwrap_err();
    assert_eq!(error.code(), "backup_invalid");
    assert!(error.to_string().contains("notes.txt"), "{error}");
}

#[test]
fn a_restore_error_maps_to_its_code() {
    let code = |error: RestoreError| OpError::from(error).code();
    assert_eq!(
        code(RestoreError::NotABackup {
            file: PathBuf::from("/x"),
            reason: "it is not a database",
        }),
        "backup_invalid"
    );
    assert_eq!(
        code(RestoreError::Newer { found: 2, known: 1 }),
        "backup_newer"
    );
    assert_eq!(
        code(RestoreError::SignInWaiting { id: SignInId(4) }),
        "sign_in_waiting"
    );
    let unread = OpError::from(RestoreError::SignInWaiting { id: SignInId(4) }).hint();
    assert!(
        unread.starts_with("look first with bagang sync-status --owner"),
        "{unread}"
    );
    assert!(!unread.contains("same command"), "{unread}");
    assert_eq!(
        code(RestoreError::LosesConnections {
            connections: vec![ConnectionId(4)],
        }),
        "restore_loses_connections"
    );
    assert_eq!(
        code(RestoreError::Backup(BackupError::CheckFailed)),
        "internal"
    );
    assert_eq!(
        code(RestoreError::DiskFull {
            folder: PathBuf::from("/x"),
            left: None,
            source: StorageError::Internal("disk".into()),
        }),
        "disk_full"
    );
    assert_eq!(
        code(RestoreError::Storage(StorageError::Internal("disk".into()))),
        "internal"
    );
    assert_eq!(
        OpError::from(NewerDatabase { found: 3, known: 1 }).code(),
        "database_newer"
    );
}

#[test]
fn the_restore_request_names_one_file_and_refuses_an_unknown_field() {
    let request = serde_json::from_str::<RestoreRequest>(r#"{"file": "/b.db"}"#).unwrap();
    assert_eq!(request.lose_connections, []);
    let request =
        serde_json::from_str::<RestoreRequest>(r#"{"file": "/b.db", "lose_connections": [4, 7]}"#)
            .unwrap();
    assert_eq!(request.lose_connections, [ConnectionId(4), ConnectionId(7)]);
    assert!(serde_json::from_str::<RestoreRequest>("{}").is_err());
    assert!(serde_json::from_str::<RestoreRequest>(r#"{"file": "/b.db", "x": 1}"#).is_err());
}

#[test]
fn the_backup_request_refuses_an_unknown_field() {
    assert!(serde_json::from_str::<BackupRequest>("{}").is_ok());
    assert!(serde_json::from_str::<BackupRequest>(r#"{"folder": "/tmp"}"#).is_err());
}

#[test]
fn the_status_request_refuses_an_unknown_field() {
    assert!(serde_json::from_str::<StatusRequest>("{}").is_ok());
    assert!(serde_json::from_str::<StatusRequest>(r#"{"extra": 1}"#).is_err());
}

/// The callers of the authorization table, in the order of its columns.
fn callers() -> [Caller; 4] {
    let agent = |kind| {
        Caller::Agent(Agent {
            id: KeyId(1),
            name: "agent".to_owned(),
            kind,
        })
    };
    [
        agent(KeyKind::ReadOnly),
        agent(KeyKind::Sorter),
        agent(KeyKind::Full),
        Caller::Owner,
    ]
}

/// The authorization table (ADR-0026 decision 6, ADR-0025 decisions 1 and 3): every operation, and whether a read-only key, a sorter key, a full key, and the owner may run it. A row named `<operation>:<case>` is a request of that operation whose answer differs by key: classify into a transfer category, and the explanation of a transaction's category (ADR-0025 decision 23).
const TABLE: &[(&str, [bool; 4])] = &[
    ("status", [false, false, false, true]),
    ("create_key", [false, false, false, true]),
    ("list_keys", [false, false, false, true]),
    ("remove_key", [false, false, false, true]),
    ("backup", [false, false, false, true]),
    ("check_restore", [false, false, false, true]),
    ("restore", [false, false, false, true]),
    ("edit_categories", [false, false, true, false]),
    ("history", [true, false, true, false]),
    ("categories_and_rules", [true, true, true, false]),
    ("list_accounts", [false, false, false, true]),
    ("create_account", [false, false, false, true]),
    ("close_account", [false, false, false, true]),
    ("work_queue", [true, true, true, false]),
    ("classify", [false, true, true, false]),
    ("classify:transfer", [false, false, true, false]),
    ("categories_and_rules:explain", [true, false, true, false]),
    ("categories_and_rules:requests", [true, false, true, false]),
    ("find_transactions", [true, false, true, false]),
    ("overview", [true, false, true, false]),
    ("accounts_and_sync_status", [true, false, true, true]),
    ("set_plaid_keys", [false, false, false, true]),
    ("import_ofx", [false, false, false, true]),
    ("connect_bank", [false, false, false, true]),
    ("sign_in", [false, false, false, true]),
    ("answer_sign_in", [false, false, false, true]),
    ("cancel_sign_in", [false, false, false, true]),
    ("import_csv", [false, false, false, true]),
    ("exclude_import", [false, false, false, true]),
    ("repair_connection", [false, false, false, true]),
    ("check_remove_connection", [false, false, false, true]),
    ("remove_connection", [false, false, false, true]),
    ("bank_accounts", [false, false, false, true]),
    ("correct_account", [false, false, false, true]),
    ("undo", [false, false, true, false]),
    ("list_category_requests", [false, false, false, true]),
    ("approve_category_request", [false, false, false, true]),
    ("decline_category_request", [false, false, false, true]),
    ("ask_in_client", [false, false, true, false]),
    ("answer_in_client", [false, false, true, false]),
    ("correct", [false, false, true, false]),
    ("owner_undo", [false, false, false, true]),
];

/// Stores a waiting connect sign-in, and holds a connection in it when `answering`.
async fn open_sign_in(database: &Database, answering: bool) -> SignInId {
    let new = storage::NewSignIn {
        kind: storage::SignInKind::Connect,
        link_token: crate::secret::Secret::new("sentinel-link-token".to_owned()),
        url: crate::secret::Secret::new("https://hosted.plaid.example/link/1".to_owned()),
        expires_at: now(),
        now: now(),
    };
    let (session, _) = database.start_sign_in(new).await.unwrap().unwrap();
    if answering {
        let held = storage::HeldConnection {
            access_token: crate::secret::Secret::new("sentinel-access-token".to_owned()),
            provider_item: "item-placeholder-1".to_owned(),
        };
        assert!(
            database
                .sign_in_answered(session.id, held)
                .await
                .unwrap()
                .unwrap()
        );
    }
    session.id
}

/// Ends the open sign-in, if any, so the next row can open one.
async fn end_open_sign_in(database: &Database) {
    if let Some(open) = database
        .read(|reader| reader.open_sign_in())
        .await
        .unwrap()
        .unwrap()
    {
        database
            .end_sign_in(open.id, storage::Ending::Expired, now())
            .await
            .unwrap()
            .unwrap();
    }
}

/// The operation a row of the table names: its name before any `:<case>`.
fn operation_of(row: &str) -> &str {
    row.split_once(':').map_or(row, |(operation, _)| operation)
}

/// The data folder of the table's database: the folder that holds `backups`.
fn data_dir(backups: &std::path::Path) -> &std::path::Path {
    backups.parent().unwrap()
}

/// Runs the operation named `name` as `caller` with a valid request.
async fn run(
    name: &str,
    database: &Arc<Database>,
    caller: Caller,
    backups: &std::path::Path,
) -> Result<(), OpError> {
    let now = now();
    match name {
        "status" => status(database, caller, StatusRequest {}, None)
            .await
            .map(drop),
        "backup" => backup(database, caller, BackupRequest {}, backups, now)
            .await
            .map(drop),
        "set_plaid_keys" => {
            let fake = crate::plaid::tests::serve(vec![crate::plaid::tests::Reply::ok(
                crate::plaid::tests::fixture("link_token_create.json"),
            )])
            .await;
            let request = super::SetPlaidKeysRequest {
                environment: crate::plaid::Environment::Sandbox,
                client_id: crate::secret::Secret::new("sentinel-client-id".to_owned()),
                secret: crate::secret::Secret::new("sentinel-plaid-secret".to_owned()),
            };
            super::set_plaid_keys(
                database,
                caller,
                request,
                &crate::plaid::Bank::default(),
                backups.parent().unwrap(),
                |keys| Ok(fake.client_for(keys)),
                now,
            )
            .await
            .map(drop)
        }
        "restore" => {
            let made = backup(database, Caller::Owner, BackupRequest {}, backups, now)
                .await
                .unwrap();
            restore(
                database,
                caller,
                RestoreRequest {
                    file: made.file,
                    lose_connections: Vec::new(),
                },
                data_dir(backups),
                backups,
                now,
            )
            .await
            .map(drop)
        }
        "check_restore" => {
            let made = backup(database, Caller::Owner, BackupRequest {}, backups, now)
                .await
                .unwrap();
            check_restore(
                database,
                caller,
                RestoreRequest {
                    file: made.file,
                    lose_connections: Vec::new(),
                },
                data_dir(backups),
                now,
            )
            .await
            .map(drop)
        }
        "create_key" => {
            let request = CreateKeyRequest {
                name: format!("made-by-{}", caller_name(&caller)),
                kind: KeyKind::Full,
            };
            create_key(database, caller, request, now).await.map(drop)
        }
        "list_keys" => list_keys(database, caller, ListKeysRequest::default())
            .await
            .map(drop),
        "remove_key" => {
            let request = CreateKeyRequest {
                name: format!("removed-by-{}", caller_name(&caller)),
                kind: KeyKind::Full,
            };
            let key = create_key(database, Caller::Owner, request, now)
                .await
                .unwrap();
            remove_key(database, caller, RemoveKeyRequest { id: key.id }, now)
                .await
                .map(drop)
        }
        "edit_categories" => {
            let request = EditCategoriesRequest {
                change: Change::Create,
                category: None,
                into: None,
                name: Some(format!("Made by {}", caller_name(&caller))),
                kind: Some(CategoryKind::Spending),
                preview: false,
            };
            edit_categories(database, caller, request, now)
                .await
                .map(drop)
        }
        "history" => history(database, caller, HistoryRequest::default())
            .await
            .map(drop),
        "categories_and_rules" => {
            categories_and_rules(database, caller, CategoriesRequest::default(), now)
                .await
                .map(drop)
        }
        "categories_and_rules:requests" => {
            let request = CategoriesRequest {
                requests_cursor: Some(CategoryRequestId(1)),
                ..CategoriesRequest::default()
            };
            categories_and_rules(database, caller, request, now)
                .await
                .map(drop)
        }
        "categories_and_rules:explain" => {
            let request = CategoriesRequest {
                explain: Some(queued(database).await),
                ..CategoriesRequest::default()
            };
            categories_and_rules(database, caller, request, now)
                .await
                .map(drop)
        }
        "work_queue" => work_queue(database, caller, WorkQueueRequest::default())
            .await
            .map(drop),
        "classify" | "classify:transfer" => {
            // Starter categories: 1 is spending, 20 is transfer.
            let category = CategoryId(if name == "classify" { 1 } else { 20 });
            let request = ClassifyRequest {
                transactions: vec![Classification::Transaction {
                    transaction: queued(database).await,
                    category,
                }],
                preview: false,
            };
            classify(database, caller, request, now).await.map(drop)
        }
        "list_accounts" => list_accounts(database, caller, ListAccountsRequest::default())
            .await
            .map(drop),
        "create_account" => {
            let request = CreateAccountRequest {
                name: format!("Made by {}", caller_name(&caller)),
            };
            create_account(database, caller, request, now)
                .await
                .map(drop)
        }
        "owner_undo" => {
            let request = CreateAccountRequest {
                name: format!("Reopened by {}", caller_name(&caller)),
            };
            let account = create_account(database, Caller::Owner, request, now)
                .await
                .unwrap();
            let request = CloseAccountRequest { id: account.id };
            close_account(database, Caller::Owner, request, true, now)
                .await
                .unwrap();
            let path = database.path().to_path_buf();
            let batch = BatchId(*storage::testing::batch_ids(&path).last().unwrap());
            owner_undo(database, caller, OwnerUndoRequest { batch }, now)
                .await
                .map(drop)
        }
        "close_account" => {
            let request = CreateAccountRequest {
                name: format!("Closed by {}", caller_name(&caller)),
            };
            let account = create_account(database, Caller::Owner, request, now)
                .await
                .unwrap();
            close_account(
                database,
                caller,
                CloseAccountRequest { id: account.id },
                true,
                now,
            )
            .await
            .map(drop)
        }
        "find_transactions" => find_transactions(database, caller, FindRequest::default())
            .await
            .map(drop),
        "overview" => {
            let request = OverviewRequest {
                from: "2026-03-01".parse().unwrap(),
                to: "2026-03-31".parse().unwrap(),
                cursor: None,
            };
            overview(database, caller, request, true, jiff::Timestamp::now())
                .await
                .map(drop)
        }
        "accounts_and_sync_status" => accounts_and_sync_status(
            database,
            caller,
            SyncStatusRequest::default(),
            true,
            jiff::Timestamp::now(),
        )
        .await
        .map(drop),
        "import_ofx" => {
            let request = CreateAccountRequest {
                name: format!("Imported by {}", caller_name(&caller)),
            };
            let account = create_account(database, Caller::Owner, request, now)
                .await
                .unwrap();
            let file = backups.with_file_name("empty.ofx");
            std::fs::write(&file, "<OFX><STMTRS><CURDEF>USD</CURDEF></STMTRS></OFX>").unwrap();
            let request = ImportOfxRequest {
                file,
                account: account.id,
            };
            import_ofx(database, caller, request, now).await.map(drop)
        }
        "connect_bank" => {
            let fake = crate::plaid::tests::serve(vec![crate::plaid::tests::Reply::ok(
                crate::plaid::tests::fixture("link_token_create.json"),
            )])
            .await;
            let bank = crate::plaid::Bank::new(Some(fake.client()));
            let watcher = crate::sign_in::SignIns::new(
                Arc::clone(database),
                Arc::new(crate::plaid::Bank::default()),
                std::time::Duration::from_secs(60),
            );
            let result = super::connect_bank(
                database,
                caller,
                super::ConnectBankRequest {},
                &bank,
                &watcher,
                now,
            )
            .await
            .map(drop);
            watcher.stop().await;
            end_open_sign_in(database).await;
            result
        }
        "sign_in" => {
            let id = open_sign_in(database, false).await;
            let request = super::SignInRequest { id };
            let result = super::sign_in(
                database,
                caller,
                request,
                &crate::plaid::Bank::default(),
                now,
            )
            .await
            .map(drop);
            end_open_sign_in(database).await;
            result
        }
        "answer_sign_in" => {
            let id = open_sign_in(database, true).await;
            let fake = crate::plaid::tests::serve(vec![crate::plaid::tests::Reply::ok(
                crate::plaid::tests::fixture("accounts_get.json"),
            )])
            .await;
            let request = super::AnswerSignInRequest {
                id,
                answers: vec![],
            };
            let result = super::answer_sign_in(
                database,
                caller,
                request,
                &crate::plaid::Bank::new(Some(fake.client())),
                now,
            )
            .await
            .map(drop);
            end_open_sign_in(database).await;
            result
        }
        "cancel_sign_in" => {
            let id = open_sign_in(database, false).await;
            let request = super::SignInRequest { id };
            let result = super::cancel_sign_in(database, caller, request, now)
                .await
                .map(drop);
            end_open_sign_in(database).await;
            result
        }
        "import_csv" | "exclude_import" => {
            let request = CreateAccountRequest {
                name: format!("{name} by {}", caller_name(&caller)),
            };
            let account = create_account(database, Caller::Owner, request, now)
                .await
                .unwrap();
            let file = backups.with_file_name("empty.csv");
            std::fs::write(&file, "Date,Description,Amount\n").unwrap();
            let layout = serde_json::from_value(serde_json::json!({
                "currency": "USD",
                "date_column": "Date",
                "date_format": "YYYY-MM-DD",
                "description_column": "Description",
                "amount": {"signed": {"column": "Amount", "sign": "positive_left"}}
            }))
            .unwrap();
            let request = ImportCsvRequest {
                file,
                account: account.id,
                layout,
            };
            if name == "import_csv" {
                return import_csv(database, caller, request, now).await.map(drop);
            }
            let report = import_csv(database, Caller::Owner, request, now)
                .await
                .unwrap();
            let request = ExcludeImportRequest {
                import: report.import,
            };
            exclude_import(database, caller, request, now)
                .await
                .map(drop)
        }
        "repair_connection" => {
            let path = database.path().to_path_buf();
            let connection = storage::testing::add_connection(
                &path,
                &format!("item-repair-{}", caller_name(&caller)),
                "token",
            );
            let fake = crate::plaid::tests::serve(vec![crate::plaid::tests::Reply::ok(
                crate::plaid::tests::fixture("link_token_create.json"),
            )])
            .await;
            let bank = crate::plaid::Bank::new(Some(fake.client()));
            let watcher = crate::sign_in::SignIns::new(
                Arc::clone(database),
                Arc::new(crate::plaid::Bank::default()),
                std::time::Duration::from_secs(60),
            );
            let result = super::repair_connection(
                database,
                caller,
                super::RepairConnectionRequest { connection },
                &bank,
                &watcher,
                now,
            )
            .await
            .map(drop);
            watcher.stop().await;
            end_open_sign_in(database).await;
            result
        }
        "check_remove_connection" => {
            let connection = storage::testing::add_connection(
                database.path(),
                &format!("item-check-{}", caller_name(&caller)),
                "token",
            );
            super::check_remove_connection(
                database,
                caller,
                super::CheckRemovalRequest { connection },
            )
            .await
            .map(drop)
        }
        "remove_connection" => {
            let path = database.path().to_path_buf();
            let connection = storage::testing::add_connection(
                &path,
                &format!("item-remove-{}", caller_name(&caller)),
                "token",
            );
            let fake = crate::plaid::tests::serve(vec![crate::plaid::tests::Reply::ok(
                crate::plaid::tests::fixture("item_remove.json"),
            )])
            .await;
            let bank = crate::plaid::Bank::new(Some(fake.client()));
            let check = super::CheckRemovalRequest { connection };
            let shown = super::check_remove_connection(database, Caller::Owner, check)
                .await
                .unwrap();
            super::remove_connection(
                database,
                caller,
                super::RemoveConnectionRequest { connection, shown },
                &bank,
                now,
            )
            .await
            .map(drop)
        }
        "bank_accounts" => {
            let connection = storage::testing::add_connection(
                database.path(),
                &format!("item-accounts-{}", caller_name(&caller)),
                "token",
            );
            super::bank_accounts(database, caller, super::BankAccountsRequest { connection })
                .await
                .map(drop)
        }
        "correct_account" => {
            let path = database.path().to_path_buf();
            let connection = storage::testing::add_connection(
                &path,
                &format!("item-correct-{}", caller_name(&caller)),
                "token",
            );
            let from = storage::testing::add_account(&path, connection, "account-1");
            storage::testing::journal_feed(&path, from, connection, "account-1");
            let request = super::CorrectAccountRequest {
                connection,
                provider_account: "account-1".to_owned(),
                from,
                to: None,
            };
            super::correct_account(database, caller, request, now)
                .await
                .map(drop)
        }
        "undo" => {
            // Key 1, a full key, classifies; the caller undoes that batch.
            let full = Caller::Agent(Agent {
                id: KeyId(1),
                name: "agent".to_owned(),
                kind: KeyKind::Full,
            });
            let request = ClassifyRequest {
                transactions: vec![Classification::Transaction {
                    transaction: queued(database).await,
                    category: CategoryId(1),
                }],
                preview: false,
            };
            let batch = classify(database, full, request, now)
                .await
                .unwrap()
                .batch
                .unwrap();
            let request = UndoRequest {
                batch,
                preview: false,
            };
            undo(database, caller, request, now).await.map(drop)
        }
        "list_category_requests" => super::list_category_requests(
            database,
            caller,
            super::ListCategoryRequests::default(),
            now,
        )
        .await
        .map(drop),
        "approve_category_request" | "decline_category_request" => {
            // Key 1, a full key, asks; the caller answers that request.
            let full = Caller::Agent(Agent {
                id: KeyId(1),
                name: "agent".to_owned(),
                kind: KeyKind::Full,
            });
            let request = EditCategoriesRequest {
                change: Change::Create,
                category: None,
                into: None,
                name: Some(format!("{} {}", &name[..7], caller_name(&caller))),
                kind: Some(CategoryKind::Spending),
                preview: false,
            };
            let held = edit_categories(database, full, request, now).await.unwrap();
            let request = super::AnswerCategoryRequest { id: held.id };
            if name == "approve_category_request" {
                super::approve_category_request(database, caller, request, now)
                    .await
                    .map(drop)
            } else {
                super::decline_category_request(database, caller, request, now)
                    .await
                    .map(drop)
            }
        }
        "ask_in_client" | "answer_in_client" => {
            // Key 1, a full key, asks; only that key is asked in its client's dialog and passes on the answer.
            let full = Caller::Agent(Agent {
                id: KeyId(1),
                name: "agent".to_owned(),
                kind: KeyKind::Full,
            });
            let request = EditCategoriesRequest {
                change: Change::Create,
                category: None,
                into: None,
                name: Some(format!("{} {}", &name[..7], caller_name(&caller))),
                kind: Some(CategoryKind::Spending),
                preview: false,
            };
            let held = edit_categories(database, full, request, now).await.unwrap();
            if name == "ask_in_client" {
                super::ask_in_client(database, caller, held.id, now)
                    .await
                    .map(drop)
            } else {
                super::answer_in_client(
                    database,
                    caller,
                    held.id,
                    Some(super::DialogAnswer::Accept),
                    now,
                )
                .await
                .map(drop)
            }
        }
        "correct" => {
            // Key 1, a full key, classifies; the caller corrects that category.
            let full = Caller::Agent(Agent {
                id: KeyId(1),
                name: "agent".to_owned(),
                kind: KeyKind::Full,
            });
            let transaction = queued(database).await;
            let request = ClassifyRequest {
                transactions: vec![Classification::Transaction {
                    transaction,
                    category: CategoryId(1),
                }],
                preview: false,
            };
            classify(database, full, request, now).await.unwrap();
            let request = CorrectRequest {
                correction: Correction::Transaction {
                    transaction,
                    expected: CategoryId(1),
                    category: CategoryId(2),
                },
                preview: false,
            };
            correct(database, caller, request, now).await.map(drop)
        }
        _ => panic!("the authorization table has a row for {name} but no call"),
    }
}

/// A new transaction in the work queue, of the one account the table's database holds.
async fn queued(database: &Arc<Database>) -> TransactionId {
    let path = database.path().to_path_buf();
    let account = match storage::testing::provider_accounts(&path).first() {
        Some(account) => *account,
        None => {
            let connection = storage::testing::add_connection(&path, "item-1", "token");
            storage::testing::add_account(&path, connection, "account-1")
        }
    };
    storage::testing::add_transaction(&path, account, "2026-12-01", "SHOP", "posted")
}

fn caller_name(caller: &Caller) -> String {
    match caller {
        Caller::Owner => "owner".to_owned(),
        Caller::Agent(agent) => format!("{:?}", agent.kind).to_lowercase(),
    }
}

/// The name of every function in `source` that takes a `caller: Caller`: every operation.
fn operations_in(source: &str) -> Vec<String> {
    let mut names = Vec::new();
    for (at, _) in source.match_indices("caller: Caller") {
        let head = &source[..at];
        let start = head.rfind("fn ").unwrap() + 3;
        let name: String = head[start..]
            .chars()
            .take_while(|c| c.is_alphanumeric() || *c == '_')
            .collect();
        names.push(name);
    }
    names
}

/// Every operation in the `ops` module and its submodules, test files left out.
fn every_operation() -> BTreeSet<String> {
    let mut files = vec![Path::new(env!("CARGO_MANIFEST_DIR")).join("src/ops.rs")];
    let mut folders = vec![Path::new(env!("CARGO_MANIFEST_DIR")).join("src/ops")];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
            } else if path.extension().is_some_and(|ext| ext == "rs")
                && path.file_name().is_some_and(|name| name != "tests.rs")
            {
                files.push(path);
            }
        }
    }
    files
        .iter()
        .flat_map(|file| operations_in(&std::fs::read_to_string(file).unwrap()))
        .collect()
}

#[test]
fn the_authorization_table_has_a_row_for_every_operation() {
    let rows: BTreeSet<&str> = TABLE.iter().map(|(name, _)| *name).collect();
    assert_eq!(rows.len(), TABLE.len(), "a row is listed twice");
    let operations: BTreeSet<String> = rows
        .iter()
        .map(|row| operation_of(row).to_owned())
        .collect();
    assert_eq!(operations, every_operation());
    for row in rows.iter().filter(|row| row.contains(':')) {
        assert!(rows.contains(operation_of(row)), "{row} has no plain row");
    }
}

#[test]
fn operations_are_found_by_their_caller_parameter() {
    let source = "pub(crate) async fn classify(\n    database: &Database,\n    caller: Caller,\n) {}\nfn owner_only(caller: &Caller) {}\npub(crate) fn status(caller: Caller, _request: StatusRequest) {}";
    assert_eq!(operations_in(source), ["classify", "status"]);
}

#[test]
fn a_switched_off_operation_checks_for_the_owner_first() {
    let imports = include_str!("imports.rs");
    let accounts = include_str!("accounts.rs");
    for (source, operation) in [
        (imports, "import_ofx"),
        (imports, "import_csv"),
        (accounts, "create_account"),
    ] {
        let (_, rest) = source
            .split_once(&format!("pub(crate) async fn {operation}("))
            .unwrap();
        let (_, body) = rest.split_once("OpError> {\n").unwrap();
        assert!(
            body.starts_with("    owner_only(&caller)?;\n    not_plaid_only()?;\n"),
            "{operation}"
        );
    }
}

#[tokio::test]
async fn each_caller_may_run_exactly_what_the_authorization_table_allows() {
    let dir = tempfile::tempdir().unwrap();
    let database = Arc::new(ready(&dir));
    let backups = dir.path().join("backups");
    // The agent callers carry key 1, so it must exist: an agent's batch names its key.
    let agent = CreateKeyRequest {
        name: "agent".to_owned(),
        kind: KeyKind::Full,
    };
    let key = create_key(&database, Caller::Owner, agent, now())
        .await
        .unwrap();
    assert_eq!(key.id, KeyId(1));
    for (name, allowed) in TABLE {
        for (caller, allowed) in callers().into_iter().zip(allowed) {
            let label = format!("{name} as {caller:?}");
            match run(name, &database, caller, &backups).await {
                Ok(()) => assert!(allowed, "{label} ran"),
                Err(OpError::NotAllowed) => assert!(!allowed, "{label} was refused"),
                Err(OpError::TransferNeedsFullKey { .. }) if *name == "classify:transfer" => {
                    assert!(!allowed, "{label} was refused");
                }
                Err(error) => panic!("{label}: {error}"),
            }
        }
    }
}

#[test]
fn the_hint_of_a_bank_already_connected_names_the_repair_as_the_only_step() {
    let hint = OpError::BankAlreadyConnected {
        connection: ConnectionId(1),
    }
    .hint();
    assert_eq!(
        hint,
        "to sign in again, run bagang bank repair <connection>; if the repair does not help, leave the bank connected: its posted purchases stay counted, and bagang sync-status --owner shows its state; one more account of that bank cannot be shared in this version"
    );
}

#[test]
fn the_hint_of_a_removed_connection_says_what_its_purchases_and_a_new_connection_do_to_totals() {
    assert_eq!(
        OpError::ConnectionRemoved.hint(),
        "a removed connection is not repaired, and its posted purchases stay counted; in this version totals can be wrong after the same bank is connected again"
    );
}

/// Closing one account must not lead the owner to remove the whole bank, which cannot be undone.
#[test]
fn the_hint_of_a_connected_account_says_that_a_removal_closes_every_account() {
    assert_eq!(
        OpError::AccountConnected.hint(),
        "an account of a connected bank cannot be closed on its own, unless sync status shows a `not_listed_warning` for it, and its posted purchases stay counted; removing the bank is not the way to close one account: it closes all of that bank's accounts and cannot be undone"
    );
}

#[test]
fn the_hint_of_a_sign_in_that_is_over_says_what_connecting_a_removed_bank_again_does_to_totals() {
    for state in [SignInState::Cancelled, SignInState::Expired] {
        let over = OpError::SignInNotWaiting {
            id: SignInId(1),
            state,
        };
        assert!(
            over.hint().ends_with(
                "if the bank was removed, in this version totals can be wrong after the same bank is connected again"
            ),
            "{}",
            over.hint()
        );
    }
}

/// Totals can be wrong after a bank is removed and connected again, and an agent follows a hint literally (issue #459).
#[test]
fn no_hint_advises_to_remove_a_bank_and_connect_it_again() {
    // `every_error` holds one state of a sign-in; its hint differs by state.
    let not_waiting = [
        SignInState::Waiting,
        SignInState::Answering,
        SignInState::Finished,
        SignInState::Cancelled,
    ]
    .map(|state| OpError::SignInNotWaiting {
        id: SignInId(1),
        state,
    });
    let repair = SignInKind::Repair(ConnectionId(3));
    let waiting = [
        OpenSignIn::Waiting(SignInKind::Connect),
        OpenSignIn::Waiting(repair),
        OpenSignIn::Expired(SignInKind::Connect),
        OpenSignIn::Expired(repair),
        OpenSignIn::Answering,
    ]
    .map(|stands| OpError::SignInWaiting {
        id: SignInId(1),
        stands: Some(stands),
    });
    for error in every_error().into_iter().chain(not_waiting).chain(waiting) {
        let hint = error.hint();
        assert!(
            !(hint.contains("bagang bank remove") && hint.contains("bagang bank connect")),
            "{}: {hint}",
            error.code()
        );
        assert!(
            !hint.contains("connect the bank again"),
            "{}: {hint}",
            error.code()
        );
    }
}
