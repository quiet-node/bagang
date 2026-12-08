//! The owner router, mounted on the owner socket only (ADR-0010 decision 6). Its routes are `POST /owner/<command>`, and every request states the tool's version (ADR-0016 decision 13).

use super::{VERSION_HEADER, answer};
use crate::ops::{self, Caller, OpError, VERSION};
use axum::Router;
use axum::body::Bytes;
use axum::extract::Request;
use axum::middleware::{self, Next};
use axum::response::Response;
use axum::routing::post;

/// The owner router. The version check wraps every route and the fallback.
pub(super) fn router() -> Router {
    Router::new()
        .route("/owner/status", post(status))
        .fallback(unknown)
        .layer(middleware::from_fn(same_version))
}

async fn status(body: Bytes) -> Response {
    answer(request(&body).and_then(|request| ops::status(Caller::Owner, request)))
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
