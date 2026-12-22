//! The Plaid client: the seven calls the engine makes to Plaid, and nothing more (ADR-0013 decisions 1, 2, and 12).
//!
//! The keys travel in the `PLAID-CLIENT-ID` and `PLAID-SECRET` headers, marked sensitive, and never in a body, an address, or an error. A response is read for the fields the engine uses only, so a field or value Plaid adds later never causes a failure. An error keeps Plaid's status and error code, never its message or any text of the response, so no error carries a key, a token, or bank text (ADR-0007 decision 6).

mod item;
mod link;
#[cfg(test)]
pub(crate) mod sandbox;
mod transactions;

#[cfg(test)]
pub(crate) use item::ConnectionState;
pub(crate) use link::{SessionKind, SessionResult};
pub(crate) use transactions::{Changes, History, List, Refused, Skipped, Transaction};
#[cfg(test)]
pub(crate) use transactions::{Refusal, Removed};

use crate::secret::Secret;
use reqwest::header::HeaderValue;
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::fmt;
use std::sync::{Arc, PoisonError};
use std::time::Duration;

/// The version of Plaid's API the client is written against. Pinning it keeps the shape of every response fixed.
const API_VERSION: &str = "2020-09-14";

/// How long one call may take from start to end.
const CALL_TIMEOUT: Duration = Duration::from_secs(60);

/// How long opening a connection to Plaid may take.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// The Plaid environment the keys belong to. One data folder holds one environment (ADR-0013 decision 12). It is written `sandbox` or `production`, as the key file and the database hold it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Environment {
    Sandbox,
    Production,
}

impl Environment {
    /// The environment's name, as the key file and the database hold it.
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Sandbox => "sandbox",
            Self::Production => "production",
        }
    }

    /// The environment of a stored name.
    pub(crate) fn parse(name: &str) -> Option<Self> {
        match name {
            "sandbox" => Some(Self::Sandbox),
            "production" => Some(Self::Production),
            _ => None,
        }
    }

    /// The environment a link token was made in, which its prefix names, such as `link-sandbox-`. `None` when the token has another shape.
    pub(crate) fn of_link_token(link_token: &Secret) -> Option<Self> {
        let (name, _) = link_token.expose().strip_prefix("link-")?.split_once('-')?;
        Self::parse(name)
    }

    /// The address of the environment's API.
    fn host(self) -> &'static str {
        match self {
            Self::Sandbox => "https://sandbox.plaid.com",
            Self::Production => "https://production.plaid.com",
        }
    }
}

/// Why a call to Plaid failed. No variant holds text from Plaid's response or from a request.
#[derive(Debug, thiserror::Error)]
pub(crate) enum PlaidError {
    /// The keys hold a character that an HTTP header cannot carry.
    #[error("the Plaid keys hold a character that a request cannot carry")]
    InvalidKeys,
    /// Plaid could not be reached, or the call did not finish in time. The source is kept for the log; it names the address called, which holds no secret.
    #[error("Plaid could not be reached")]
    Transport(#[source] reqwest::Error),
    /// Plaid answered with success, but not with the fields the engine needs.
    #[error("Plaid sent a response the engine could not read")]
    Unreadable,
    /// The connection needs the owner to sign in again: Plaid's `ITEM_LOGIN_REQUIRED`, or `ACCESS_NOT_GRANTED`. Plaid documents both as fixed by update mode (ADR-0013 decision 6).
    #[error("the bank connection needs the owner to sign in again")]
    LoginRequired,
    /// Plaid no longer knows the connection: Plaid's `ITEM_NOT_FOUND` (ADR-0013 decision 13).
    #[error("Plaid no longer knows the bank connection")]
    ConnectionGone,
    /// Plaid refused the call. `code` is Plaid's error code, when the response held one.
    #[error(
        "Plaid refused the call with HTTP status {status} and error code {}",
        code.as_ref().map_or("none", PlaidCode::as_str)
    )]
    Refused {
        status: u16,
        code: Option<PlaidCode>,
    },
}

/// One of Plaid's error codes, such as `INSTITUTION_DOWN`. Only text shaped like a code is kept: 1 to 64 capital letters, digits, and underscores.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PlaidCode(String);

impl PlaidCode {
    const MAX_LEN: usize = 64;

    pub(crate) fn parse(text: &str) -> Option<Self> {
        let shaped = !text.is_empty()
            && text.len() <= Self::MAX_LEN
            && text
                .bytes()
                .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b'_');
        shaped.then(|| Self(text.to_owned()))
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for PlaidCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// The error fields of a response that the engine reads.
#[derive(serde::Deserialize)]
struct WireError {
    error_code: Option<String>,
}

impl WireError {
    fn code(self) -> Option<PlaidCode> {
        self.error_code.as_deref().and_then(PlaidCode::parse)
    }
}

impl PlaidError {
    /// The error for a response that is not a success.
    fn from_response(status: reqwest::StatusCode, body: &[u8]) -> Self {
        let code = serde_json::from_slice::<WireError>(body)
            .ok()
            .and_then(WireError::code);
        match code.as_ref().map(PlaidCode::as_str) {
            Some("ITEM_LOGIN_REQUIRED" | "ACCESS_NOT_GRANTED") => Self::LoginRequired,
            Some("ITEM_NOT_FOUND") => Self::ConnectionGone,
            _ => Self::Refused {
                status: status.as_u16(),
                code,
            },
        }
    }
}

/// A client for one Plaid environment and one pair of keys. Its `Debug` prints the keys as `Sensitive`.
#[derive(Debug)]
pub(crate) struct PlaidClient {
    http: reqwest::Client,
    environment: Environment,
    base: String,
    client_id: HeaderValue,
    secret: HeaderValue,
    /// Keeps every answer for the live Sandbox test's recordings. Test builds only.
    #[cfg(test)]
    recorder: Option<Arc<sandbox::Recorder>>,
}

impl PlaidClient {
    /// A client that calls the environment the keys belong to. Building it makes no call.
    pub(crate) fn new(
        environment: Environment,
        client_id: Secret,
        secret: Secret,
    ) -> Result<Self, PlaidError> {
        Self::at(
            environment,
            environment.host().to_owned(),
            client_id,
            secret,
        )
    }

    /// The environment the client's keys belong to.
    pub(crate) fn environment(&self) -> Environment {
        self.environment
    }

    /// A client of `environment` that calls `base`. Tests point it at a local stand-in for Plaid.
    fn at(
        environment: Environment,
        base: String,
        client_id: Secret,
        secret: Secret,
    ) -> Result<Self, PlaidError> {
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(CALL_TIMEOUT)
            .connect_timeout(CONNECT_TIMEOUT)
            .build()
            .map_err(PlaidError::Transport)?;
        Ok(Self {
            http,
            environment,
            base,
            client_id: sensitive(&client_id)?,
            secret: sensitive(&secret)?,
            #[cfg(test)]
            recorder: None,
        })
    }

    /// Posts `request` to `path` and reads the fields of type `T` from the answer.
    async fn call<T: DeserializeOwned>(
        &self,
        path: &str,
        request: &impl Serialize,
    ) -> Result<T, PlaidError> {
        let body = self.post(path, request).await?;
        serde_json::from_slice(&body).map_err(|_| PlaidError::Unreadable)
    }

    /// Posts `request` to `path` and returns the body of a successful answer.
    async fn post(&self, path: &str, request: &impl Serialize) -> Result<Vec<u8>, PlaidError> {
        let response = self
            .http
            .post(format!("{}{path}", self.base))
            .header("PLAID-CLIENT-ID", self.client_id.clone())
            .header("PLAID-SECRET", self.secret.clone())
            .header("Plaid-Version", API_VERSION)
            .json(request)
            .send()
            .await
            .map_err(PlaidError::Transport)?;
        let status = response.status();
        let body = response.bytes().await.map_err(PlaidError::Transport)?;
        #[cfg(test)]
        self.tap(path, status, &body);
        if status.is_success() {
            Ok(body.to_vec())
        } else {
            Err(PlaidError::from_response(status, &body))
        }
    }
}

/// The client of the stored Plaid keys, which the server holds while it runs. It is empty until keys are stored, and replaced when the owner replaces them, so the bank poll and every owner command use the keys stored last (ADR-0007 decisions 1 and 3).
#[derive(Debug, Default)]
pub(crate) struct Bank {
    client: std::sync::RwLock<Option<Arc<PlaidClient>>>,
    /// Held while keys are checked and stored, and while a connect is started, so none of them interleave.
    replacing: tokio::sync::Mutex<()>,
}

impl Bank {
    /// A holder of `client`, or an empty one.
    pub(crate) fn new(client: Option<PlaidClient>) -> Self {
        Self {
            client: std::sync::RwLock::new(client.map(Arc::new)),
            replacing: tokio::sync::Mutex::new(()),
        }
    }

    /// The client of the keys stored last, if any.
    pub(crate) fn client(&self) -> Option<Arc<PlaidClient>> {
        self.client
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Holds `client` in place of the one held.
    pub(crate) fn replace(&self, client: PlaidClient) {
        *self.client.write().unwrap_or_else(PoisonError::into_inner) = Some(Arc::new(client));
    }

    /// Waits until no keys are being replaced and no connect is being started, and holds the turn until the guard is dropped. A connect started between the check and the storing of keys of another environment would leave the engine with keys that cannot ask about it.
    pub(crate) async fn turn(&self) -> tokio::sync::MutexGuard<'_, ()> {
        self.replacing.lock().await
    }
}

/// A header value for a key, marked sensitive so that no `Debug` of the request prints it.
fn sensitive(key: &Secret) -> Result<HeaderValue, PlaidError> {
    let mut value = HeaderValue::from_str(key.expose()).map_err(|_| PlaidError::InvalidKeys)?;
    value.set_sensitive(true);
    Ok(value)
}

/// Reads a secret from a JSON string, so a token in a response never sits in a plain `String`.
fn read_secret<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Secret, D::Error> {
    <String as serde::Deserialize>::deserialize(deserializer).map(Secret::new)
}

/// Reads a secret that may be null.
fn read_optional_secret<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Secret>, D::Error> {
    <Option<String> as serde::Deserialize>::deserialize(deserializer)
        .map(|text| text.map(Secret::new))
}

/// The body of a call that names a connection by its access token only.
#[derive(Serialize)]
struct ForConnection<'a> {
    access_token: &'a str,
}

#[cfg(test)]
pub(crate) mod tests;
