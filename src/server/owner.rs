//! The owner router, mounted on the owner socket only (ADR-0010 decision 6). Its routes are `POST /owner/<command>`, and every request states the tool's version (ADR-0016 decision 13).

use super::{VERSION_HEADER, answer, refuse_while_newer};
use crate::ops::{self, Caller, OpError, VERSION};
use crate::storage::{Database, SafetyBackup};
use axum::body::Bytes;
use axum::extract::{Request, State};
use axum::middleware::{self, Next};
use axum::response::Response;
use axum::routing::post;
use axum::{Extension, Router};
use std::path::PathBuf;
use std::sync::Arc;

/// What the owner commands read besides the database: the backups folder, and the backup this server made before it upgraded the database.
#[derive(Clone, Debug)]
pub(super) struct Facts {
    pub(super) backups: PathBuf,
    pub(super) upgrade: Option<SafetyBackup>,
}

/// The owner router. The version check wraps every route and the fallback.
pub(super) fn router(database: Arc<Database>, facts: Facts) -> Router {
    Router::new()
        .route("/owner/create_key", post(create_key))
        .route("/owner/list_keys", post(list_keys))
        .route("/owner/remove_key", post(remove_key))
        .route("/owner/backup", post(backup))
        // Every command above is refused while the database is newer than this engine; the two below still run (ADR-0017 decision 10).
        .route_layer(middleware::from_fn_with_state(
            Arc::clone(&database),
            refuse_while_newer,
        ))
        .route("/owner/status", post(status))
        .route("/owner/restore", post(restore))
        .fallback(unknown)
        .layer(middleware::from_fn(same_version))
        .layer(Extension(Arc::new(facts)))
        .with_state(database)
}

async fn status(
    State(database): State<Arc<Database>>,
    Extension(facts): Extension<Arc<Facts>>,
    body: Bytes,
) -> Response {
    let result = match request(&body) {
        Ok(request) => ops::status(&database, Caller::Owner, request, facts.upgrade.as_ref()).await,
        Err(error) => Err(error),
    };
    answer(result)
}

async fn backup(
    State(database): State<Arc<Database>>,
    Extension(facts): Extension<Arc<Facts>>,
    body: Bytes,
) -> Response {
    let result = match request(&body) {
        Ok(request) => {
            ops::backup(
                &database,
                Caller::Owner,
                request,
                &facts.backups,
                jiff::Timestamp::now(),
            )
            .await
        }
        Err(error) => Err(error),
    };
    answer(result)
}

async fn unknown() -> Response {
    answer::<()>(Err(OpError::UnknownOperation))
}

/// Reads a command's request from the body. The message names no part of the body.
fn request<T: serde::de::DeserializeOwned>(body: &[u8]) -> Result<T, OpError> {
    serde_json::from_slice(body).map_err(|_| OpError::InvalidRequest)
}

/// Refuses a request whose `Bagang-Version` is missing or is not the server's version.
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

async fn create_key(State(database): State<Arc<Database>>, body: Bytes) -> Response {
    let result = match request(&body) {
        Ok(request) => {
            ops::create_key(&database, Caller::Owner, request, jiff::Timestamp::now()).await
        }
        Err(error) => Err(error),
    };
    answer(result)
}

async fn list_keys(State(database): State<Arc<Database>>, body: Bytes) -> Response {
    let result = match request(&body) {
        Ok(request) => ops::list_keys(&database, Caller::Owner, request).await,
        Err(error) => Err(error),
    };
    answer(result)
}

async fn remove_key(State(database): State<Arc<Database>>, body: Bytes) -> Response {
    let result = match request(&body) {
        Ok(request) => {
            ops::remove_key(&database, Caller::Owner, request, jiff::Timestamp::now()).await
        }
        Err(error) => Err(error),
    };
    answer(result)
}

async fn restore(
    State(database): State<Arc<Database>>,
    Extension(facts): Extension<Arc<Facts>>,
    body: Bytes,
) -> Response {
    let result = match request(&body) {
        Ok(request) => {
            ops::restore(
                &database,
                Caller::Owner,
                request,
                &facts.backups,
                jiff::Timestamp::now(),
            )
            .await
        }
        Err(error) => Err(error),
    };
    answer(result)
}
