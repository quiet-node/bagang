//! The owner router, mounted on the owner socket only (ADR-0010 decision 6). Its routes are `POST /owner/<command>`, and every request states the tool's version (ADR-0016 decision 13).

use super::{answer, request, same_version};
use crate::ops::{self, Caller, OpError};
use crate::storage::Database;
use axum::Router;
use axum::body::Bytes;
use axum::extract::State;
use axum::middleware;
use axum::response::Response;
use axum::routing::post;
use std::sync::Arc;

/// The owner router. The version check wraps every route and the fallback.
pub(super) fn router(database: Arc<Database>) -> Router {
    Router::new()
        .route("/owner/status", post(status))
        .route("/owner/create_key", post(create_key))
        .route("/owner/list_keys", post(list_keys))
        .route("/owner/remove_key", post(remove_key))
        .fallback(unknown)
        .layer(middleware::from_fn(same_version))
        .with_state(database)
}

async fn status(body: Bytes) -> Response {
    answer(request(&body).and_then(|request| ops::status(Caller::Owner, request)))
}

async fn unknown() -> Response {
    answer::<()>(Err(OpError::UnknownOperation))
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
