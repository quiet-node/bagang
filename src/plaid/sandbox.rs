//! Test-only helpers for the live Sandbox round trip of `crate::sign_in::live` (ADR-0013 decision 4): the calls only the Sandbox needs, a recorder of Plaid's answers, the scrubber that makes a recording safe to commit, the check of the keys, and the one kind of line a leg prints.
//!
//! A leg prints only `LEG <name> ok` or `LEG <name> fail <CODE>`, and a code is shaped as a Plaid error code, so a failure never prints a token, a key, an identifier, or bank text (ADR-0007 decision 6). A recording is written only once every token, key, identifier, and hosted-link address in it is replaced by a placeholder, and none of them, and no Sandbox or Production token shape, is left.

use super::{ForConnection, PlaidClient, PlaidCode, PlaidError, read_secret};
use crate::key_file::{self, PlaidKeys};
use crate::ops::OpError;
use crate::plaid::Environment;
use crate::secret::Secret;
use serde::Serialize;
use serde_json::Value;
use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

/// The one institution Plaid's Sandbox documents for test sign-ins: First Platypus Bank, which needs no OAuth.
const INSTITUTION: &str = "ins_109508";

/// The Sandbox user whose transactions change on each refresh: some pending transactions post, and new pending ones appear.
const DYNAMIC_USER: &str = "user_transactions_dynamic";

/// The dynamic user signs in with any password that is not blank.
const DYNAMIC_PASSWORD: &str = "pass_good";

/// The days of history the connection asks for, as every connect session does (ADR-0013 decision 5).
const HISTORY_DAYS: u32 = 730;

/// Each field whose text is a token or an identifier, and the kind its placeholder is named for. A transaction's identifier and the pending identifier of its posted copy share a kind, so the link between them survives.
const FIELDS: [(&str, &str); 11] = [
    ("access_token", "access-token"),
    ("public_token", "public-token"),
    ("link_token", "link-token"),
    ("item_id", "item"),
    ("account_id", "account"),
    ("persistent_account_id", "persistent-account"),
    ("transaction_id", "transaction"),
    ("pending_transaction_id", "transaction"),
    ("request_id", "request"),
    ("link_session_id", "link-session"),
    ("next_cursor", "cursor"),
];

/// The field that holds a hosted-link address.
const ADDRESS_FIELD: &str = "hosted_link_url";

/// The kind of a hosted-link address, or of any text that holds the host of one.
const ADDRESS: &str = "address";

/// The kind of a Plaid key the scrubber is given.
const KEY: &str = "key";

/// The token shapes no recording may hold: `(access|public|link)-(sandbox|production)-`.
const TOKEN_SHAPES: [&str; 6] = [
    "access-sandbox-",
    "access-production-",
    "public-sandbox-",
    "public-production-",
    "link-sandbox-",
    "link-production-",
];

/// Why a recording was not written. No variant holds text of an answer.
#[derive(Debug, thiserror::Error)]
pub(crate) enum RecordError {
    #[error("a recorded answer is not JSON, so it cannot be scrubbed; nothing was written")]
    NotJson,
    #[error(
        "a scrubbed answer still holds a token, a key, an identifier, or a hosted-link address; nothing was written"
    )]
    Remains,
    #[error("{} cannot be written", path.display())]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

/// Plaid's answers, in the order they came, kept for the owner's local run. Its `Debug` prints how many it holds, never their text.
#[derive(Default)]
pub(crate) struct Recorder {
    answers: Mutex<Vec<Answer>>,
}

/// One answer: the path called, the status, and the body as received.
struct Answer {
    path: String,
    status: u16,
    body: Vec<u8>,
}

impl fmt::Debug for Recorder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let held = self
            .answers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .len();
        f.debug_struct("Recorder").field("answers", &held).finish()
    }
}

impl Recorder {
    fn keep(&self, path: &str, status: u16, body: &[u8]) {
        self.answers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(Answer {
                path: path.to_owned(),
                status,
                body: body.to_vec(),
            });
    }

    /// Writes every answer kept, scrubbed, one file each in `dir`, named for its order, its path, and its status, and returns how many. Nothing is written unless every answer scrubs clean, and a file already there is never replaced.
    pub(crate) fn write(&self, dir: &Path, keys: &[&Secret]) -> Result<usize, RecordError> {
        let answers = self.answers.lock().unwrap_or_else(PoisonError::into_inner);
        let bodies = answers
            .iter()
            .map(|answer| serde_json::from_slice(&answer.body).map_err(|_| RecordError::NotJson))
            .collect::<Result<Vec<Value>, _>>()?;
        let texts = scrub(&bodies, keys)?;
        let io = |path: &Path| {
            let path = path.to_path_buf();
            move |source| RecordError::Io { path, source }
        };
        fs::create_dir_all(dir).map_err(io(dir))?;
        for (index, (answer, text)) in answers.iter().zip(&texts).enumerate() {
            let name = format!(
                "{:02}_{}_{}.json",
                index + 1,
                answer.path.trim_start_matches('/').replace('/', "_"),
                answer.status
            );
            let path = dir.join(name);
            fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)
                .and_then(|mut file| file.write_all(text.as_bytes()))
                .map_err(io(&path))?;
        }
        Ok(texts.len())
    }
}

/// Scrubs `bodies` together, so one original keeps one placeholder in all of them, and returns each as pretty JSON ending in a new line. `keys` are the Plaid keys, which no answer should hold. Refuses when any original, any key, the host of any hosted-link address, or any token shape is left in any of them.
pub(crate) fn scrub(bodies: &[Value], keys: &[&Secret]) -> Result<Vec<String>, RecordError> {
    let mut learned = Learned::default();
    for key in keys {
        learned.learn(KEY, key.expose());
    }
    for body in bodies {
        learned.fields(body);
    }
    for body in bodies {
        learned.addresses(body);
    }
    let scrubber = learned.scrubber();
    bodies.iter().map(|body| scrubber.scrub(body)).collect()
}

/// The originals found so far, each with its placeholder.
#[derive(Default)]
struct Learned {
    placeholders: BTreeMap<String, String>,
    /// How many placeholders of each kind are given.
    given: BTreeMap<&'static str, usize>,
    /// The hosts of the hosted-link addresses found.
    hosts: Vec<String>,
}

impl Learned {
    /// Gives `original` the next placeholder of `kind`, unless it has one. An empty text stays as it is.
    fn learn(&mut self, kind: &'static str, original: &str) {
        if original.is_empty() || self.placeholders.contains_key(original) {
            return;
        }
        let count = self.given.entry(kind).or_default();
        *count += 1;
        let placeholder = if kind == ADDRESS {
            format!("https://hosted.plaid.example/link/placeholder-{count}")
        } else {
            format!("{kind}-placeholder-{count}")
        };
        self.placeholders.insert(original.to_owned(), placeholder);
    }

    /// Learns the text of every field of `FIELDS` and every hosted-link address in `value`, with the address's host.
    fn fields(&mut self, value: &Value) {
        match value {
            Value::Object(map) => {
                for (name, field) in map {
                    if let Value::String(text) = field {
                        if name == ADDRESS_FIELD {
                            self.learn(ADDRESS, text);
                            self.host(text);
                        } else if let Some((_, kind)) =
                            FIELDS.iter().find(|(known, _)| known == name)
                        {
                            self.learn(kind, text);
                        }
                    }
                    self.fields(field);
                }
            }
            Value::Array(items) => items.iter().for_each(|item| self.fields(item)),
            _ => {}
        }
    }

    fn host(&mut self, address: &str) {
        let host = reqwest::Url::parse(address)
            .ok()
            .and_then(|url| url.host_str().map(str::to_owned));
        if let Some(host) = host
            && !self.hosts.contains(&host)
        {
            self.hosts.push(host);
        }
    }

    /// Learns, as a hosted-link address, every text in `value` that holds the host of one, so it is replaced whole.
    fn addresses(&mut self, value: &Value) {
        match value {
            Value::String(text) if self.hosts.iter().any(|host| text.contains(host.as_str())) => {
                self.learn(ADDRESS, text);
            }
            Value::Object(map) => map.values().for_each(|field| self.addresses(field)),
            Value::Array(items) => items.iter().for_each(|item| self.addresses(item)),
            _ => {}
        }
    }

    fn scrubber(self) -> Scrubber {
        let mut originals: Vec<(String, String)> = self.placeholders.into_iter().collect();
        originals.sort_by_key(|(original, _)| Reverse(original.len()));
        Scrubber {
            originals,
            hosts: self.hosts,
        }
    }
}

/// Replaces originals with their placeholders, the longest first, and checks that none is left.
struct Scrubber {
    originals: Vec<(String, String)>,
    hosts: Vec<String>,
}

impl Scrubber {
    fn scrub(&self, body: &Value) -> Result<String, RecordError> {
        let mut body = body.clone();
        self.replace(&mut body);
        let mut text = serde_json::to_string_pretty(&body).map_err(|_| RecordError::NotJson)?;
        text.push('\n');
        let left = self
            .originals
            .iter()
            .map(|(original, _)| original.as_str())
            .chain(self.hosts.iter().map(String::as_str))
            .chain(TOKEN_SHAPES)
            .any(|original| text.contains(original));
        if left {
            Err(RecordError::Remains)
        } else {
            Ok(text)
        }
    }

    /// Replaces each original in every text of `value`. A field's name is never changed, so an original there is left and refused.
    fn replace(&self, value: &mut Value) {
        match value {
            Value::String(text) => *text = self.replaced(text),
            Value::Object(map) => map.values_mut().for_each(|field| self.replace(field)),
            Value::Array(items) => items.iter_mut().for_each(|item| self.replace(item)),
            _ => {}
        }
    }

    /// `text` with each original replaced, read from left to right, so a placeholder already written is never read again.
    fn replaced(&self, text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        let mut rest = text;
        'scan: while !rest.is_empty() {
            for (original, placeholder) in &self.originals {
                if let Some(after) = rest.strip_prefix(original.as_str()) {
                    out.push_str(placeholder);
                    rest = after;
                    continue 'scan;
                }
            }
            let mut chars = rest.chars();
            out.extend(chars.next());
            rest = chars.as_str();
        }
        out
    }
}

#[derive(Serialize)]
struct PublicTokenRequest {
    institution_id: &'static str,
    initial_products: [&'static str; 1],
    options: PublicTokenOptions,
}

#[derive(Serialize)]
struct PublicTokenOptions {
    override_username: &'static str,
    override_password: &'static str,
    transactions: TransactionsOptions,
}

#[derive(Serialize)]
struct TransactionsOptions {
    days_requested: u32,
}

#[derive(serde::Deserialize)]
struct PublicTokenResponse {
    #[serde(deserialize_with = "read_secret")]
    public_token: Secret,
}

#[derive(serde::Deserialize)]
struct ResetLoginResponse {
    reset_login: bool,
}

impl PlaidClient {
    /// This client, keeping every answer it receives in `recorder`.
    pub(crate) fn recording(mut self, recorder: Arc<Recorder>) -> Self {
        self.recorder = Some(recorder);
        self
    }

    /// Keeps the answer to a call of `path` before its status is judged, so an answer that is not a success is kept too.
    pub(super) fn tap(&self, path: &str, status: reqwest::StatusCode, body: &[u8]) {
        if let Some(recorder) = &self.recorder {
            recorder.keep(path, status.as_u16(), body);
        }
    }

    /// Makes a Sandbox connection of the dynamic user at First Platypus Bank, with no sign-in page, and returns its public token, as a finished connect session gives one.
    pub(crate) async fn sandbox_public_token(&self) -> Result<Secret, PlaidError> {
        let request = PublicTokenRequest {
            institution_id: INSTITUTION,
            initial_products: ["transactions"],
            options: PublicTokenOptions {
                override_username: DYNAMIC_USER,
                override_password: DYNAMIC_PASSWORD,
                transactions: TransactionsOptions {
                    days_requested: HISTORY_DAYS,
                },
            },
        };
        let response: PublicTokenResponse =
            self.call("/sandbox/public_token/create", &request).await?;
        Ok(response.public_token)
    }

    /// Makes the Sandbox ask the owner to sign in again on the connection, as a bank does once a password changes.
    pub(crate) async fn sandbox_reset_login(
        &self,
        access_token: &Secret,
    ) -> Result<(), PlaidError> {
        let request = ForConnection {
            access_token: access_token.expose(),
        };
        let response: ResetLoginResponse = self.call("/sandbox/item/reset_login", &request).await?;
        if response.reset_login {
            Ok(())
        } else {
            Err(PlaidError::Unreadable)
        }
    }

    /// Asks Plaid to fetch the connection's transactions from the bank now. For the dynamic user, some pending transactions post and new pending ones appear.
    pub(crate) async fn refresh_transactions(
        &self,
        access_token: &Secret,
    ) -> Result<(), PlaidError> {
        let request = ForConnection {
            access_token: access_token.expose(),
        };
        self.post("/transactions/refresh", &request).await.map(drop)
    }
}

/// Why a leg failed, as a code of 1 to 64 capital letters, digits, and underscores: the only text a failed leg prints.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Fail(PlaidCode);

impl Fail {
    /// The failure of `code`, or `UNSHAPED` when the text is not shaped as a code, so no other text is ever printed.
    pub(crate) fn new(code: &str) -> Self {
        Self(PlaidCode::parse(code).unwrap_or_else(|| PlaidCode("UNSHAPED".to_owned())))
    }

    pub(crate) fn code(&self) -> &str {
        self.0.as_str()
    }
}

impl From<PlaidError> for Fail {
    /// Plaid's own error code when its answer held one, and otherwise the kind of failure.
    fn from(error: PlaidError) -> Self {
        match error {
            PlaidError::InvalidKeys => Self::new("INVALID_KEYS"),
            PlaidError::Transport(_) => Self::new("TRANSPORT"),
            PlaidError::Unreadable => Self::new("UNREADABLE"),
            PlaidError::LoginRequired => Self::new("ITEM_LOGIN_REQUIRED"),
            PlaidError::ConnectionGone => Self::new("ITEM_NOT_FOUND"),
            PlaidError::Refused {
                code: Some(code), ..
            } => Self(code),
            PlaidError::Refused { status, code: None } => Self::new(&format!("HTTP_{status}")),
        }
    }
}

impl From<OpError> for Fail {
    /// The operation's stable code in capitals, or Plaid's failure when the operation reports one as internal.
    fn from(error: OpError) -> Self {
        match error {
            OpError::Internal(source) => match source.downcast::<PlaidError>() {
                Ok(plaid) => Self::from(*plaid),
                Err(_) => Self::new("INTERNAL"),
            },
            other => Self::new(&other.code().to_ascii_uppercase()),
        }
    }
}

impl From<RecordError> for Fail {
    fn from(error: RecordError) -> Self {
        Self::new(match error {
            RecordError::NotJson => "NOT_JSON",
            RecordError::Remains => "SCRUB_REFUSED",
            RecordError::Io { .. } => "WRITE_FAILED",
        })
    }
}

/// A leg of the round trip, as its line names it.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Leg {
    Setup,
    Connect,
    FirstSync,
    PendingPosts,
    Repair,
    Remove,
    Record,
}

impl Leg {
    fn name(self) -> &'static str {
        match self {
            Self::Setup => "setup",
            Self::Connect => "connect",
            Self::FirstSync => "first_sync",
            Self::PendingPosts => "pending_posts",
            Self::Repair => "repair",
            Self::Remove => "remove",
            Self::Record => "record",
        }
    }
}

/// The line a leg prints: `LEG <name> ok`, or `LEG <name> fail <CODE>`.
pub(crate) fn line<T>(leg: Leg, result: &Result<T, Fail>) -> String {
    match result {
        Ok(_) => format!("LEG {} ok", leg.name()),
        Err(fail) => format!("LEG {} fail {}", leg.name(), fail.code()),
    }
}

/// The Sandbox keys stored in the data folder `dir`, read as the engine reads them. Refuses with no folder, no key file, a file that cannot be read, or keys of another environment, so the round trip never calls Production.
pub(crate) fn sandbox_keys(dir: Option<&Path>) -> Result<PlaidKeys, Fail> {
    let dir = dir.ok_or_else(|| Fail::new("NO_DATA_DIR"))?;
    match key_file::read(dir) {
        Ok(Some(keys)) if keys.environment == Environment::Sandbox => Ok(keys),
        Ok(Some(_)) => Err(Fail::new("NOT_SANDBOX")),
        Ok(None) => Err(Fail::new("NO_KEY_FILE")),
        Err(_) => Err(Fail::new("KEY_FILE_UNREADABLE")),
    }
}

#[cfg(test)]
mod tests;
