//! The agent router, served on the HTTP listener only. It offers no owner command (ADR-0010 decision 6).
//!
//! One layer wraps every route and the fallback, ahead of any key check: it refuses a request that carries an `Origin` header, which a web page's request does, and a request whose Host does not name the address the server is bound to (ADR-0010 decision 4, readiness finding SEC-8).

use super::answer;
use crate::ops::OpError;
use axum::Router;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, Uri, header};
use axum::middleware::{self, Next};
use axum::response::Response;
use std::net::SocketAddr;
use std::sync::Arc;

/// The agent router for a server bound to `address`. Agent operations arrive with #13; until then every path is unknown.
pub(super) fn router(address: SocketAddr) -> Router {
    let host: Arc<str> = address.to_string().into();
    Router::new()
        .fallback(unknown)
        .layer(middleware::from_fn_with_state(host, guard))
}

async fn unknown() -> Response {
    answer::<()>(Err(OpError::UnknownOperation))
}

/// Refuses the request unless [`check`] passes.
async fn guard(State(host): State<Arc<str>>, request: Request, next: Next) -> Response {
    match check(request.headers(), request.uri(), &host) {
        Ok(()) => next.run(request).await,
        Err(error) => answer::<()>(Err(error)),
    }
}

/// Passes a request with no `Origin` header and exactly one Host, equal to `host`, the bound address such as `127.0.0.1:12507`. An absolute address in the request line must name `host` too.
fn check(headers: &HeaderMap, uri: &Uri, host: &str) -> Result<(), OpError> {
    if headers.contains_key(header::ORIGIN) {
        return Err(OpError::OriginRefused);
    }
    let mut hosts = headers.get_all(header::HOST).iter();
    match (hosts.next(), hosts.next()) {
        (Some(value), None) if value.as_bytes() == host.as_bytes() => {}
        _ => return Err(OpError::HostRefused),
    }
    match uri.authority() {
        Some(authority) if authority.as_str() != host => Err(OpError::HostRefused),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests;
