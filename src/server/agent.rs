//! The agent router, served on the HTTP listener only. It offers no owner command (ADR-0010 decision 6).
//!
//! One layer wraps every route and the fallback, ahead of any key check: it refuses a request that carries an `Origin` header, which a web page's request does, and a request whose Host does not name the address the server is bound to (ADR-0010 decision 4, readiness finding SEC-8).
//!
//! Inside it, every request, the fallback's included, carries a key that is checked before anything else runs (ADR-0005 decision 1). Outside both, every refused request is written to the log with the agent's key name, when known, and the reason, and never the key (ADR-0003 decisions 6 and 7).

use super::{Refused, answer, refuse_while_newer};
use crate::ops::{self, Caller, OpError};
use crate::secret::Secret;
use crate::storage::Database;
use axum::Router;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, Uri, header};
use axum::middleware::{self, Next};
use axum::response::Response;
use std::net::SocketAddr;
use std::sync::Arc;

/// The agent router for a server bound to `address`. Agent operations arrive with #13; until then every path is unknown.
pub(super) fn router(address: SocketAddr, database: Arc<Database>) -> Router {
    let host: Arc<str> = address.to_string().into();
    Router::new()
        .fallback(unknown)
        .layer(middleware::from_fn_with_state(
            Arc::clone(&database),
            authenticate,
        ))
        .layer(middleware::from_fn_with_state(database, refuse_while_newer))
        .layer(middleware::from_fn_with_state(host, guard))
        .layer(middleware::from_fn(log_refusal))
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

/// The name of the key a request carried, kept on its response for the refusal log.
#[derive(Clone, Debug)]
struct KeyName(String);

/// Checks the request's key and hands the request on with its [`Caller`], or refuses it.
async fn authenticate(
    State(database): State<Arc<Database>>,
    mut request: Request,
    next: Next,
) -> Response {
    let (name, mut response) = match ops::authenticate(&database, bearer(request.headers())).await {
        Ok(agent) => {
            let name = agent.name.clone();
            request.extensions_mut().insert(Caller::Agent(agent));
            (Some(name), next.run(request).await)
        }
        Err(error) => {
            let name = match &error {
                OpError::KeyRemoved { name } => Some(name.clone()),
                _ => None,
            };
            (name, answer::<()>(Err(error)))
        }
    };
    if let Some(name) = name {
        response.extensions_mut().insert(KeyName(name));
    }
    response
}

/// The key in `Authorization: Bearer <key>` (ADR-0016 decision 7). No header is no key. Any other form, or a second header, gives an empty key, which matches no key.
fn bearer(headers: &HeaderMap) -> Option<Secret> {
    let mut values = headers.get_all(header::AUTHORIZATION).iter();
    let first = values.next()?;
    let key = match (first.to_str(), values.next()) {
        (Ok(value), None) => value
            .split_once(' ')
            .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("bearer"))
            .map_or("", |(_, key)| key),
        _ => "",
    };
    Some(Secret::new(key.to_owned()))
}

/// Writes a line to the log for every refused request: the key's name when the request carried a known key, and the error's code as the reason. Nothing else from the request is written.
async fn log_refusal(request: Request, next: Next) -> Response {
    let response = next.run(request).await;
    if let Some(Refused(reason)) = response.extensions().get::<Refused>() {
        match response.extensions().get::<KeyName>() {
            Some(KeyName(agent)) => tracing::warn!(agent = %agent, reason, "refused"),
            None => tracing::warn!(reason, "refused"),
        }
    }
    response
}
