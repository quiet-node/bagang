//! The server: the HTTP listener for agents on 127.0.0.1 and the owner socket, each with its own router (ADR-0010 decisions 4 and 6, ADR-0014 decision 2, ADR-0016).

mod agent;
mod owner;

use crate::data_folder::KEY_FILE;
use crate::key_file::{self, KeyFileError};
use crate::ops::{OpError, VERSION, gone};
use crate::plaid::{Bank, PlaidClient, StandIn};
use crate::scheduler;
use crate::settings::Settings;
use crate::sign_in::{self, SignIns};
use crate::storage::{self, BackupError, Database, Opened, SafetyBackup, Schema, StorageError};
use axum::extract::Request;
use axum::http::{StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use std::borrow::Cow;
use std::future::{Future, IntoFuture};
use std::net::{Ipv4Addr, SocketAddr};
use std::os::unix::fs::{FileTypeExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::net::{TcpListener, UnixListener};

/// The owner socket inside the data folder (ADR-0017 decision 1).
pub(crate) const OWNER_SOCKET: &str = "owner.sock";

/// macOS holds a socket's path in 104 bytes, so a path of this length or longer is refused (ADR-0010 decision 6).
const SOCKET_PATH_LIMIT: usize = 104;

/// The header that carries the tool's version (ADR-0016 decision 13).
pub(crate) const VERSION_HEADER: &str = "bagang-version";

/// Why the server cannot start or stopped. Each message says what to change.
#[derive(Debug, thiserror::Error)]
pub(crate) enum ServerError {
    #[error(
        "the owner socket's path {} is {length} bytes, and it must be shorter than 104; move the data folder to a shorter path with BAGANG_DATA_DIR",
        path.display()
    )]
    SocketPathTooLong { path: PathBuf, length: usize },
    #[error(
        "port {port} on 127.0.0.1 is taken by another program; stop that program, or name another port in {}",
        settings.display()
    )]
    PortTaken { port: u16, settings: PathBuf },
    #[error(
        "another server is using the owner socket {}; stop it first",
        path.display()
    )]
    OwnerSocketInUse { path: PathBuf },
    #[error("{what} failed")]
    Io {
        what: &'static str,
        #[source]
        source: std::io::Error,
    },
    #[error(transparent)]
    Storage(#[from] StorageError),
    /// The backup before an upgrade failed, so the database was left as it was (ADR-0017 decision 9).
    #[error("the backup before upgrading the database failed, so nothing was changed: {0}")]
    UpgradeBackup(#[source] BackupError),
    /// The Plaid key file cannot be read, or its keys cannot be used.
    #[error(transparent)]
    KeyFile(#[from] KeyFileError),
}

/// A server whose listeners are bound and whose database is open, ready to serve.
///
/// Fields drop in order: the listeners and the socket file first, the database last, so its threads finish their queued jobs after the last request.
pub(crate) struct Server {
    http: TcpListener,
    owner: UnixListener,
    socket: SocketFile,
    address: SocketAddr,
    data_dir: PathBuf,
    backups: PathBuf,
    upgrade: Option<SafetyBackup>,
    /// The local stand-in for Plaid that every Plaid client calls, if the settings name one.
    plaid_stand_in: Option<StandIn>,
    /// The client of the stored Plaid keys, if any.
    bank: Arc<Bank>,
    /// The tasks that watch the open bank sign-ins.
    sign_ins: Arc<SignIns>,
    database: Arc<Database>,
}

impl Server {
    /// Binds the HTTP port on 127.0.0.1, then the owner socket, then opens the database.
    ///
    /// The port comes first: a second server for the same data folder stops there, before it touches the socket or the database. A Plaid key file that cannot be read stops the start. Temporary backup files left by an earlier run are removed. A database that needs an upgrade is backed up first, and a failed backup stops the start with the database unchanged. A database newer than this engine knows is left as it was, and the server serves only status and restore until a restore replaces it.
    pub(crate) async fn bind(settings: &Settings) -> Result<Self, ServerError> {
        let socket_path = settings.data_dir.join(OWNER_SOCKET);
        let length = socket_path.as_os_str().len();
        if length >= SOCKET_PATH_LIMIT {
            return Err(ServerError::SocketPathTooLong {
                path: socket_path,
                length,
            });
        }
        let http = TcpListener::bind((Ipv4Addr::LOCALHOST, settings.port))
            .await
            .map_err(|source| match source.kind() {
                std::io::ErrorKind::AddrInUse => ServerError::PortTaken {
                    port: settings.port,
                    settings: settings.data_dir.join("settings.json"),
                },
                _ => ServerError::Io {
                    what: "binding the HTTP port",
                    source,
                },
            })?;
        let address = http.local_addr().map_err(|source| ServerError::Io {
            what: "reading the bound address",
            source,
        })?;
        let (owner, socket) = bind_owner_socket(socket_path)?;
        let bank = Bank::new(match key_file::read(&settings.data_dir)? {
            Some(keys) => Some(
                PlaidClient::new(
                    keys.environment,
                    settings.plaid_stand_in,
                    keys.client_id,
                    keys.secret,
                )
                .map_err(|_| KeyFileError::Unreadable {
                    path: settings.data_dir.join(KEY_FILE),
                })?,
            ),
            None => None,
        });
        storage::remove_temporary(&settings.data_dir)?;
        // The backups folder may be on a disk that is not attached; the daily backup reports that.
        if let Err(error) = storage::remove_temporary(&settings.backups_dir) {
            tracing::warn!(reason = %error, "temporary backup files in the backups folder could not be removed");
        }
        let file = settings.data_dir.join(storage::DATABASE_FILE);
        let upgrade = match upgrade_from(&storage::inspect(&file)?) {
            Some(versions) => Some(
                storage::before_upgrade(
                    &file,
                    &settings.backups_dir,
                    &settings.data_dir,
                    versions,
                    jiff::Timestamp::now(),
                )
                .map_err(ServerError::UpgradeBackup)?,
            ),
            None => None,
        };
        let database = match storage::open(&file)? {
            Opened::Ready(database) => database,
            Opened::Newer(newer) => {
                // Only status and restore run until a backup this engine knows is restored (ADR-0017 decision 10).
                tracing::error!(reason = %newer, "the database is newer than this engine");
                Database::waiting_for_restore(&file, newer)
            }
        };
        let (bank, database) = (Arc::new(bank), Arc::new(database));
        let sign_ins = Arc::new(SignIns::new(
            Arc::clone(&database),
            Arc::clone(&bank),
            sign_in::EVERY,
        ));
        Ok(Self {
            http,
            owner,
            socket,
            address,
            data_dir: settings.data_dir.clone(),
            backups: settings.backups_dir.clone(),
            upgrade,
            plaid_stand_in: settings.plaid_stand_in,
            bank,
            sign_ins,
            database,
        })
    }

    /// Writes one log line when a bank is connected and no Plaid keys are stored, as after a restore on a new machine: no bank is read until they are.
    async fn warn_without_keys(&self) -> Result<(), OpError> {
        if self.bank.client().is_some() || self.database.newer().is_some() {
            return Ok(());
        }
        let count = self
            .database
            .read(|reader| reader.live_connection_count())
            .await
            .map_err(gone)??;
        if count > 0 {
            tracing::warn!(
                count,
                "no Plaid keys are stored, so no connected bank is read: store them with bagang bank keys"
            );
        }
        Ok(())
    }

    /// The address the HTTP listener is bound to. With port 0 in `settings.json`, the system chose the port (ADR-0016 decision 3).
    pub(crate) fn address(&self) -> SocketAddr {
        self.address
    }

    /// The owner socket's path.
    pub(crate) fn socket(&self) -> &Path {
        &self.socket.0
    }

    /// Serves both listeners, runs the scheduler, and watches the open bank sign-in until `stop` completes, then lets open requests finish for at most [`STOP_GRACE`], waits for the scheduler to finish the job it is running and for each sign-in task to finish its step, and returns.
    ///
    /// The limit keeps a deliberate stop from waiting on a client that never finishes its request. A change already handed to the database still runs to the end on the writer thread (ADR-0011 decision 4).
    pub(crate) async fn run(
        self,
        stop: impl Future<Output = ()> + Send + 'static,
    ) -> Result<(), ServerError> {
        let (stopping, stopped) = tokio::sync::watch::channel(());
        let wait = |mut stopped: tokio::sync::watch::Receiver<()>| async move {
            // The sender is dropped once `stop` completed: either result means stop.
            let _ = stopped.changed().await;
        };
        if let Err(error) = self.warn_without_keys().await {
            tracing::error!(reason = %error, "the bank connections could not be counted");
        }
        let http = axum::serve(
            self.http,
            agent::router(
                self.address,
                Arc::clone(&self.database),
                Arc::clone(&self.bank),
                TIME_LIMIT,
            ),
        )
        .with_graceful_shutdown(wait(stopped.clone()))
        .into_future();
        let scheduler = tokio::spawn(scheduler::run(
            Arc::clone(&self.database),
            self.backups.clone(),
            Arc::clone(&self.bank),
            scheduler::CHECK,
            wait(stopped.clone()),
        ));
        self.sign_ins.resume().await;
        let facts = owner::Facts {
            data_dir: self.data_dir.clone(),
            backups: self.backups.clone(),
            upgrade: self.upgrade.clone(),
            plaid_stand_in: self.plaid_stand_in,
            bank: Arc::clone(&self.bank),
            sign_ins: Arc::clone(&self.sign_ins),
        };
        let owner = axum::serve(self.owner, owner::router(Arc::clone(&self.database), facts))
            .with_graceful_shutdown(wait(stopped))
            .into_future();
        let serving = async { tokio::try_join!(http, owner) };
        tokio::pin!(serving);
        let ended = tokio::select! {
            result = &mut serving => Some(finished(result)),
            () = stop => None,
        };
        drop(stopping);
        let result = match ended {
            Some(result) => result,
            None => match tokio::time::timeout(STOP_GRACE, serving).await {
                Ok(result) => finished(result),
                Err(_) => {
                    tracing::warn!(
                        "open requests did not finish within the grace period after the stop"
                    );
                    Ok(())
                }
            },
        };
        // The scheduler finishes the job it is running, so the database's own connections close last and leave no write-ahead file behind.
        if let Err(error) = scheduler.await {
            tracing::error!(reason = %error, "the scheduler ended abnormally");
        }
        // A sign-in task finishes its step, so an exchanged connection is stored before the database closes.
        self.sign_ins.stop().await;
        result
    }
}

/// The schema versions of an upgrade that needs a backup first: a database that holds a schema and is behind. A new file, at version 0, holds nothing to back up.
fn upgrade_from(schema: &Schema) -> Option<(u32, u32)> {
    match *schema {
        Schema::Behind { found, known } if found > 0 => Some((found, known)),
        _ => None,
    }
}

/// How long the engine handles one agent request before it answers that the outcome is unknown (ADR-0025 decision 16).
const TIME_LIMIT: std::time::Duration = std::time::Duration::from_secs(30);

/// How long a deliberate stop waits for open requests to finish.
const STOP_GRACE: std::time::Duration = std::time::Duration::from_secs(5);

/// The result of both listeners once they stopped serving.
fn finished(result: std::io::Result<((), ())>) -> Result<(), ServerError> {
    result.map(|_| ()).map_err(|source| ServerError::Io {
        what: "serving",
        source,
    })
}

/// The owner socket's file. Dropping it removes the file, so a deliberate stop leaves none behind.
struct SocketFile(PathBuf);

impl Drop for SocketFile {
    fn drop(&mut self) {
        // The file may already be gone; nothing else can be done at a stop.
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Binds the owner socket at `path`, readable and writable by the owner's account only.
///
/// A socket file left by a server that ended without a deliberate stop is removed first. A socket that answers belongs to a running server, and is refused.
fn bind_owner_socket(path: PathBuf) -> Result<(UnixListener, SocketFile), ServerError> {
    let io = |what| move |source| ServerError::Io { what, source };
    if let Ok(metadata) = std::fs::symlink_metadata(&path)
        && metadata.file_type().is_socket()
    {
        if std::os::unix::net::UnixStream::connect(&path).is_ok() {
            return Err(ServerError::OwnerSocketInUse { path });
        }
        std::fs::remove_file(&path).map_err(io("removing a stale owner socket"))?;
    }
    let listener = UnixListener::bind(&path).map_err(io("binding the owner socket"))?;
    let socket = SocketFile(path);
    std::fs::set_permissions(&socket.0, std::fs::Permissions::from_mode(0o600))
        .map_err(io("setting the owner socket's mode"))?;
    Ok((listener, socket))
}

/// Refuses the request while the database is newer than this engine knows, with its stable code (ADR-0017 decision 10).
async fn refuse_while_newer(
    axum::extract::State(database): axum::extract::State<Arc<Database>>,
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    match database.newer() {
        Some(newer) => answer::<()>(Err(newer.into())),
        None => next.run(request).await,
    }
}

/// The HTTP status for each error code (ADR-0025 decision 7).
fn http_status(error: &OpError) -> StatusCode {
    match error {
        OpError::Internal(_) => StatusCode::INTERNAL_SERVER_ERROR,
        OpError::KeyNameTaken | OpError::CategoryNameTaken | OpError::AccountClosed => {
            StatusCode::CONFLICT
        }
        OpError::KeyNotFound
        | OpError::UnknownOperation
        | OpError::AccountNotFound
        | OpError::TransactionNotInQueue { .. }
        | OpError::TransactionNotFound { .. }
        | OpError::CategoryNotFound { .. }
        | OpError::ImportNotFound => StatusCode::NOT_FOUND,
        OpError::KeyMissing | OpError::KeyUnknown | OpError::KeyRemoved { .. } => {
            StatusCode::UNAUTHORIZED
        }
        OpError::HostRefused
        | OpError::OriginRefused
        | OpError::NotAllowed
        | OpError::PlaidOnly
        | OpError::TransferNeedsFullKey { .. } => StatusCode::FORBIDDEN,
        OpError::InvalidRequest | OpError::KeyNameInvalid | OpError::VersionMissing { .. } => {
            StatusCode::BAD_REQUEST
        }
        OpError::VersionMismatch { .. }
        | OpError::CategoryRequestWaiting { .. }
        | OpError::CategoryRequestNotWaiting { .. }
        | OpError::BackupNewer { .. }
        | OpError::BackupEnvironmentMismatch { .. }
        | OpError::RestoreLosesConnections { .. }
        | OpError::RemovalNotConfirmed { .. }
        | OpError::AccountConnected => StatusCode::CONFLICT,
        OpError::CategoryNameInvalid
        | OpError::BackupInvalid { .. }
        | OpError::AccountNameInvalid
        | OpError::FileUnreadable { .. }
        | OpError::FileNotRegular { .. }
        | OpError::FileTooLarge { .. }
        | OpError::FileRefused { .. }
        | OpError::CurrencyNotUsd
        | OpError::UnreadableRows { .. }
        | OpError::TooManyTransactions
        | OpError::RuleTextTooShort
        | OpError::RuleTextDoesNotMatch { .. }
        | OpError::MerchantCategoryConflict { .. }
        | OpError::PlaidKeysRefused { .. } => StatusCode::BAD_REQUEST,
        OpError::RuleExists { .. }
        | OpError::PlaidEnvironmentMismatch { .. }
        | OpError::PlaidKeysMissing
        | OpError::SignInWaiting { .. }
        | OpError::SignInNotWaiting { .. }
        | OpError::BankAlreadyConnected { .. }
        | OpError::PlaidTrialConnectionLimit => StatusCode::CONFLICT,
        OpError::SignInNotFound
        | OpError::ConnectionNotFound
        | OpError::CategoryRequestNotFound { .. } => StatusCode::NOT_FOUND,
        OpError::ConnectionRemoved
        | OpError::ConnectionReplaced
        | OpError::AccountOfAnotherBank
        | OpError::AccountReportedAlready
        | OpError::BankAccountChanged => StatusCode::CONFLICT,
        OpError::SignInAnswersInvalid => StatusCode::BAD_REQUEST,
        OpError::BatchNotFound { .. } => StatusCode::NOT_FOUND,
        OpError::BatchNotUndoable { .. } => StatusCode::FORBIDDEN,
        OpError::AlreadyUndone { .. } => StatusCode::CONFLICT,
        OpError::UndoWouldCountTwice { .. } => StatusCode::CONFLICT,
        OpError::DuplicateOfItself { .. } => StatusCode::BAD_REQUEST,
        OpError::KeptNotCounted { .. }
        | OpError::TransactionPending { .. }
        | OpError::AlreadyMarked { .. }
        | OpError::NotSeparable { .. }
        | OpError::SeparationWouldCountTwice { .. }
        | OpError::UndoKeptNotCounted { .. }
        | OpError::ExclusionWouldCountTwice { .. } => StatusCode::CONFLICT,
        OpError::RuleNotFound { .. } => StatusCode::NOT_FOUND,
        OpError::CategoryDiffers { .. }
        | OpError::CategoryKindsDiffer { .. }
        | OpError::CategoryKindUnchanged { .. }
        | OpError::CategoryChanged { .. }
        | OpError::CategoryMerged { .. }
        | OpError::OldNameTaken { .. }
        | OpError::CategoryHoldsMerge { .. } => StatusCode::CONFLICT,
        OpError::PlaidUnreachable => StatusCode::BAD_GATEWAY,
        OpError::RequestTooLarge => StatusCode::PAYLOAD_TOO_LARGE,
        OpError::TimedOut | OpError::BackupsUnreachable { .. } | OpError::DatabaseNewer { .. } => {
            StatusCode::SERVICE_UNAVAILABLE
        }
        OpError::DiskFull { .. } => StatusCode::INSUFFICIENT_STORAGE,
    }
}

/// A success: `"ok": true` and the result in `data` (ADR-0025 decision 7).
#[derive(serde::Serialize)]
struct Success<T> {
    ok: bool,
    data: T,
}

/// An error: `"ok": false` and the code, message, and hint.
#[derive(serde::Serialize)]
struct Failure {
    ok: bool,
    error: ErrorBody,
}

#[derive(serde::Serialize)]
struct ErrorBody {
    code: &'static str,
    message: String,
    hint: Cow<'static, str>,
}

/// The code of a refused request, kept on its response for the agent router's refusal log. An internal error is a failure, not a refusal, and carries none.
#[derive(Clone, Copy, Debug)]
struct Refused(&'static str);

/// Writes an operation's result as the response envelope. The source of an internal error and of a full disk is logged and never sent. A refusal's response carries [`Refused`].
fn answer<T: serde::Serialize>(result: Result<T, OpError>) -> Response {
    let mut refused = None;
    let (status, body) = match result {
        Ok(data) => (
            StatusCode::OK,
            serde_json::to_vec(&Success { ok: true, data }),
        ),
        Err(error) => {
            match &error {
                OpError::Internal(source) => tracing::error!(reason = %source, "internal error"),
                OpError::DiskFull { source, .. } => {
                    tracing::error!(reason = %scheduler::sources(source.as_ref()), "the disk is full");
                    refused = Some(Refused(error.code()));
                }
                _ => refused = Some(Refused(error.code())),
            }
            let body = Failure {
                ok: false,
                error: ErrorBody {
                    code: error.code(),
                    message: error.to_string(),
                    hint: error.hint(),
                },
            };
            (http_status(&error), serde_json::to_vec(&body))
        }
    };
    match body {
        Ok(body) => {
            let mut response = json(status, body);
            if let Some(refused) = refused {
                response.extensions_mut().insert(refused);
            }
            response
        }
        Err(source) => {
            tracing::error!(reason = %source, "an answer could not be written");
            json(
                StatusCode::INTERNAL_SERVER_ERROR,
                INTERNAL_ANSWER.as_bytes().to_vec(),
            )
        }
    }
}

/// Reads a request from the body. The message names no part of the body.
fn request<T: serde::de::DeserializeOwned>(body: &[u8]) -> Result<T, OpError> {
    serde_json::from_slice(body).map_err(|_| OpError::InvalidRequest)
}

/// Refuses a request whose `Bagang-Version` is missing or is not the server's version (ADR-0016 decision 13).
async fn same_version(request: Request, next: Next) -> Response {
    match request.headers().get(VERSION_HEADER) {
        None => answer::<()>(Err(OpError::VersionMissing { server: VERSION })),
        Some(tool) if tool.as_bytes() == VERSION.as_bytes() => next.run(request).await,
        Some(tool) => answer::<()>(Err(OpError::VersionMismatch {
            tool: String::from_utf8_lossy(tool.as_bytes()).into_owned(),
            server: VERSION,
        })),
    }
}

/// The answer when an answer cannot be written: the `internal` envelope, written by hand.
const INTERNAL_ANSWER: &str = r#"{"ok":false,"error":{"code":"internal","message":"internal error","hint":"try again; if it fails again, read the engine's log in the logs folder of the data folder"}}"#;

fn json(status: StatusCode, body: Vec<u8>) -> Response {
    (status, [(header::CONTENT_TYPE, "application/json")], body).into_response()
}

#[cfg(test)]
mod tests;
