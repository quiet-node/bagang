//! Storage: the SQLite database, and the only user of rusqlite (ADR-0020 decision 1, ADR-0011).
//!
//! One thread owns the write connection and `READ_CONNECTIONS` threads own the read-only connections. Work reaches them as jobs over a channel, and each job replies on a oneshot channel. No rusqlite type appears outside this module.

mod accounts;
mod backup;
mod categories;
mod category_requests;
mod connection;
mod correct;
#[cfg(test)]
mod disk_full_tests;
mod duplicates;
mod find;
mod history;
mod imports;
mod jobs;
mod journal;
mod keys;
mod overview;
mod owner_undo;
mod refusals;
mod restore;
mod rules;
#[cfg(test)]
mod scaling_tests;
mod sign_in;
mod sync;
mod sync_status;
#[cfg(test)]
pub(crate) mod testing;
mod undo;
mod upgrade;
mod worker;

pub(crate) use accounts::{Account, AccountId};
pub(crate) use backup::{
    BEFORE_RESTORE_KEPT, BackupError, SafetyBackup, before_upgrade, remove_temporary,
};
pub(crate) use categories::{Category, CategoryId};
#[cfg(test)]
pub(crate) use category_requests::Approval;
pub(crate) use category_requests::{
    AnsweredBy, CategoryChange, CategoryKind, CategoryRequest, CategoryRequestId, Merged,
    RequestState,
};
pub(crate) use find::{Filter, FoundTransaction, TransactionState};
#[cfg(test)]
pub(crate) use history::EntryId;
pub(crate) use history::{Entry, HistoryFilter, Place};
pub(crate) use imports::{Format, ImportId, ImportedRow};
pub(crate) use jobs::{JOBS, Job, JobRecord, RETRY, due};
pub(crate) use journal::{Actor, BatchId, Journal, Mode, NewBatch, Operation, Record};
pub(crate) use keys::{Key, KeyId, KeyKind};
pub(crate) use overview::{CategorySpending, Line};
pub(crate) use refusals::RefusedCount;
pub(crate) use restore::{LostConnection, RestoreError, named_connections};
#[cfg(test)]
pub(crate) use rules::SetBy;
pub(crate) use rules::{Classified, Explanation, QueueItem, Rule, RuleId};
pub(crate) use sign_in::{
    Admission, Connected, DroppedConnection, Ending, HeldConnection, NewAccount, NewSignIn,
    RepairEnd, SignIn, SignInId, SignInKind, SignInState,
};
pub(crate) use sync::{
    Applied, BankAccount, ConnectionId, ConnectionToken, LinkId, PolledConnection, RefusalId,
    SyncFailure, TransactionId,
};
pub(crate) use sync_status::{
    AccountStatus, LoadingConnection, Notices, RemovableConnection, StoppedConnection,
};
#[cfg(test)]
pub(crate) use undo::RULE_CHANGED;
pub(crate) use upgrade::SCHEMA_VERSION;

use connection::Role;
use rusqlite::Connection;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The database file inside the data folder.
pub(crate) const DATABASE_FILE: &str = "bagang.db";

/// How many read-only connections serve reads (ADR-0011 decision 3).
pub(crate) const READ_CONNECTIONS: usize = 4;

/// The reply to one job. A synchronous caller waits with `blocking_recv`, an asynchronous one awaits it. Dropping it never cancels the job.
pub(crate) type Reply<T> = tokio::sync::oneshot::Receiver<T>;

/// Why an owner's undo would count a purchase twice, which decides what the owner does about it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CountedTwice {
    /// The undo of an exclusion would leave the transactions named, the counted copies of one purchase, more of them than the live source that reports the most of them (ADR-0006 decision 13).
    Copies,
    /// The undo of a duplicate mark would count the marked transaction beside the other transactions named, copies of its purchase a source reported while the mark stood, which already count it as often as the live source that reports the most of them (ADR-0006 decision 9).
    Reported,
    /// The undo of a duplicate mark would leave the transactions named, the counted copies of the purchase the kept transaction holds, the kept transaction among them and the marked transaction not, more of them than the live source that reports the most of them, because the marked transaction's source no longer reaches that purchase through the mark (ADR-0006 decision 9).
    KeptCopies,
    /// The undo of a duplicate mark would count the first transaction named beside the second, which the kept transaction's later marks, and moved links, lead to (ADR-0006 decision 9).
    Kept,
    /// The undo of a duplicate mark would count the first transaction named beside the second, which bank link moves made after the mark, and no later mark, lead to (ADR-0006 decision 9). Whether the two are one purchase is the owner's call, which the owner's separation of the two answers.
    Moved,
}

/// Why a storage call failed.
#[derive(Debug, thiserror::Error)]
pub(crate) enum StorageError {
    /// An unexpected database or file failure. The source is kept for the log and never shown.
    #[error("the database failed")]
    Internal(#[source] Box<dyn std::error::Error + Send + Sync>),
    /// A step of the upgrade left a reference to a row that does not exist, so the upgrade was cancelled.
    #[error(
        "the upgrade to schema version {version} failed its foreign key check and was cancelled"
    )]
    UpgradeViolation { version: u32 },
    /// A key holds this name, or held it before it was removed (ADR-0023 decision 20).
    #[error("a key with this name exists or existed")]
    KeyNameTaken,
    /// No key has this identifier.
    #[error("no key has this identifier")]
    KeyNotFound,
    /// A category holds this name, ignoring case (ADR-0009 decision 6).
    #[error("a category holds this name")]
    CategoryNameTaken,
    /// An identical category request is waiting (ADR-0009 decision 7).
    #[error("an identical category request is waiting")]
    CategoryRequestWaiting(CategoryRequestId),
    /// No category request has this identifier.
    #[error("no category request has this identifier")]
    CategoryRequestNotFound(CategoryRequestId),
    /// The category request is answered or lapsed, so it is no longer waiting (ADR-0009 decision 4).
    #[error("the category request is no longer waiting")]
    CategoryRequestNotWaiting(CategoryRequestId, RequestState),
    /// A merge names two categories of different kinds (ADR-0009 decision 7).
    #[error("the categories of a merge are of different kinds")]
    CategoryKindsDiffer {
        category: CategoryId,
        into: CategoryId,
    },
    /// A change of kind names the kind the category has.
    #[error("the category already has this kind")]
    CategoryKindUnchanged(CategoryId),
    /// The batch `batch` changed `category` after the request was made, so the request is not applied (ADR-0003 decision 5).
    #[error("a category the request names changed after it was made")]
    CategoryChanged {
        category: CategoryId,
        batch: BatchId,
    },
    /// An undo would give a rule or a transaction `category`, which the batch `batch` merged into another since (ADR-0003 decision 5).
    #[error("the category an undo would restore was merged into another since")]
    CategoryMerged {
        category: CategoryId,
        batch: BatchId,
    },
    /// The owner's undo of a rename would give `category` back a name another category took since (ADR-0009 decision 6).
    #[error("another category holds the name the undo would give back")]
    OldNameTaken(CategoryId),
    /// A change of kind, its approval, or the owner's undo of an approved one would change the kind of `category` while `merged` is merged into it by the batch `batch`, so the transactions the merge moved would change kind with it (ADR-0009 decisions 5 and 7).
    #[error("another category is merged into the category whose kind would change")]
    CategoryHoldsMerge {
        category: CategoryId,
        merged: CategoryId,
        batch: BatchId,
    },
    /// No account has this identifier.
    #[error("no account has this identifier")]
    AccountNotFound,
    /// The transaction is not in the work queue, or does not exist.
    #[error("the transaction is not in the work queue")]
    TransactionNotInQueue(TransactionId),
    /// The category does not exist, or is merged into another.
    #[error("the category is not offered")]
    CategoryNotFound(CategoryId),
    /// A rule's merchant text is under 3 characters in its matching form.
    #[error("the rule's merchant text is too short")]
    RuleTextTooShort,
    /// A rule's merchant text is not in the description of the transaction it classifies.
    #[error("the rule's merchant text does not match the transaction")]
    RuleTextDoesNotMatch(TransactionId),
    /// A rule in force holds the same merchant text.
    #[error("a rule holds this merchant text")]
    RuleExists(RuleId),
    /// A rule this batch made holds the same merchant text with another category.
    #[error("a rule made in this batch holds this merchant text with another category")]
    RuleCategoryConflict(RuleId),
    /// No file import has this identifier.
    #[error("no file import has this identifier")]
    ImportNotFound,
    /// The account is closed, and accepts no import (ADR-0024 decision 13).
    #[error("the account is closed")]
    AccountClosed,
    /// The account belongs to a provider connection that is not removed (ADR-0024 decision 13).
    #[error("the account belongs to a bank connection that exists")]
    AccountConnected,
    /// No batch has this identifier.
    #[error("no batch has this identifier")]
    BatchNotFound(BatchId),
    /// The undo, an agent's or the owner's, does not accept the batch, for `reason` (ADR-0003 decision 8).
    #[error("the batch cannot be undone: {reason}")]
    BatchNotUndoable {
        batch: BatchId,
        reason: &'static str,
    },
    /// The batch was undone already, by the batch `by` (ADR-0025 decision 15).
    #[error("the batch was undone already")]
    AlreadyUndone { batch: BatchId, by: BatchId },
    /// The owner's undo of `batch` would count a purchase twice on `transactions`, for the reason `cause` gives.
    #[error("undoing the batch would count a purchase twice")]
    UndoWouldCountTwice {
        batch: BatchId,
        transactions: Vec<TransactionId>,
        cause: CountedTwice,
    },
    /// No transaction has this identifier.
    #[error("no transaction has this identifier")]
    TransactionNotFound(TransactionId),
    /// A transaction is named as a duplicate of itself.
    #[error("a transaction is not a duplicate of itself")]
    DuplicateOfItself(TransactionId),
    /// The transaction to mark as a duplicate is pending (ADR-0006 decision 9).
    #[error("a pending transaction is not marked as a duplicate")]
    TransactionPending(TransactionId),
    /// The transaction a duplicate mark keeps is not counted (ADR-0006 decision 9).
    #[error("the transaction kept is not counted")]
    KeptNotCounted(TransactionId),
    /// The transaction is marked as a duplicate of `of` already.
    #[error("the transaction is marked as a duplicate already")]
    AlreadyMarked {
        transaction: TransactionId,
        of: TransactionId,
    },
    /// The owner's separation of `transaction` from `from` is refused: the duplicate mark of `transaction` does not lead to `from` through bank link moves alone (ADR-0006 decision 9).
    #[error(
        "the duplicate mark does not lead to the transaction named through bank link moves alone"
    )]
    NotSeparable {
        transaction: TransactionId,
        from: TransactionId,
    },
    /// The owner's separation of `transaction` from `from` would count a purchase on `transactions` more often than the live source that reports the most of its copies, for the reason `cause` gives (ADR-0006 decision 9).
    #[error("separating the purchases would count a purchase more often than a source reports it")]
    SeparationWouldCountTwice {
        transaction: TransactionId,
        from: TransactionId,
        transactions: Vec<TransactionId>,
        cause: CountedTwice,
    },
    /// The owner's undo of `batch`, a separation, would mark `transaction` again as a duplicate of `of`, which is not counted (ADR-0006 decision 9).
    #[error("undoing the separation would keep a transaction that is not counted")]
    UndoKeptNotCounted {
        batch: BatchId,
        transaction: TransactionId,
        of: TransactionId,
    },
    /// The owner's exclusion of `import` would leave a purchase counted, on `transactions`, more often than the live source that reports the most of its copies (ADR-0006 decision 17).
    #[error("excluding the import would count a purchase more often than a live source reports it")]
    ExclusionWouldCountTwice {
        import: ImportId,
        transactions: Vec<TransactionId>,
    },
    /// No rule in force has this identifier.
    #[error("no rule in force has this identifier")]
    RuleNotFound(RuleId),
    /// A correction's expected category is not the current one, which is `current`, or none (ADR-0004 decision 4).
    #[error("the current category is not the expected one")]
    CategoryDiffers { current: Option<CategoryId> },
    /// The sign-in is not answering, or an account named to reopen is not a closed account of the same institution and last four digits that no connection holds.
    #[error("the answers do not fit the sign-in")]
    SignInAnswersInvalid,
    /// No provider connection has this identifier.
    #[error("no bank connection has this identifier")]
    ConnectionNotFound,
    /// The connection under this identifier is no longer the one its removal was confirmed for, because a restore replaced it (ADR-0013 decision 13).
    #[error("another connection, or none, has this identifier now")]
    ConnectionReplaced,
    /// The provider connection was removed (ADR-0013 decision 13).
    #[error("the bank connection was removed")]
    ConnectionRemoved,
    /// The bank of an answering connect has this live connection by now, so the connect was refused and ended (ADR-0013 decision 5).
    #[error("the bank is already connected")]
    BankAlreadyConnected(ConnectionId),
    /// The account chosen for a bank's account is of another bank, or Plaid has not named the bank of one of them (issue #329).
    #[error("the chosen account is of another bank, or the bank of one of the two is not known")]
    AccountOfAnotherBank,
    /// The account chosen for a bank's account is one that another account at a bank belongs to (issue #329).
    #[error("another account at a bank belongs to the chosen account")]
    AccountReportedAlready,
    /// The bank's account does not belong to the account that the owner's list showed (issue #329).
    #[error("the bank account changed since it was listed")]
    BankAccountChanged,
}

impl StorageError {
    /// Whether this failure is a write that found no room left on its disk, as the operating system or SQLite reports it. Any other failed write is not, such as one over a size limit or without permission.
    fn is_disk_full(&self) -> bool {
        let Self::Internal(source) = self else {
            return false;
        };
        let full = Some(rusqlite::ErrorCode::DiskFull);
        source
            .downcast_ref::<std::io::Error>()
            .is_some_and(|error| error.kind() == std::io::ErrorKind::StorageFull)
            || source
                .downcast_ref::<rusqlite::Error>()
                .is_some_and(|error| error.sqlite_error_code() == full)
    }
}

impl From<rusqlite::Error> for StorageError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Internal(Box::new(error))
    }
}

/// A database whose schema version is above the newest this engine knows. It is never upgraded (ADR-0017 decision 10), and only a restore that replaces it opens it for writing, to move the changes in its write-ahead file into it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error(
    "the database is at schema version {found}, newer than version {known}, the newest this engine knows; install the newer engine, or restore the backup made before the upgrade"
)]
pub(crate) struct NewerDatabase {
    pub(crate) found: u32,
    pub(crate) known: u32,
}

/// The schema version of a database file, read without writing to it.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Schema {
    /// At the newest version this engine knows.
    Current,
    /// Older than this engine knows, or a file that does not exist yet (version 0): opening it upgrades it.
    Behind { found: u32, known: u32 },
    /// Newer than this engine knows.
    Newer(NewerDatabase),
}

/// The result of opening a database.
#[expect(
    clippy::large_enum_variant,
    reason = "made once at startup and unpacked at once; a box would only add an allocation"
)]
pub(crate) enum Opened {
    /// Upgraded if it needed it, and ready.
    Ready(Database),
    /// Newer than this engine knows: left as it was.
    Newer(NewerDatabase),
}

/// An open database: the reader threads and the writer thread, or a database newer than this engine that waits for a restore.
///
/// Fields drop in order, so the readers close first and the writer closes last. The last connection to close checkpoints the write-ahead file into the database and removes it, which a read-only connection cannot do.
pub(crate) struct Database {
    readers: worker::Worker,
    writer: worker::Worker,
    /// The database file.
    path: PathBuf,
    /// Held while a backup or a restore runs, so one runs at a time.
    maintenance: Arc<tokio::sync::Mutex<()>>,
    /// Held while Plaid keys are checked and stored, a connect or a repair is started, or a restore runs: see [`Database::environment_turn`].
    environment: tokio::sync::Mutex<()>,
    /// Set while the database is newer than this engine knows and no connection is open.
    newer: std::sync::Mutex<Option<NewerDatabase>>,
    /// The upgrade steps this engine knows: every step, except in a test that plays an older engine.
    steps: &'static [upgrade::Step],
}

/// Read access on a read-only connection.
pub(crate) struct Reader<'c> {
    conn: &'c Connection,
}

/// Reads the schema version of the database at `path` on a read-only connection, without writing to it. A missing file is version 0.
pub(crate) fn inspect(path: &Path) -> Result<Schema, StorageError> {
    inspect_against(path, SCHEMA_VERSION)
}

/// Reads the schema version of the database at `path`, as an engine that knows up to version `known` sees it.
fn inspect_against(path: &Path, known: u32) -> Result<Schema, StorageError> {
    let found = if path.exists() {
        upgrade::user_version(&connection::open(path, Role::Reader)?)?
    } else {
        0
    };
    Ok(match found.cmp(&known) {
        std::cmp::Ordering::Equal => Schema::Current,
        std::cmp::Ordering::Less => Schema::Behind { found, known },
        std::cmp::Ordering::Greater => Schema::Newer(NewerDatabase { found, known }),
    })
}

/// Opens the database at `path`, creating it when it does not exist.
///
/// A database newer than this engine knows is reported as [`Opened::Newer`] after a read-only look, before any connection opens it for writing. Otherwise every pending upgrade step runs, the write connection runs `PRAGMA optimize=0x10002`, and the read connections open.
pub(crate) fn open(path: &Path) -> Result<Opened, StorageError> {
    open_with(path, upgrade::STEPS)
}

/// Opens the database at `path` as an engine that knows the upgrade steps `steps`.
fn open_with(path: &Path, steps: &'static [upgrade::Step]) -> Result<Opened, StorageError> {
    if let Schema::Newer(newer) = inspect_against(path, upgrade::newest(steps))? {
        return Ok(Opened::Newer(newer));
    }
    let (writer, readers) = match connect(path, steps)? {
        Ok(connections) => connections,
        Err(newer) => return Ok(Opened::Newer(newer)),
    };
    Ok(Opened::Ready(Database {
        readers: worker::Worker::start("bagang-reader", readers)?,
        writer: worker::Worker::start("bagang-writer", vec![writer])?,
        path: path.to_path_buf(),
        maintenance: Arc::new(tokio::sync::Mutex::new(())),
        environment: tokio::sync::Mutex::new(()),
        newer: std::sync::Mutex::new(None),
        steps,
    }))
}

/// Opens the write connection, runs every pending step of `steps` and `PRAGMA optimize=0x10002` on it, then opens the read connections. A database found newer inside the upgrade's transaction is left as it was.
fn connect(
    path: &Path,
    steps: &[upgrade::Step],
) -> Result<Result<(Connection, Vec<Connection>), NewerDatabase>, StorageError> {
    let mut writer = connection::open(path, Role::Writer)?;
    if let upgrade::Outcome::Newer(newer) = upgrade::run(&mut writer, steps)? {
        return Ok(Err(newer));
    }
    writer.pragma_update(None, "optimize", 0x10002)?;
    let readers = (0..READ_CONNECTIONS)
        .map(|_| connection::open(path, Role::Reader))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Ok((writer, readers)))
}

impl Database {
    /// Writes one batch: the batch row, then `change`, which records each change and its journal entry through the [`Journal`], all in one immediate transaction on the write connection.
    ///
    /// A change that writes no journal entry, unless it is an undo that settled its target ([`Journal::settle`]), and a preview, are rolled back, and the reply holds `None` for the batch. An error from `change`, its own or a storage error, rolls back everything.
    pub(crate) fn write<T, E>(
        &self,
        batch: NewBatch,
        mode: Mode,
        change: impl FnOnce(&mut Journal<'_>) -> Result<T, E> + Send + 'static,
    ) -> Reply<Result<(Option<BatchId>, T), E>>
    where
        T: Send + 'static,
        E: From<StorageError> + Send + 'static,
    {
        let (reply, receiver) = tokio::sync::oneshot::channel();
        self.writer.submit(Box::new(move |conn| {
            // The receiver may be gone; the job has run and committed either way.
            let _ = reply.send(journal::write_batch(conn, &batch, mode, change));
        }));
        receiver
    }

    /// Waits until no keys are being replaced, no connect or repair is being started, and no restore runs, and holds the turn until the guard is dropped. Storing keys and a restore compare Plaid environments, so both at once could leave keys of one environment beside a connection of the other. A connect or a repair compares none: it holds the turn until its sign-in is stored, so that neither of those runs meanwhile.
    pub(crate) async fn environment_turn(&self) -> tokio::sync::MutexGuard<'_, ()> {
        self.environment.lock().await
    }

    /// The database file.
    #[cfg(test)]
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    /// Runs `query` on one of the read-only connections.
    pub(crate) fn read<T: Send + 'static>(
        &self,
        query: impl FnOnce(&Reader<'_>) -> T + Send + 'static,
    ) -> Reply<T> {
        let (reply, receiver) = tokio::sync::oneshot::channel();
        self.readers.submit(Box::new(move |conn| {
            let _ = reply.send(query(&Reader { conn }));
        }));
        receiver
    }
}

#[cfg(test)]
mod tests;
