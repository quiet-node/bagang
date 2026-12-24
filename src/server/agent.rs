//! The agent router, served on the HTTP listener only. It offers no owner command (ADR-0010 decision 6).
//!
//! One layer wraps every route and the fallback, ahead of any key check: it refuses a request that carries an `Origin` header, which a web page's request does, and a request whose Host does not name the address the server is bound to (ADR-0010 decision 4, readiness finding SEC-8).
//!
//! Inside it, every request, the fallback's included, carries a key that is checked before anything else runs (ADR-0005 decision 1). Outside both, every refused request is written to the log with the agent's key name, when known, and the reason, and never the key (ADR-0003 decisions 6 and 7).
//!
//! The operations are `POST /op/<operation>` (ADR-0016 decision 13), and the MCP path is `/mcp` (module `mcp`). After the key check, each states the tool's version, its body is at most 1 MiB, and the engine handles it for at most the time limit (ADR-0025 decisions 12 and 16).

mod mcp;

use super::{Refused, answer, refuse_while_newer, request, same_version};
use crate::ops::{self, Caller, OpError};
use crate::plaid::Bank;
use crate::secret::Secret;
use crate::storage::Database;
use axum::extract::rejection::{BytesRejection, FailedToBufferBody};
use axum::extract::{DefaultBodyLimit, Extension, Request, State};
use axum::http::{HeaderMap, Uri, header};
use axum::middleware::{self, Next};
use axum::response::Response;
use axum::routing::post;
use axum::{Router, body::Bytes};
use std::future::Future;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

/// The largest request body (ADR-0025 decision 12).
const REQUEST_LIMIT: usize = 1024 * 1024;

/// What an operation's handler needs: the database, the client of the stored Plaid keys, if any, and how long the engine handles one request.
#[derive(Clone)]
struct Engine {
    database: Arc<Database>,
    bank: Arc<Bank>,
    limit: Duration,
}

/// The agent router for a server bound to `address`, handling each operation for at most `limit`.
pub(super) fn router(
    address: SocketAddr,
    database: Arc<Database>,
    bank: Arc<Bank>,
    limit: Duration,
) -> Router {
    let host: Arc<str> = address.to_string().into();
    let engine = Engine {
        database: Arc::clone(&database),
        bank: Arc::clone(&bank),
        limit,
    };
    Router::new()
        .route(
            "/op/edit_categories",
            post(edit_categories).fallback(unknown),
        )
        .route("/op/history", post(history).fallback(unknown))
        .route(
            "/op/categories_and_rules",
            post(categories_and_rules).fallback(unknown),
        )
        .route(
            "/op/find_transactions",
            post(find_transactions).fallback(unknown),
        )
        .route("/op/overview", post(overview).fallback(unknown))
        .route(
            "/op/accounts_and_sync_status",
            post(accounts_and_sync_status).fallback(unknown),
        )
        .route("/op/work_queue", post(work_queue).fallback(unknown))
        .route("/op/classify", post(classify).fallback(unknown))
        .route("/op/undo", post(undo).fallback(unknown))
        .route("/op/correct", post(correct).fallback(unknown))
        .route_layer(middleware::from_fn(same_version))
        .layer(DefaultBodyLimit::max(REQUEST_LIMIT))
        .with_state(engine)
        .merge(mcp::router(Arc::clone(&database), bank, limit))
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

async fn edit_categories(
    State(engine): State<Engine>,
    Extension(caller): Extension<Caller>,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    let now = jiff::Timestamp::now();
    run(engine, body, move |database, request| async move {
        ops::edit_categories(&database, caller, request, now).await
    })
    .await
}

async fn history(
    State(engine): State<Engine>,
    Extension(caller): Extension<Caller>,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    run(engine, body, move |database, request| async move {
        ops::history(&database, caller, request).await
    })
    .await
}

async fn categories_and_rules(
    State(engine): State<Engine>,
    Extension(caller): Extension<Caller>,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    run(engine, body, move |database, request| async move {
        ops::categories_and_rules(&database, caller, request, jiff::Timestamp::now()).await
    })
    .await
}

async fn find_transactions(
    State(engine): State<Engine>,
    Extension(caller): Extension<Caller>,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    run(engine, body, move |database, request| async move {
        ops::find_transactions(&database, caller, request).await
    })
    .await
}

async fn overview(
    State(engine): State<Engine>,
    Extension(caller): Extension<Caller>,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    let keys_stored = engine.bank.client().is_some();
    run(engine, body, move |database, request| async move {
        ops::overview(
            &database,
            caller,
            request,
            keys_stored,
            jiff::Timestamp::now(),
        )
        .await
    })
    .await
}

async fn accounts_and_sync_status(
    State(engine): State<Engine>,
    Extension(caller): Extension<Caller>,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    let keys_stored = engine.bank.client().is_some();
    run(engine, body, move |database, request| async move {
        ops::accounts_and_sync_status(
            &database,
            caller,
            request,
            keys_stored,
            jiff::Timestamp::now(),
        )
        .await
    })
    .await
}

async fn work_queue(
    State(engine): State<Engine>,
    Extension(caller): Extension<Caller>,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    run(engine, body, move |database, request| async move {
        ops::work_queue(&database, caller, request).await
    })
    .await
}

async fn classify(
    State(engine): State<Engine>,
    Extension(caller): Extension<Caller>,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    let now = jiff::Timestamp::now();
    run(engine, body, move |database, request| async move {
        ops::classify(&database, caller, request, now).await
    })
    .await
}

async fn undo(
    State(engine): State<Engine>,
    Extension(caller): Extension<Caller>,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    let now = jiff::Timestamp::now();
    run(engine, body, move |database, request| async move {
        ops::undo(&database, caller, request, now).await
    })
    .await
}

async fn correct(
    State(engine): State<Engine>,
    Extension(caller): Extension<Caller>,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    let now = jiff::Timestamp::now();
    run(engine, body, move |database, request| async move {
        ops::correct(&database, caller, request, now).await
    })
    .await
}

/// Reads the operation's request from `body`, runs `op` within the time limit, and writes its answer.
async fn run<R, T, F>(
    engine: Engine,
    body: Result<Bytes, BytesRejection>,
    op: impl FnOnce(Arc<Database>, R) -> F,
) -> Response
where
    R: serde::de::DeserializeOwned,
    T: serde::Serialize + Send + 'static,
    F: Future<Output = Result<T, OpError>> + Send + 'static,
{
    let result = match body {
        Ok(body) => match request(&body) {
            Ok(request) => within(engine.limit, op(engine.database, request)).await,
            Err(error) => Err(error),
        },
        Err(BytesRejection::FailedToBufferBody(FailedToBufferBody::LengthLimitError(_))) => {
            Err(OpError::RequestTooLarge)
        }
        Err(_) => Err(OpError::InvalidRequest),
    };
    answer(result)
}

/// Runs `op` on its own task and waits for it at most `limit`. A request whose limit passes is answered with [`OpError::TimedOut`], and its task runs on to completion (ADR-0025 decision 16).
async fn within<T: Send + 'static>(
    limit: Duration,
    op: impl Future<Output = Result<T, OpError>> + Send + 'static,
) -> Result<T, OpError> {
    match tokio::time::timeout(limit, tokio::spawn(op)).await {
        Ok(Ok(result)) => result,
        Ok(Err(error)) => Err(OpError::Internal(Box::new(error))),
        Err(_) => Err(OpError::TimedOut),
    }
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
