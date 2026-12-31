//! The engine's operations (ADR-0025). Every error an operation returns has one stable code, given by the one `code()` match below.

mod accounts;
mod backup;
mod bank;
mod categories;
mod categories_and_rules;
mod category_requests;
mod classify;
mod correct;
mod find;
mod history;
mod imports;
mod keys;
mod overview;
mod owner_undo;
mod plaid_keys;
mod restore;
mod sync_status;
mod undo;
mod work_queue;

pub(crate) use accounts::{
    CloseAccountRequest, CreateAccountRequest, ListAccountsRequest, close_account, create_account,
    list_accounts,
};
pub(crate) use backup::{BackupRequest, backup};
pub(crate) use bank::{
    AnswerSignInRequest, BankAccountsRequest, CheckRemovalRequest, ConnectBankRequest,
    CorrectAccountRequest, OpenSignIn, RemoveConnectionRequest, RepairConnectionRequest, Settled,
    SignInAnswer, SignInRequest, answer_sign_in, bank_accounts, cancel_sign_in,
    check_remove_connection, connect_bank, correct_account, remove_connection, repair_connection,
    settle, sign_in,
};
pub(crate) use categories::{Change, EditCategoriesRequest, HeldRequest, edit_categories};
pub(crate) use categories_and_rules::{CategoriesRequest, categories_and_rules};
pub(crate) use category_requests::{
    AnswerCategoryRequest, DialogAnswer, ListCategoryRequests, answer_in_client,
    approve_category_request, ask_in_client, decline_category_request, list_category_requests,
};
#[cfg(test)]
pub(crate) use classify::Classification;
pub(crate) use classify::{ClassifyRequest, classify};
pub(crate) use correct::{CorrectRequest, Correction, correct};
pub(crate) use find::{FindRequest, find_transactions, parse_day};
pub(crate) use history::{HistoryRequest, history, parse_cursor, parse_time};
pub(crate) use imports::{
    ExcludeImportRequest, ImportCsvRequest, ImportOfxRequest, exclude_import, import_csv,
    import_ofx,
};
pub(crate) use keys::{
    CreateKeyRequest, ListKeysRequest, RemoveKeyRequest, authenticate, create_key, list_keys,
    remove_key,
};
pub(crate) use overview::{OverviewRequest, overview};
pub(crate) use owner_undo::{OwnerUndoRequest, owner_undo};
pub(crate) use plaid_keys::{SetPlaidKeysRequest, set_plaid_keys};
pub(crate) use restore::{RestoreRequest, check_restore, restore};
pub(crate) use sync_status::{SyncStatusRequest, accounts_and_sync_status};
pub(crate) use undo::{UndoRequest, undo};
pub(crate) use work_queue::{WorkQueueRequest, work_queue};

use crate::import::csv::CsvError;
use crate::plaid::{Environment, PlaidCode};
use crate::storage::{
    BackupError, BatchId, CategoryId, CategoryRequestId, ConnectionId, CountedTwice, Database,
    ImportId, Job, KeyId, KeyKind, NewerDatabase, RequestState, RestoreError, RuleId, SafetyBackup,
    SignInId, SignInKind, SignInState, StorageError, TransactionId, named_connections,
};
use std::borrow::Cow;
use std::path::{Path, PathBuf};

/// The engine's own version, which the tool states in `Bagang-Version` and the server checks (ADR-0016 decision 13).
pub(crate) const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The command that restarts the server, named when the tool and the server are different versions: the service the install script registers (ADR-0015 decision 4).
const RESTART: &str = if cfg!(target_os = "macos") {
    "restart the server so it runs the same version as the tool: launchctl kickstart -k gui/$(id -u)/com.github.quiet-node.bagang, or stop bagang serve and start it again"
} else {
    "restart the server so it runs the same version as the tool: systemctl --user restart bagang.service, or stop bagang serve and start it again"
};

/// Who calls an operation. Each operation decides inside itself whether the caller may run it (ADR-0025 decision 5).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Caller {
    /// The owner, on the owner socket.
    Owner,
    /// An agent, by the key its request carries (ADR-0005).
    Agent(Agent),
}

/// The agent whose key a request carries: the key's identifier, name, and kind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Agent {
    pub(crate) id: KeyId,
    pub(crate) name: String,
    pub(crate) kind: KeyKind,
}

/// Most items in one page of a list (ADR-0025 decision 10).
const PAGE: usize = 50;

/// The storage thread dropped the reply: it ended, which only a panic does.
pub(crate) fn gone(error: tokio::sync::oneshot::error::RecvError) -> OpError {
    OpError::Internal(Box::new(error))
}

/// Refuses every caller but the owner: owner commands (ADR-0025 decision 3).
fn owner_only(caller: &Caller) -> Result<(), OpError> {
    match caller {
        Caller::Owner => Ok(()),
        Caller::Agent(_) => Err(OpError::NotAllowed),
    }
}

/// Whether accounts and transactions come only from Plaid. This one constant refuses `import_ofx`, `import_csv`, and `create_account`; nothing outside the source changes it. It is off in the unit tests, which keep running the code behind it.
const PLAID_ONLY: bool = !cfg!(test);

/// Refuses an operation that brings in an account or a transaction from anywhere but Plaid, while [`PLAID_ONLY`] is set.
pub(crate) fn not_plaid_only() -> Result<(), OpError> {
    if PLAID_ONLY {
        return Err(OpError::PlaidOnly);
    }
    Ok(())
}

/// The request of `status`. It takes no fields; an unknown field is refused.
#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct StatusRequest {}

/// The answer of `status`.
#[derive(Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct Status {
    /// The server's version.
    pub(crate) version: &'static str,
    /// Set when the database is newer than this engine knows: only status and restore run until a backup made by this version is restored (ADR-0017 decision 10).
    pub(crate) database_newer: Option<NewerReport>,
    pub(crate) backups: Backups,
}

/// A database newer than this engine knows: both schema versions, and the error in words.
#[derive(Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct NewerReport {
    pub(crate) found: u32,
    pub(crate) known: u32,
    pub(crate) message: String,
}

/// What `status` reports about backups (ADR-0017 decisions 9 and 14).
#[derive(Debug, Default, PartialEq, Eq, serde::Serialize)]
pub(crate) struct Backups {
    /// The time of the last backup that passed its check.
    pub(crate) last_backup_at: Option<jiff::Timestamp>,
    /// The last backup that failed, and why.
    pub(crate) last_failure: Option<BackupFailure>,
    /// The backup this server made before it upgraded the database, if it did.
    pub(crate) before_upgrade: Option<BeforeChange>,
}

/// A backup that failed: when, and why.
#[derive(Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct BackupFailure {
    pub(crate) at: jiff::Timestamp,
    pub(crate) reason: String,
}

/// Where a backup made before an upgrade or a restore was written. `in_data_folder` is true when the backups folder could not be reached.
#[derive(Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct BeforeChange {
    pub(crate) file: PathBuf,
    pub(crate) in_data_folder: bool,
}

/// Reports the server's health: its version, a database newer than this engine knows, and the state of the backups, with the backup made before an upgrade at this start when there was one. An owner command (ADR-0025 decision 3).
pub(crate) async fn status(
    database: &Database,
    caller: Caller,
    _request: StatusRequest,
    upgrade: Option<&SafetyBackup>,
) -> Result<Status, OpError> {
    owner_only(&caller)?;
    let before_upgrade = upgrade.map(|upgrade| BeforeChange {
        file: upgrade.file.clone(),
        in_data_folder: upgrade.in_data_folder,
    });
    if let Some(newer) = database.newer() {
        return Ok(Status {
            version: VERSION,
            database_newer: Some(NewerReport {
                found: newer.found,
                known: newer.known,
                message: newer.to_string(),
            }),
            backups: Backups {
                before_upgrade,
                ..Backups::default()
            },
        });
    }
    let BackupState {
        last_backup_at,
        last_failure,
    } = backup_state(database).await?;
    Ok(Status {
        version: VERSION,
        database_newer: None,
        backups: Backups {
            last_backup_at,
            last_failure,
            before_upgrade,
        },
    })
}

/// The last backup that passed its check, and the last backup that failed (ADR-0017 decisions 9 and 14).
#[derive(Debug, Default, PartialEq, Eq, serde::Serialize)]
pub(crate) struct BackupState {
    pub(crate) last_backup_at: Option<jiff::Timestamp>,
    pub(crate) last_failure: Option<BackupFailure>,
}

/// Reads the state of the backups from the backup job's record.
async fn backup_state(database: &Database) -> Result<BackupState, OpError> {
    let record = database
        .read(|reader| reader.job(Job::Backup))
        .await
        .map_err(gone)??;
    Ok(
        record.map_or_else(BackupState::default, |record| BackupState {
            last_backup_at: record.last_ok_at,
            last_failure: record.last_failure.map(|failure| BackupFailure {
                at: failure.at,
                reason: failure.reason,
            }),
        }),
    )
}

/// What the owner reads once the connections of the Plaid Trial plan are used, at a refused start and at the end of a refused sign-in.
pub(crate) const TRIAL_LIMIT_REACHED: &str =
    "the connection limit of Plaid's Trial plan is reached, so no bank can be added";

/// Why trying again or removing a bank does not help, and what does.
pub(crate) const TRIAL_LIMIT_WAY_ON: &str =
    "a removed bank gives no connection back, and Plaid asks for a paid plan to add more banks";

/// An operation's error. Its code is returned in the response envelope, and a released code is never renamed (ADR-0025 decision 8).
#[derive(Debug, thiserror::Error)]
pub(crate) enum OpError {
    /// An unexpected storage or file failure. The message carries no source text; the source is kept for the log.
    #[error("internal error")]
    Internal(#[source] Box<dyn std::error::Error + Send + Sync>),
    #[error("a key with this name exists or existed; choose another name")]
    KeyNameTaken,
    #[error("no key has this identifier")]
    KeyNotFound,
    #[error("a key name is 1 to 40 letters, digits, dots, hyphens, or underscores")]
    KeyNameInvalid,
    /// The agent request carries no key (ADR-0016 decision 10).
    #[error("the request carries no key")]
    KeyMissing,
    /// The agent request's key is not a key of this engine.
    #[error("the request's key is not a key of this engine")]
    KeyUnknown,
    /// The agent request's key was removed by the owner.
    #[error("the key {name} was removed")]
    KeyRemoved { name: String },
    /// The caller's key, or the channel it came on, does not allow the operation (ADR-0025 decisions 1 and 3).
    #[error("this caller may not run this operation")]
    NotAllowed,
    /// The HTTP request's Host, or its absolute address, does not name the address and port the server is bound to.
    #[error("the request does not name this server's address")]
    HostRefused,
    /// The HTTP request carries an `Origin` header, so it comes from a web page.
    #[error("the request comes from a web page, and the engine serves no web page")]
    OriginRefused,
    /// No operation or owner command has the requested path.
    #[error("no operation or command has this name")]
    UnknownOperation,
    /// The body is not the request of the operation or command.
    #[error("the request body is not valid for this operation or command")]
    InvalidRequest,
    /// The request states no version in `Bagang-Version`.
    #[error("the request states no version; the server is version {server}")]
    VersionMissing { server: &'static str },
    /// The tool and the server are different versions (ADR-0016 decision 13).
    #[error("the command-line tool is version {tool} and the server is version {server}")]
    VersionMismatch { tool: String, server: &'static str },
    /// The backups folder cannot be reached, so no backup was made (ADR-0017 decision 14).
    #[error("the backups folder {} cannot be reached", folder.display())]
    BackupsUnreachable { folder: PathBuf },
    /// The disk that holds `folder` is too full for a backup, the check before a restore, or a restore. `left` is the new backup when it stays; with none, nothing was changed. The source is kept for the log.
    #[error("there is not enough free space in {}, so {}", folder.display(), what_stays(left.as_deref()))]
    DiskFull {
        folder: PathBuf,
        left: Option<PathBuf>,
        #[source]
        source: Box<dyn std::error::Error + Send + Sync>,
    },
    /// The file named for a restore is not a backup made by this engine (ADR-0017 decision 5).
    #[error("{} is not a backup made by this engine: {reason}", file.display())]
    BackupInvalid { file: PathBuf, reason: &'static str },
    /// The backup named for a restore was made by a newer engine (ADR-0017 decision 15).
    #[error(
        "the backup is at schema version {found}, newer than version {known}, the newest this engine knows"
    )]
    BackupNewer { found: u32, known: u32 },
    /// The backup named for a restore holds bank connections, or a cancelled bank sign-in that may still make one, of another Plaid environment than this data folder (ADR-0017 decision 15).
    #[error(
        "the backup holds bank connections, or a cancelled bank sign-in that may still make one, of Plaid's {} environment, and this data folder belongs to the {} environment",
        backup.as_str(),
        keys.as_str()
    )]
    BackupEnvironmentMismatch {
        backup: Environment,
        keys: Environment,
    },
    /// The restore would lose provider connections made after the backup that the request does not accept (ADR-0017 decision 15).
    #[error(
        "the restore would lose the provider {}, made after the backup; nothing was restored",
        named_connections(connections)
    )]
    RestoreLosesConnections { connections: Vec<ConnectionId> },
    /// The owner did not confirm the removal of a bank connection (ADR-0013 decision 13).
    #[error("the removal of connection {} was not confirmed; nothing was removed", connection.0)]
    RemovalNotConfirmed { connection: ConnectionId },
    /// The database is newer than this engine knows, so only status and restore run (ADR-0017 decision 10).
    #[error(
        "the database is at schema version {found}, newer than version {known}, the newest this engine knows; only status and restore run"
    )]
    DatabaseNewer { found: u32, known: u32 },
    /// The category name is empty or too long once cleaned (ADR-0008 decision 9).
    #[error("a category name is 1 to 40 visible characters on one line")]
    CategoryNameInvalid,
    /// A category holds the name, ignoring upper and lower case (ADR-0009 decision 6).
    #[error("a category with this name exists, ignoring upper and lower case")]
    CategoryNameTaken,
    /// An identical category request is waiting for the owner (ADR-0025 decision 15).
    #[error("an identical category request, {}, is already waiting for the owner", id.0)]
    CategoryRequestWaiting { id: CategoryRequestId },
    /// No category request has this identifier.
    #[error("no category request has the identifier {}", id.0)]
    CategoryRequestNotFound { id: CategoryRequestId },
    /// The category request is answered or lapsed, so it takes no answer (ADR-0009 decision 4).
    #[error("category request {} is {}, and takes no answer", id.0, state.name())]
    CategoryRequestNotWaiting {
        id: CategoryRequestId,
        state: RequestState,
    },
    /// The request is larger than 1 MiB (ADR-0025 decision 12).
    #[error("the request is larger than 1 MiB")]
    RequestTooLarge,
    /// The request ran past its time limit and runs on to completion (ADR-0025 decision 16).
    #[error("the request ran longer than 30 seconds, and its outcome is unknown")]
    TimedOut,
    /// The account name, once cleaned, is empty or too long.
    #[error("an account name is 1 to 40 characters on one line")]
    AccountNameInvalid,
    /// No account has this identifier.
    #[error("no account has this identifier")]
    AccountNotFound,
    /// The account is closed, so it accepts no import (ADR-0024 decision 13).
    #[error("the account is closed, and a closed account accepts no import")]
    AccountClosed,
    /// The operation takes data from somewhere other than Plaid, which this version does not.
    #[error("this version takes accounts and transactions only from Plaid; nothing was stored")]
    PlaidOnly,
    /// No file import has this identifier.
    #[error("no file import has this identifier")]
    ImportNotFound,
    /// The file named for an import cannot be read: it does not exist, or the engine may not read it.
    #[error("the file {} cannot be read", file.display())]
    FileUnreadable { file: PathBuf },
    /// The path named for an import is not a regular file (ADR-0024 decision 19).
    #[error("{} is not a regular file, so it was not read and nothing was stored", file.display())]
    FileNotRegular { file: PathBuf },
    /// The file named for an import holds more than the maximum (ADR-0024 decision 19).
    #[error("the file {} is larger than 64 MB (64,000,000 bytes), the most an import reads; nothing was stored", file.display())]
    FileTooLarge { file: PathBuf },
    /// The whole file is refused before any row is read, such as a file that is not OFX (ADR-0024 decisions 11 and 17).
    #[error("the file cannot be imported: {reason}")]
    FileRefused { reason: String },
    /// The account belongs to a bank connection that is not removed, so only removing the connection closes it (ADR-0024 decision 13).
    #[error("the account belongs to a bank connection that exists, so it cannot be closed")]
    AccountConnected,
    /// A CSV import states a currency other than US dollars (ADR-0024 decision 5).
    #[error("the file's stated currency is not USD, and only US dollars are stored")]
    CurrencyNotUsd,
    /// Rows of a bank file cannot be read, so the whole file is refused and nothing is stored (ADR-0024 decision 6).
    #[error("{}", unreadable_message(rows))]
    UnreadableRows { rows: Vec<UnreadableRow> },
    /// A classify call carries more than 50 transactions (ADR-0025 decision 11).
    #[error("one classify call carries at most 50 transactions")]
    TooManyTransactions,
    /// The transaction to classify is not in the work queue (ADR-0004 decision 2).
    #[error("transaction {} is not in the work queue", transaction.0)]
    TransactionNotInQueue { transaction: TransactionId },
    /// No transaction has this identifier.
    #[error("no transaction has the identifier {}", transaction.0)]
    TransactionNotFound { transaction: TransactionId },
    /// The category does not exist or is no longer offered (ADR-0004 decision 4).
    #[error("category {} is not offered", category.0)]
    CategoryNotFound { category: CategoryId },
    /// A sorter key classifies into a category of the transfer kind (ADR-0004 decision 8).
    #[error("category {} is a transfer category, and a sorter key classifies into spending and income categories only", category.0)]
    TransferNeedsFullKey { category: CategoryId },
    /// A rule's merchant text is under 3 characters, with repeated spaces counted as one (ADR-0004 decision 3).
    #[error("a rule's merchant text is at least 3 characters, with repeated spaces counted as one")]
    RuleTextTooShort,
    /// A rule's merchant text is not in the description of the transaction it classifies (ADR-0004 decision 3).
    #[error("the rule's merchant text is not in the description of transaction {}", transaction.0)]
    RuleTextDoesNotMatch { transaction: TransactionId },
    /// A rule in force holds the same merchant text, ignoring case and repeated spaces (ADR-0004 decision 3).
    #[error("rule {} already holds this merchant text", rule.0)]
    RuleExists { rule: RuleId },
    /// Two classifications of one call name the same merchant text with different categories, so nothing was saved.
    #[error("the classifications of transactions {} and {} name the same merchant text with different categories; nothing was saved", first.0, second.0)]
    MerchantCategoryConflict {
        first: TransactionId,
        second: TransactionId,
    },
    /// Plaid refused the keys the owner entered, so the stored keys stay (ADR-0007 decision 3). `code` is Plaid's error code, when it gave one.
    #[error(
        "Plaid refused the keys with error code {}; the stored keys were kept",
        code.as_ref().map_or("none", PlaidCode::as_str)
    )]
    PlaidKeysRefused { code: Option<PlaidCode> },
    /// Plaid could not be reached, or sent an answer the engine could not read.
    #[error("Plaid could not be reached; nothing was changed")]
    PlaidUnreachable,
    /// The connections of the Plaid Trial plan are used, so Plaid adds no bank.
    #[error("{}; nothing was changed", TRIAL_LIMIT_REACHED)]
    PlaidTrialConnectionLimit,
    /// The keys belong to another Plaid environment than the bank connections this data folder holds, or than a bank sign-in that may still make one (ADR-0013 decision 12).
    #[error(
        "this data folder holds bank connections, or a bank sign-in that may still make one, of Plaid's {} environment, and one data folder holds one environment",
        held.as_str()
    )]
    PlaidEnvironmentMismatch { held: Environment },
    /// No Plaid keys are stored, so no bank can be connected (ADR-0007 decision 1).
    #[error("no Plaid keys are stored")]
    PlaidKeysMissing,
    /// A bank sign-in is open: one runs at a time, and a restore waits for it (ADR-0017 decision 15).
    #[error("bank sign-in {} is open and waits for its result or the owner's answers", id.0)]
    SignInWaiting {
        id: SignInId,
        /// Where it stands, which decides the hint. `None` when it is no longer open or could not be read.
        stands: Option<OpenSignIn>,
    },
    /// No bank sign-in has this identifier.
    #[error("no bank sign-in has this identifier")]
    SignInNotFound,
    /// The bank sign-in is not in the state the command needs.
    #[error("bank sign-in {} is {}", id.0, state.as_str())]
    SignInNotWaiting { id: SignInId, state: SignInState },
    /// The answers do not name, for each new account with a closed match, one of its matches or none, each closed account once.
    #[error("the answers do not fit the sign-in's questions")]
    SignInAnswersInvalid,
    /// The bank sign-in finished at a bank that already has a live connection, so it was refused and no connection, account, or purchase of it was stored. A connection the refused sign-in already made at Plaid has its access token kept until it is removed there (ADR-0013 decision 5).
    #[error("this bank is already connected as connection {}, so the second sign-in was refused and nothing was added", connection.0)]
    BankAlreadyConnected { connection: ConnectionId },
    /// No bank connection has this identifier.
    #[error("no bank connection has this identifier")]
    ConnectionNotFound,
    /// Plaid removed the connection the owner confirmed, but a restore put another connection, or none, under its identifier meanwhile, so nothing was marked removed (ADR-0013 decision 13).
    #[error(
        "Plaid ended the bank connection that was shown, but a restore replaced the data meanwhile, so no connection was marked as removed here"
    )]
    ConnectionReplaced,
    /// The bank connection was removed, or Plaid no longer knows it, so it cannot be repaired (ADR-0013 decision 13).
    #[error("the bank connection was removed")]
    ConnectionRemoved,
    /// The account chosen for a bank's account is of another bank, or Plaid has not named the bank of one of them (issue #329).
    #[error(
        "the chosen account is of another bank, or the bank of one of the two is not known, so nothing was corrected"
    )]
    AccountOfAnotherBank,
    /// The account chosen for a bank's account is one that another account at a bank belongs to (issue #329).
    #[error(
        "another account at the bank belongs to the chosen account already, and one account cannot stand for two, so nothing was corrected"
    )]
    AccountReportedAlready,
    /// The bank's account does not belong to the account the owner's list showed (issue #329).
    #[error("the bank's account changed since it was listed, so nothing was corrected")]
    BankAccountChanged,
    /// No batch has this identifier.
    #[error("no batch has the identifier {}", batch.0)]
    BatchNotFound { batch: BatchId },
    /// The undo, an agent's or the owner's, does not accept the batch (ADR-0003 decision 8).
    #[error("batch {} cannot be undone: {reason}", batch.0)]
    BatchNotUndoable {
        batch: BatchId,
        reason: &'static str,
    },
    /// The batch was undone already (ADR-0025 decision 15).
    #[error("batch {} was undone already, by batch {}", batch.0, by.0)]
    AlreadyUndone { batch: BatchId, by: BatchId },
    /// Undoing the batch would count one purchase twice, on the transactions named, for the reason `cause` gives (ADR-0006 decisions 9 and 13).
    #[error("undoing batch {} would count one purchase twice, on transactions {}", batch.0, transactions.iter().map(|transaction| transaction.0.to_string()).collect::<Vec<_>>().join(", "))]
    UndoWouldCountTwice {
        batch: BatchId,
        transactions: Vec<TransactionId>,
        cause: CountedTwice,
    },
    /// A duplicate mark names one transaction on both sides.
    #[error("transaction {} cannot be a duplicate of itself", transaction.0)]
    DuplicateOfItself { transaction: TransactionId },
    /// The transaction to mark as a duplicate is pending, and its mark would not pass to its posted version (ADR-0006 decision 9).
    #[error("transaction {} is pending, and only a posted transaction is marked as a duplicate", transaction.0)]
    TransactionPending { transaction: TransactionId },
    /// The transaction a duplicate mark keeps is not counted (ADR-0006 decision 9).
    #[error("transaction {} is not counted, so it cannot be kept as the original of a duplicate", of.0)]
    KeptNotCounted { of: TransactionId },
    /// The transaction is marked as a duplicate of another transaction already.
    #[error("transaction {} is marked already as a duplicate of transaction {}", transaction.0, of.0)]
    AlreadyMarked {
        transaction: TransactionId,
        of: TransactionId,
    },
    /// The owner's separation names a transaction that the duplicate mark does not lead to through bank link moves alone (ADR-0006 decision 9).
    #[error("the duplicate mark of transaction {} does not lead to transaction {} through bank link moves alone", transaction.0, from.0)]
    NotSeparable {
        transaction: TransactionId,
        from: TransactionId,
    },
    /// The owner's separation would count a purchase more often than the live source that reports the most of its copies, on the transactions named, for the reason `cause` gives (ADR-0006 decision 9).
    #[error("separating transaction {} from transaction {} would count one purchase more often than a live source reports it, on transactions {}", transaction.0, from.0, transactions.iter().map(|transaction| transaction.0.to_string()).collect::<Vec<_>>().join(", "))]
    SeparationWouldCountTwice {
        transaction: TransactionId,
        from: TransactionId,
        transactions: Vec<TransactionId>,
        cause: CountedTwice,
    },
    /// The owner's undo of a separation would mark the transaction again as a duplicate of a transaction that is not counted (ADR-0006 decision 9).
    #[error("undoing batch {} would mark transaction {} again as a duplicate of transaction {}, which is not counted", batch.0, transaction.0, of.0)]
    UndoKeptNotCounted {
        batch: BatchId,
        transaction: TransactionId,
        of: TransactionId,
    },
    /// The owner's exclusion of an import would count a purchase more often than the live source that reports the most of its copies, on the transactions named (ADR-0006 decision 17).
    #[error("excluding import {} would count one purchase more often than a live source reports it, on transactions {}", import.0, transactions.iter().map(|transaction| transaction.0.to_string()).collect::<Vec<_>>().join(", "))]
    ExclusionWouldCountTwice {
        import: ImportId,
        transactions: Vec<TransactionId>,
    },
    /// No rule in force has this identifier.
    #[error("no rule in force has the identifier {}", rule.0)]
    RuleNotFound { rule: RuleId },
    /// A correction's expected category is not the record's current one (ADR-0025 decision 15).
    #[error("the current category is {}, not the category the correction expects", current.map_or_else(|| "none".to_owned(), |current| current.0.to_string()))]
    CategoryDiffers { current: Option<CategoryId> },
    /// A merge names two categories of different kinds (ADR-0009 decision 7).
    #[error("categories {} and {} are of different kinds, and only categories of one kind merge", category.0, into.0)]
    CategoryKindsDiffer {
        category: CategoryId,
        into: CategoryId,
    },
    /// A change of kind names the kind the category already has.
    #[error("category {} already has this kind", category.0)]
    CategoryKindUnchanged { category: CategoryId },
    /// A category the request names changed in a later batch, so the request is not applied and stays waiting (ADR-0003 decision 5).
    #[error("category {} changed in batch {} after the request was made", category.0, batch.0)]
    CategoryChanged {
        category: CategoryId,
        batch: BatchId,
    },
    /// An undo would give a rule or a transaction a category that the batch `merge` merged into another since; the owner undoes that merge first (ADR-0003 decision 5, ADR-0025 decision 22).
    #[error("undoing the batch would restore category {}, which batch {} merged into another since", category.0, merge.0)]
    CategoryMerged {
        category: CategoryId,
        merge: BatchId,
    },
    /// The owner's undo of a rename would give the category back a name that another category took since; names stay unique (ADR-0009 decision 6).
    #[error("another category took the name the undo would give back to category {} since", category.0)]
    OldNameTaken { category: CategoryId },
    /// A change of kind, its approval, or the owner's undo of an approved one names a category that another category is merged into by the batch `merge`; the owner undoes that merge first (ADR-0009 decisions 5 and 7).
    #[error("batch {} merged category {} into category {}, and a category's kind does not change while another category is merged into it", merge.0, merged.0, category.0)]
    CategoryHoldsMerge {
        category: CategoryId,
        merged: CategoryId,
        merge: BatchId,
    },
}

/// A row of a bank file that cannot be read: where it starts in the file, and why. The reason never carries text from the file.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct UnreadableRow {
    pub(crate) row: u64,
    pub(crate) reason: &'static str,
}

/// Most unreadable rows one message names; the rest are counted.
const NAMED_ROWS: usize = 20;

fn unreadable_message(rows: &[UnreadableRow]) -> String {
    let named: Vec<String> = rows
        .iter()
        .take(NAMED_ROWS)
        .map(|unreadable| format!("row {} ({})", unreadable.row, unreadable.reason))
        .collect();
    let mut message = format!(
        "the file cannot be imported, because these rows cannot be read: {}",
        named.join(", ")
    );
    if let Some(more) = rows.len().checked_sub(NAMED_ROWS).filter(|more| *more > 0) {
        message.push_str(&format!(", and {more} more rows"));
    }
    message
}

impl OpError {
    /// The stable code: lower snake_case.
    pub(crate) fn code(&self) -> &'static str {
        match self {
            Self::Internal(_) => "internal",
            Self::KeyNameTaken => "key_name_taken",
            Self::KeyNotFound => "key_not_found",
            Self::KeyNameInvalid => "key_name_invalid",
            Self::KeyMissing => "key_missing",
            Self::KeyUnknown => "key_unknown",
            Self::KeyRemoved { .. } => "key_removed",
            Self::NotAllowed => "not_allowed",
            Self::HostRefused => "host_refused",
            Self::OriginRefused => "origin_refused",
            Self::UnknownOperation => "unknown_operation",
            Self::InvalidRequest => "invalid_request",
            Self::VersionMissing { .. } => "version_missing",
            Self::VersionMismatch { .. } => "version_mismatch",
            Self::BackupsUnreachable { .. } => "backups_unreachable",
            Self::DiskFull { .. } => "disk_full",
            Self::BackupInvalid { .. } => "backup_invalid",
            Self::BackupNewer { .. } => "backup_newer",
            Self::BackupEnvironmentMismatch { .. } => "backup_environment_mismatch",
            Self::DatabaseNewer { .. } => "database_newer",
            Self::RestoreLosesConnections { .. } => "restore_loses_connections",
            Self::RemovalNotConfirmed { .. } => "removal_not_confirmed",
            Self::CategoryNameInvalid => "category_name_invalid",
            Self::CategoryNameTaken => "category_name_taken",
            Self::CategoryRequestWaiting { .. } => "category_request_waiting",
            Self::CategoryRequestNotFound { .. } => "category_request_not_found",
            Self::CategoryRequestNotWaiting { .. } => "category_request_not_waiting",
            Self::RequestTooLarge => "request_too_large",
            Self::TimedOut => "timed_out",
            Self::AccountNameInvalid => "account_name_invalid",
            Self::AccountNotFound => "account_not_found",
            Self::AccountClosed => "account_closed",
            Self::PlaidOnly => "plaid_only",
            Self::FileUnreadable { .. } => "file_unreadable",
            Self::FileNotRegular { .. } => "file_not_regular",
            Self::FileTooLarge { .. } => "file_too_large",
            Self::ImportNotFound => "import_not_found",
            Self::FileRefused { .. } => "file_refused",
            Self::AccountConnected => "account_connected",
            Self::CurrencyNotUsd => "currency_not_usd",
            Self::UnreadableRows { .. } => "unreadable_rows",
            Self::TooManyTransactions => "too_many_transactions",
            Self::TransactionNotInQueue { .. } => "transaction_not_in_queue",
            Self::TransactionNotFound { .. } => "transaction_not_found",
            Self::CategoryNotFound { .. } => "category_not_found",
            Self::TransferNeedsFullKey { .. } => "transfer_needs_full_key",
            Self::RuleTextTooShort => "rule_text_too_short",
            Self::RuleTextDoesNotMatch { .. } => "rule_text_does_not_match",
            Self::RuleExists { .. } => "rule_exists",
            Self::MerchantCategoryConflict { .. } => "merchant_category_conflict",
            Self::PlaidKeysRefused { .. } => "plaid_keys_refused",
            Self::PlaidUnreachable => "plaid_unreachable",
            Self::PlaidTrialConnectionLimit => "plaid_trial_connection_limit",
            Self::PlaidEnvironmentMismatch { .. } => "plaid_environment_mismatch",
            Self::PlaidKeysMissing => "plaid_keys_missing",
            Self::SignInWaiting { .. } => "sign_in_waiting",
            Self::SignInNotFound => "sign_in_not_found",
            Self::SignInNotWaiting { .. } => "sign_in_not_waiting",
            Self::SignInAnswersInvalid => "sign_in_answers_invalid",
            Self::BankAlreadyConnected { .. } => "bank_already_connected",
            Self::ConnectionNotFound => "connection_not_found",
            Self::ConnectionReplaced => "connection_replaced",
            Self::ConnectionRemoved => "connection_removed",
            Self::AccountOfAnotherBank => "account_of_another_bank",
            Self::AccountReportedAlready => "account_reported_already",
            Self::BankAccountChanged => "bank_account_changed",
            Self::BatchNotFound { .. } => "batch_not_found",
            Self::BatchNotUndoable { .. } => "batch_not_undoable",
            Self::AlreadyUndone { .. } => "already_undone",
            Self::UndoWouldCountTwice { .. } => "undo_would_count_twice",
            Self::DuplicateOfItself { .. } => "duplicate_of_itself",
            Self::KeptNotCounted { .. } => "kept_not_counted",
            Self::TransactionPending { .. } => "transaction_pending",
            Self::AlreadyMarked { .. } => "already_marked",
            Self::NotSeparable { .. } => "not_separable",
            Self::SeparationWouldCountTwice { .. } => "separation_would_count_twice",
            Self::UndoKeptNotCounted { .. } => "undo_kept_not_counted",
            Self::ExclusionWouldCountTwice { .. } => "exclusion_would_count_twice",
            Self::RuleNotFound { .. } => "rule_not_found",
            Self::CategoryDiffers { .. } => "category_differs",
            Self::CategoryKindsDiffer { .. } => "category_kinds_differ",
            Self::CategoryKindUnchanged { .. } => "category_kind_unchanged",
            Self::CategoryChanged { .. } => "category_changed",
            Self::CategoryMerged { .. } => "category_merged",
            Self::OldNameTaken { .. } => "old_name_taken",
            Self::CategoryHoldsMerge { .. } => "category_holds_merge",
        }
    }

    /// How to correct the error.
    pub(crate) fn hint(&self) -> Cow<'static, str> {
        let fixed = match self {
            Self::Internal(_) => {
                "try again; if it fails again, read the engine's log in the logs folder of the data folder"
            }
            Self::KeyNameTaken => "choose a name no key has used",
            Self::KeyNotFound => "list the keys to find the identifier",
            Self::KeyNameInvalid => "choose a name such as claude-code or sorter.laptop",
            Self::KeyMissing => {
                "send the key from BAGANG_API_KEY in the Authorization header as Bearer <key>"
            }
            Self::KeyUnknown => {
                "check BAGANG_API_KEY; the owner lists keys with bagang key list and creates one with bagang key create"
            }
            Self::KeyRemoved { .. } => "ask the owner for a new key: bagang key create",
            Self::NotAllowed => {
                "use a key whose kind allows this operation; owner commands run only on the owner socket"
            }
            Self::HostRefused => {
                "send the request to 127.0.0.1 and the port in settings.json, directly and not through a proxy"
            }
            Self::OriginRefused => {
                "call the engine from an agent or the command-line tool, not from a web page"
            }
            Self::UnknownOperation => "run bagang --help to see the commands",
            Self::InvalidRequest => "send a JSON object with only the fields the request takes",
            Self::VersionMissing { .. } => {
                "send the request with the bagang command-line tool of the server's version"
            }
            Self::VersionMismatch { .. } => RESTART,
            Self::BackupsUnreachable { .. } => {
                "attach the disk that holds the backups folder, or name another folder as backups_folder in settings.json"
            }
            Self::DiskFull { .. } => {
                "free space on the disk that holds this folder, then run the command again"
            }
            Self::BackupInvalid { .. } => {
                "name a backup file the engine made, by its full path: one in the backups folder"
            }
            Self::BackupNewer { .. } => "install the engine that made the backup to restore it",
            Self::BackupEnvironmentMismatch { .. } => {
                "one data folder holds one environment: restore this backup into a data folder of its own, named by BAGANG_DATA_DIR, with keys of its environment"
            }
            Self::RemovalNotConfirmed { .. } => {
                "run bagang bank remove <connection> at a terminal and answer yes, or run it with --yes"
            }
            Self::RestoreLosesConnections { .. } => {
                "run bagang restore <file> at a terminal and answer yes, or run it with --yes; bagang bank remove <id> before the restore ends a connection at Plaid"
            }
            Self::DatabaseNewer { .. } => {
                "install the newer engine, or restore the backup made before the upgrade: bagang restore <file>"
            }
            Self::CategoryNameInvalid => "choose a short plain name, such as Coffee",
            Self::CategoryNameTaken => {
                "list the categories to find the one that holds the name, or choose another name"
            }
            Self::CategoryRequestWaiting { .. } => {
                "wait for the owner to approve or decline the waiting request; sending it again changes nothing"
            }
            Self::CategoryRequestNotFound { .. } => {
                "list the requests to find the identifier: bagang request list"
            }
            Self::CategoryRequestNotWaiting { .. } => {
                "nothing more to answer; list the requests to see each one's state: bagang request list"
            }
            Self::RequestTooLarge => "send a request of at most 1 MiB",
            Self::TimedOut => {
                "send the same request again: it is safe, and a change already made is not made twice"
            }
            Self::AccountNameInvalid => "choose a short plain name, such as Credit union checking",
            Self::AccountNotFound => "list the accounts to find the identifier",
            Self::AccountClosed => {
                "import the file into an open account; list the accounts to find one"
            }
            Self::PlaidOnly => "connect the bank through Plaid: bagang bank connect",
            Self::ImportNotFound => "use the import identifier that the import's answer gave",
            Self::FileUnreadable { .. } => {
                "name a file the engine can read, by its path; the engine runs as your user"
            }
            Self::FileNotRegular { .. } => {
                "name the file downloaded from the bank itself, not a folder, a device, or a pipe"
            }
            Self::FileTooLarge { .. } => {
                "check that this is the file downloaded from the bank; if it is, download shorter periods, such as one year each, and import each file"
            }
            Self::FileRefused { .. } => {
                "nothing was stored; download the statement from the bank again as an OFX or QFX file that holds one account"
            }
            Self::AccountConnected => {
                "an account of a connected bank cannot be closed on its own, unless sync status shows a `not_listed_warning` for it, and its posted purchases stay counted; removing the bank is not the way to close one account: it closes all of that bank's accounts and cannot be undone"
            }
            Self::CurrencyNotUsd => {
                "state the currency as USD; a file in another currency cannot be imported"
            }
            Self::UnreadableRows { .. } => {
                "nothing was stored; fix those rows in the file, or the layout the command states, and import the file again"
            }
            Self::TooManyTransactions => "send the transactions in calls of 50 or fewer",
            Self::TransactionNotInQueue { .. } => {
                "read the work queue for the transactions waiting for a category"
            }
            Self::TransactionNotFound { .. } => "find the transaction to read its identifier",
            Self::CategoryNotFound { .. } => {
                "list the categories and rules to find a category that is offered"
            }
            Self::TransferNeedsFullKey { .. } => {
                "leave the transaction in the work queue for an agent with a full key, or choose a spending or income category"
            }
            Self::RuleTextTooShort => "name at least 3 characters of the merchant's text",
            Self::RuleTextDoesNotMatch { .. } => {
                "name text that the transaction's bank_text contains, ignoring case and repeated spaces"
            }
            Self::RuleExists { .. } => {
                "classify this transaction only, or change that rule's category with the correct operation"
            }
            Self::MerchantCategoryConflict { .. } => {
                "give one merchant text one category in a call, or classify one of the transactions for itself only"
            }
            Self::PlaidKeysRefused { .. } => {
                "copy the client_id and the secret of the chosen environment from the Keys page of the Plaid dashboard, and run bagang bank keys again"
            }
            Self::PlaidUnreachable => {
                "check the network connection and try again; Plaid's status page shows an outage"
            }
            Self::PlaidTrialConnectionLimit => TRIAL_LIMIT_WAY_ON,
            Self::PlaidEnvironmentMismatch { .. } => {
                "enter keys of that environment, or keep the other environment's data in a data folder of its own, named by BAGANG_DATA_DIR"
            }
            Self::PlaidKeysMissing => "enter the Plaid keys first: bagang bank keys",
            Self::SignInWaiting {
                stands: Some(OpenSignIn::Waiting(SignInKind::Connect)),
                ..
            } => {
                "run bagang bank connect and open the address it shows; to give up before you finish at the bank, run bagang bank cancel <id>"
            }
            Self::SignInWaiting {
                stands: Some(OpenSignIn::Waiting(SignInKind::Repair(ConnectionId(id)))),
                ..
            } => {
                return Cow::Owned(format!(
                    "it is a repair: run bagang bank repair {id} again and open the address it shows; to give up before you finish at the bank, run bagang bank cancel <id>"
                ));
            }
            Self::SignInWaiting {
                stands: Some(OpenSignIn::Expired(kind)),
                ..
            } => {
                let look = match kind {
                    SignInKind::Connect => Cow::Borrowed(
                        "a new bank that is connected is listed there, with no time in removed_at; run bagang bank connect again only if the look shows that this sign-in did not work",
                    ),
                    SignInKind::Repair(ConnectionId(id)) => Cow::Owned(format!(
                        "the repair of connection {id} has not worked while needs_repair is true for it, or while the error or consent_warning you repaired it for is still there after the next read; run bagang bank repair {id} again only if the look shows that it did not work"
                    )),
                };
                return Cow::Owned(format!(
                    "its address no longer works; if you did not finish at the bank, run bagang bank cancel <id>; if you finished at the bank, do not cancel it: the server asks Plaid for the result until about 6 hours after the address expired, but only while the Plaid keys are stored (bagang bank keys); look with bagang sync-status --owner: {look}"
                ));
            }
            Self::SignInWaiting {
                stands: Some(OpenSignIn::Answering),
                ..
            }
            | Self::SignInNotWaiting {
                state: SignInState::Answering,
                ..
            } => {
                "Plaid has made its connection, so it cannot be cancelled: run bagang bank connect to finish it, and answer any question it asks about a closed account"
            }
            Self::SignInWaiting { stands: None, .. } => {
                "look first with bagang sync-status --owner, which shows the banks that are connected; then try the refused command again"
            }
            Self::SignInNotFound => {
                "check the number, and look with bagang sync-status --owner, which shows the banks that are connected, before you run bagang bank connect"
            }
            Self::SignInNotWaiting {
                state: SignInState::Waiting,
                ..
            } => {
                "it has no questions to answer now: run the command that started it again (bagang bank connect, or bagang bank repair <connection>) to see where it stands"
            }
            Self::SignInNotWaiting {
                state: SignInState::Finished,
                ..
            } => {
                "this sign-in worked, so nothing is left to answer or cancel: bagang sync-status --owner shows its connection"
            }
            Self::SignInNotWaiting {
                state: SignInState::Cancelled | SignInState::Expired,
                ..
            } => {
                "it is over, with nothing left to answer or cancel; look with bagang sync-status --owner, which shows the banks that are connected, before you run bagang bank connect or bagang bank repair <connection> again; if the bank was removed, in this version totals can be wrong after the same bank is connected again"
            }
            Self::SignInAnswersInvalid => {
                "answer each question once, naming one of the closed accounts it lists or none, and name each closed account once"
            }
            Self::BankAlreadyConnected { .. } => {
                "to sign in again, run bagang bank repair <connection>; if the repair does not help, leave the bank connected: its posted purchases stay counted, and bagang sync-status --owner shows its state; one more account of that bank cannot be shared in this version"
            }
            Self::ConnectionNotFound => {
                "name a bank connection by the identifier bagang sync-status --owner shows for it"
            }
            Self::ConnectionReplaced => {
                "bagang sync-status --owner shows the bank connections the restored data holds; none of them was changed"
            }
            Self::ConnectionRemoved => {
                "a removed connection is not repaired, and its posted purchases stay counted; in this version totals can be wrong after the same bank is connected again"
            }
            Self::AccountOfAnotherBank => {
                "run bagang bank accounts <connection> and choose one of the accounts it offers, or a new account"
            }
            Self::AccountReportedAlready => {
                "run bagang bank accounts <connection> and choose one of the accounts it offers, or a new account; to swap two accounts, answer new for the first, then give the second its place, then give the first the place the second left"
            }
            Self::BankAccountChanged => {
                "run bagang bank accounts <connection> again to see which account it belongs to now"
            }
            Self::BatchNotFound { .. } => "read the history to find the batch's identifier",
            Self::BatchNotUndoable { .. } => {
                "read the history: each entry names its batch, actor, and operation; ask the owner about a batch an agent cannot undo"
            }
            Self::AlreadyUndone { .. } => {
                "nothing more to undo: the batch is reversed already, and sending the undo again changes nothing"
            }
            Self::UndoWouldCountTwice {
                cause: CountedTwice::Copies,
                ..
            } => {
                "nothing changed; the transactions named are counted copies of one purchase, more than any live source reports once the import is included again: exclude another import that reports one of them, then undo again; when no other import reports one of them, the import stays excluded"
            }
            Self::UndoWouldCountTwice {
                cause: CountedTwice::Reported,
                ..
            } => {
                "nothing changed; besides the marked transaction, the transactions named already count the marked transaction's row as often as any live source reports it, so the mark stays; when a transaction named is also a copy of the purchase the mark kept, mark it as a duplicate of the kept transaction too"
            }
            Self::UndoWouldCountTwice {
                cause: CountedTwice::KeptCopies,
                ..
            } => {
                "nothing changed; the transactions named are counted copies of the purchase the kept transaction holds, of its amount and posted date, more than any live source reports once the mark no longer joins the marked transaction's source to it; the kept transaction is among them and the marked transaction is not: mark one copy named, never the kept transaction, as a duplicate of the kept transaction, then undo again, and repeat only while the undo is refused"
            }
            Self::UndoWouldCountTwice {
                cause: CountedTwice::Kept,
                ..
            } => {
                "nothing changed; the second transaction named holds the purchase the duplicate mark kept now, reached through later duplicate marks and, while the kept transaction is not counted, bank link moves made after the mark: undo each later mark on that path, newest first, then undo again"
            }
            Self::UndoWouldCountTwice {
                cause: CountedTwice::Moved,
                ..
            } => {
                "nothing changed; the second transaction named holds the purchase the duplicate mark kept now, reached through bank link moves made after the mark, which cannot be undone, so the mark stays and says the two transactions named are one purchase: while the second transaction named is counted, the purchase is counted through it; while it is not, nothing counts the purchase until a source reports it again, and when the import that reports it is excluded, undo that exclusion. When the two are separate purchases, confirm it with bagang separate <first> --from <second>, which ends the mark, so each counts while a live source reports it, unless that would count a purchase more often than a source reports it; bagang undo <batch> --owner refuses to undo that separation while the transaction the mark kept is not counted, as it is after these link moves until a live source links it again, so the way back is then a new mark, with bagang duplicate <first> --of <second>. One purchase that a bank connected again reports in another account is one purchase: leave its mark"
            }
            Self::DuplicateOfItself { .. } => {
                "name the copy to mark and, with --of, the other transaction to keep"
            }
            Self::KeptNotCounted { .. } => {
                "keep a posted transaction that is not marked as a duplicate and that a live source reports; find transactions shows which are counted"
            }
            Self::TransactionPending { .. } => {
                "wait until the transaction posts, then mark its posted version"
            }
            Self::AlreadyMarked { .. } => {
                "nothing to mark: to mark it as a duplicate of another transaction, undo the batch that marked it with bagang undo <batch> --owner first"
            }
            Self::NotSeparable { .. } => {
                "nothing changed; name with --from the second transaction that bagang undo <batch> --owner names when it refuses to undo the mark, or, while no bank link moved after the mark, the transaction the mark kept; while a later duplicate mark is on that path, undo it first, newest first"
            }
            Self::SeparationWouldCountTwice {
                cause: CountedTwice::KeptCopies,
                ..
            } => {
                "nothing changed, and the mark stays; the transactions named are counted copies of the purchase the mark kept, of its amount and posted date, more than any live source reports once the mark no longer joins the separated transaction's source to it, and the separated transaction is not among them: mark one copy named, never the transaction the mark kept, as a duplicate of another copy named, with bagang duplicate <copy> --of <other>, then separate again"
            }
            Self::SeparationWouldCountTwice { .. } => {
                "nothing changed, and the mark stays; separating would count the separated transaction's purchase more often than any live source reports it: besides the separated transaction, the transactions named already count its row as often as a live source reports it"
            }
            Self::UndoKeptNotCounted { .. } => {
                "nothing changed; undoing the separation would mark the first transaction named again as a duplicate of the second, which is not counted now, so the separation stays. While a later duplicate mark made the second transaction a duplicate, undo each later mark first with bagang undo <batch> --owner, newest first, then undo again; while its import is excluded, undo that exclusion first, then undo again. While bank link moves made after the mark took its link and no live source links it, the way back is a new mark: when the first transaction is one purchase with the transaction the separation named with --from, or with another counted transaction that holds that purchase now, mark it with bagang duplicate <first> --of <transaction>, which the owner can undo"
            }
            Self::ExclusionWouldCountTwice { .. } => {
                "nothing changed, and the import stays live; the transactions named are counted copies of one purchase, of its amount and posted date, more than any live source would report once the import is excluded: exclude another import that reports one of them first, then exclude this import again; when each of those exclusions is refused too, the import stays live and the count stays as it is"
            }
            Self::RuleNotFound { .. } => "list the categories and rules to find a rule in force",
            Self::CategoryDiffers { .. } => {
                "read the record's current category and send it as expected; a transaction with no category is classified, not corrected; a correction already made is not made twice"
            }
            Self::CategoryKindsDiffer { .. } => {
                "merge categories of one kind; list the categories and rules to read each one's kind, or ask first to change one's kind"
            }
            Self::CategoryKindUnchanged { .. } => {
                "nothing to ask: the category has this kind; list the categories and rules to read each one's kind"
            }
            Self::CategoryChanged { .. } => {
                "decline the request: bagang request decline <id>; the agent can ask again for the categories as they are now"
            }
            Self::CategoryMerged { .. } => {
                "nothing changed; only the owner undoes the merge, with bagang undo <merge batch> --owner, and then this undo can be sent again"
            }
            Self::OldNameTaken { .. } => {
                "nothing changed; rename the category that holds the name now, on an approved request, then undo again"
            }
            Self::CategoryHoldsMerge { .. } => {
                "nothing changed; the owner undoes the merge first, with bagang undo <merge batch> --owner, and then this can be sent again"
            }
        };
        Cow::Borrowed(fixed)
    }
}

impl From<StorageError> for OpError {
    fn from(error: StorageError) -> Self {
        match error {
            StorageError::Internal(source) => Self::Internal(source),
            StorageError::UpgradeViolation { .. } => Self::Internal(Box::new(error)),
            StorageError::KeyNameTaken => Self::KeyNameTaken,
            StorageError::KeyNotFound => Self::KeyNotFound,
            StorageError::CategoryNameTaken => Self::CategoryNameTaken,
            StorageError::CategoryRequestWaiting(id) => Self::CategoryRequestWaiting { id },
            StorageError::CategoryRequestNotFound(id) => Self::CategoryRequestNotFound { id },
            StorageError::CategoryRequestNotWaiting(id, state) => {
                Self::CategoryRequestNotWaiting { id, state }
            }
            StorageError::CategoryKindsDiffer { category, into } => {
                Self::CategoryKindsDiffer { category, into }
            }
            StorageError::CategoryKindUnchanged(category) => {
                Self::CategoryKindUnchanged { category }
            }
            StorageError::CategoryChanged { category, batch } => {
                Self::CategoryChanged { category, batch }
            }
            StorageError::OldNameTaken(category) => Self::OldNameTaken { category },
            StorageError::CategoryHoldsMerge {
                category,
                merged,
                batch,
            } => Self::CategoryHoldsMerge {
                category,
                merged,
                merge: batch,
            },
            StorageError::CategoryMerged { category, batch } => Self::CategoryMerged {
                category,
                merge: batch,
            },
            StorageError::AccountNotFound => Self::AccountNotFound,
            StorageError::TransactionNotInQueue(transaction) => {
                Self::TransactionNotInQueue { transaction }
            }
            StorageError::CategoryNotFound(category) => Self::CategoryNotFound { category },
            StorageError::RuleTextTooShort => Self::RuleTextTooShort,
            StorageError::RuleTextDoesNotMatch(transaction) => {
                Self::RuleTextDoesNotMatch { transaction }
            }
            StorageError::RuleExists(rule) => Self::RuleExists { rule },
            StorageError::RuleCategoryConflict(_) => Self::Internal(Box::new(error)),
            StorageError::AccountClosed => Self::AccountClosed,
            StorageError::ImportNotFound => Self::ImportNotFound,
            StorageError::AccountConnected => Self::AccountConnected,
            StorageError::SignInAnswersInvalid => Self::SignInAnswersInvalid,
            StorageError::ConnectionNotFound => Self::ConnectionNotFound,
            StorageError::ConnectionReplaced => Self::ConnectionReplaced,
            StorageError::ConnectionRemoved => Self::ConnectionRemoved,
            StorageError::AccountOfAnotherBank => Self::AccountOfAnotherBank,
            StorageError::AccountReportedAlready => Self::AccountReportedAlready,
            StorageError::BankAccountChanged => Self::BankAccountChanged,
            StorageError::BankAlreadyConnected(connection) => {
                Self::BankAlreadyConnected { connection }
            }
            StorageError::BatchNotFound(batch) => Self::BatchNotFound { batch },
            StorageError::BatchNotUndoable { batch, reason } => {
                Self::BatchNotUndoable { batch, reason }
            }
            StorageError::AlreadyUndone { batch, by } => Self::AlreadyUndone { batch, by },
            StorageError::UndoWouldCountTwice {
                batch,
                transactions,
                cause,
            } => Self::UndoWouldCountTwice {
                batch,
                transactions,
                cause,
            },
            StorageError::DuplicateOfItself(transaction) => Self::DuplicateOfItself { transaction },
            StorageError::KeptNotCounted(of) => Self::KeptNotCounted { of },
            StorageError::TransactionPending(transaction) => {
                Self::TransactionPending { transaction }
            }
            StorageError::AlreadyMarked { transaction, of } => {
                Self::AlreadyMarked { transaction, of }
            }
            StorageError::NotSeparable { transaction, from } => {
                Self::NotSeparable { transaction, from }
            }
            StorageError::SeparationWouldCountTwice {
                transaction,
                from,
                transactions,
                cause,
            } => Self::SeparationWouldCountTwice {
                transaction,
                from,
                transactions,
                cause,
            },
            StorageError::UndoKeptNotCounted {
                batch,
                transaction,
                of,
            } => Self::UndoKeptNotCounted {
                batch,
                transaction,
                of,
            },
            StorageError::ExclusionWouldCountTwice {
                import,
                transactions,
            } => Self::ExclusionWouldCountTwice {
                import,
                transactions,
            },
            StorageError::TransactionNotFound(transaction) => {
                Self::TransactionNotFound { transaction }
            }
            StorageError::RuleNotFound(rule) => Self::RuleNotFound { rule },
            StorageError::CategoryDiffers { current } => Self::CategoryDiffers { current },
        }
    }
}

/// What a command stopped by a full disk left behind, for its message: `left`, the new backup, or nothing.
fn what_stays(left: Option<&Path>) -> String {
    match left {
        None => "nothing was changed".to_owned(),
        Some(file) => format!(
            "the command did not finish, and the backup it made stays: {}",
            file.display()
        ),
    }
}

impl From<BackupError> for OpError {
    fn from(error: BackupError) -> Self {
        match error {
            // A folder or file that cannot be created for want of room.
            BackupError::Unreachable { folder, source }
                if source.kind() == std::io::ErrorKind::StorageFull =>
            {
                Self::DiskFull {
                    folder,
                    left: None,
                    source: Box::new(source),
                }
            }
            BackupError::Unreachable { folder, .. } => Self::BackupsUnreachable { folder },
            BackupError::DiskFull {
                folder,
                left,
                source,
            } => Self::DiskFull {
                folder,
                left,
                source: Box::new(source),
            },
            BackupError::Storage(error) => error.into(),
            BackupError::CheckFailed => Self::Internal(Box::new(error)),
        }
    }
}

impl From<RestoreError> for OpError {
    fn from(error: RestoreError) -> Self {
        match error {
            RestoreError::NotABackup { file, reason } => Self::BackupInvalid { file, reason },
            RestoreError::Newer { found, known } => Self::BackupNewer { found, known },
            RestoreError::Backup(error) => error.into(),
            RestoreError::SignInWaiting { id } => Self::SignInWaiting { id, stands: None },
            RestoreError::EnvironmentMismatch { backup, keys } => {
                Self::BackupEnvironmentMismatch { backup, keys }
            }
            RestoreError::LosesConnections { connections } => {
                Self::RestoreLosesConnections { connections }
            }
            RestoreError::DiskFull {
                folder,
                left,
                source,
            } => Self::DiskFull {
                folder,
                left,
                source: Box::new(source),
            },
            RestoreError::Storage(error) => error.into(),
        }
    }
}

impl From<CsvError> for OpError {
    fn from(error: CsvError) -> Self {
        match error {
            CsvError::CurrencyNotUsd => Self::CurrencyNotUsd,
            CsvError::UnreadableRows(rows) => Self::UnreadableRows {
                rows: rows
                    .into_iter()
                    .map(|unreadable| UnreadableRow {
                        row: unreadable.row,
                        reason: unreadable.problem.reason(),
                    })
                    .collect(),
            },
        }
    }
}

impl From<NewerDatabase> for OpError {
    fn from(newer: NewerDatabase) -> Self {
        Self::DatabaseNewer {
            found: newer.found,
            known: newer.known,
        }
    }
}

#[cfg(test)]
mod tests;
