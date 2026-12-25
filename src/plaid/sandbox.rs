//! Test-only helpers for the live Sandbox runs of `crate::sign_in::live` (ADR-0013 decision 4): the calls only the Sandbox needs, a recorder of Plaid's answers, the scrubber that makes a recording safe to commit, the cause of a transaction the client cannot read, found again in the answers kept, the judgement that a sync refused only amounts ADR-0023 decision 24 refuses and stored exactly the transactions that read, the checks a run makes before it starts, and the only lines a run prints.
//!
//! A leg prints only `LEG <name> ok`, `LEG <name> ok N_<count>`, or `LEG <name> fail <CODE>`, and a code is shaped as a Plaid error code, so a line never prints a token, a key, an identifier, an amount, or bank text (ADR-0007 decision 6). The by-hand run also shows the owner each hosted page's address, as `OPEN <address>` on the standard error.
//!
//! A recording is written only into a folder that holds nothing, and only once these are replaced by placeholders: the Plaid keys, the text of every field `FIELDS` names, and every text that holds the host of a hosted-link address. None of them, and no Sandbox or Production token shape, may be left, or nothing is written. Every other text, every field name, and every number is kept as received, so each amount keeps its exact decimal text and never passes through a floating-point number (ADR-0023 decision 24).

use super::link::HISTORY_DAYS;
use super::{ForConnection, PlaidClient, PlaidCode, PlaidError, read_secret};
use crate::key_file::{self, PlaidKeys};
use crate::money::{Cents, ParseAmountError};
use crate::ops::OpError;
use crate::plaid::Environment;
use crate::secret::Secret;
use jiff::civil::Date;
use serde::Serialize;
use serde_json::value::RawValue;
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

/// First Platypus Bank, the institution Plaid's Sandbox documents for test sign-ins, which needs no OAuth.
const FIRST_PLATYPUS_BANK: &str = "ins_109508";

/// Plaid's test user of the README's first connection.
const GOOD_USER: &str = "user_good";

/// The password of `user_good`. The dynamic user signs in with any password that is not blank.
const PASSWORD: &str = "pass_good";

/// A bank and a user of the Sandbox that a connection is made for.
#[derive(Clone, Copy, Debug)]
pub(crate) struct TestLogin {
    institution: &'static str,
    username: &'static str,
}

/// The user whose transactions change on each refresh: some pending transactions post, and new pending ones appear.
pub(crate) const DYNAMIC: TestLogin = TestLogin {
    institution: FIRST_PLATYPUS_BANK,
    username: "user_transactions_dynamic",
};

/// What a new owner connects to try Bagang, each with the leg that reports it: the README's test login, then the same user at Platypus OAuth Bank, which signs in on a page of its own.
pub(crate) const OWNER_TRIAL: [(Leg, TestLogin); 2] = [
    (
        Leg::TrialBank,
        TestLogin {
            institution: FIRST_PLATYPUS_BANK,
            username: GOOD_USER,
        },
    ),
    (
        Leg::TrialOauthBank,
        TestLogin {
            institution: "ins_127287",
            username: GOOD_USER,
        },
    ),
];

/// Each field whose text is a token or an identifier, and the kind its placeholder is named for. One original keeps one placeholder wherever it stands, so a transaction and its posted copy stay linked, and so do an account and a session's account, and a merchant and a counterparty. A code of Plaid's public category list, such as `category_id`, names no connection and is kept.
const FIELDS: [(&str, &str); 17] = [
    ("access_token", "access-token"),
    ("public_token", "public-token"),
    ("link_token", "link-token"),
    ("item_id", "item"),
    ("account_id", "account"),
    // A finished session names each account it added by its account identifier, in a field named `id`.
    ("id", "account"),
    ("persistent_account_id", "persistent-account"),
    ("transaction_id", "transaction"),
    ("pending_transaction_id", "transaction"),
    ("institution_id", "institution"),
    ("merchant_entity_id", "entity"),
    ("entity_id", "entity"),
    ("ppd_id", "ppd"),
    ("request_id", "request"),
    ("link_session_id", "link-session"),
    ("event_id", "event"),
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
    #[error("the record folder already holds files; nothing was written, so name an empty folder")]
    NotEmpty,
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

/// The lists of a `/transactions/sync` page, each transaction it adds or modifies as its JSON text.
#[derive(serde::Deserialize)]
struct Lists<'a> {
    #[serde(borrow, default)]
    added: Vec<&'a RawValue>,
    #[serde(borrow, default)]
    modified: Vec<&'a RawValue>,
    #[serde(default)]
    removed: Vec<RemovedId>,
}

/// A transaction a page removes.
#[derive(serde::Deserialize)]
struct RemovedId {
    transaction_id: String,
}

/// What the `/transactions/sync` pages of some answers kept hold, read as the client reads each transaction. It holds identifiers, so it has no `Debug` and is never printed.
#[derive(Default)]
pub(crate) struct Held {
    /// How many transactions cannot be read, by cause as `unreadable_cause` names it, sorted by cause.
    pub(crate) causes: BTreeMap<String, usize>,
    /// How many of those are marked pending.
    pub(crate) pending_refused: usize,
    /// The identifier of each transaction that reads and is in US dollars, unless the same pages remove it, since a removal wins over an addition or a modification of the same identifier in one update (ADR-0006 decision 6).
    pub(crate) read: BTreeSet<String>,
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

    /// How many answers are kept.
    pub(crate) fn kept(&self) -> usize {
        self.answers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .len()
    }

    /// Plaid's refusal of the last call of `path` among the answers kept after the first `since`, read as the client reads a refusal, or none when no such call was refused.
    pub(crate) fn refused_since(&self, since: usize, path: &str) -> Option<Fail> {
        let answers = self.answers.lock().unwrap_or_else(PoisonError::into_inner);
        let answer = answers
            .iter()
            .skip(since)
            .rfind(|answer| answer.path == path)?;
        let status = reqwest::StatusCode::from_u16(answer.status).ok()?;
        (!status.is_success()).then(|| Fail::from(PlaidError::from_response(status, &answer.body)))
    }

    /// What the `/transactions/sync` pages among the answers kept after the first `since` hold. Given the count kept when a sync began, these are the pages of that sync only, so a page fetched again by a later try is not counted twice.
    pub(crate) fn held_since(&self, since: usize) -> Held {
        let answers = self.answers.lock().unwrap_or_else(PoisonError::into_inner);
        let mut held = Held::default();
        let mut removed = BTreeSet::new();
        for answer in answers
            .iter()
            .skip(since)
            .filter(|answer| answer.path == "/transactions/sync" && answer.status == 200)
        {
            let Some(lists) = std::str::from_utf8(&answer.body)
                .ok()
                .and_then(|text| serde_json::from_str::<Lists<'_>>(text).ok())
            else {
                continue;
            };
            removed.extend(lists.removed.into_iter().map(|gone| gone.transaction_id));
            for transaction in lists.added.iter().chain(&lists.modified) {
                match seen(transaction.get()) {
                    Seen::Kept(id) => {
                        held.read.insert(id);
                    }
                    Seen::NotUsd => {}
                    Seen::Unreadable { cause, pending } => {
                        *held.causes.entry(cause).or_insert(0) += 1;
                        held.pending_refused += usize::from(pending);
                    }
                }
            }
        }
        held.read.retain(|id| !removed.contains(id));
        held
    }

    /// Writes every answer kept, scrubbed, one file each in `dir`, named for its order, its path, and its status, and returns how many. Nothing is written unless every answer scrubs clean and `dir` holds nothing, and a file already there is never replaced.
    pub(crate) fn write(&self, dir: &Path, keys: &[&Secret]) -> Result<usize, RecordError> {
        let answers = self.answers.lock().unwrap_or_else(PoisonError::into_inner);
        let bodies = answers
            .iter()
            .map(|answer| std::str::from_utf8(&answer.body).map_err(|_| RecordError::NotJson))
            .collect::<Result<Vec<&str>, _>>()?;
        let texts = scrub(&bodies, keys)?;
        empty(dir)?;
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

/// Scrubs the JSON texts `bodies` together, so one original keeps one placeholder in all of them, and returns each as pretty JSON ending in a new line. `keys` are the Plaid keys, which no answer should hold. Refuses when any original, any key, the host of any hosted-link address, or any token shape is left in any of them.
pub(crate) fn scrub(bodies: &[&str], keys: &[&Secret]) -> Result<Vec<String>, RecordError> {
    let bodies = bodies
        .iter()
        .map(|body| Node::read(body))
        .collect::<Result<Vec<_>, _>>()?;
    let mut learned = Learned::default();
    for key in keys {
        learned.learn(KEY, key.expose());
    }
    for body in &bodies {
        learned.fields(body);
    }
    for body in &bodies {
        learned.addresses(body);
    }
    let scrubber = learned.scrubber();
    bodies
        .into_iter()
        .map(|body| scrubber.scrub(body))
        .collect()
}

/// A JSON value as the scrubber reads it: each text and field name as its text, and any other value, a number included, as the text it was received in.
enum Node<'a> {
    Object(BTreeMap<String, Node<'a>>),
    Array(Vec<Node<'a>>),
    Text(String),
    Other(&'a RawValue),
}

impl<'a> Node<'a> {
    /// Reads the JSON text `body`.
    fn read(body: &'a str) -> Result<Self, RecordError> {
        Self::from_raw(parse(body)?)
    }

    fn from_raw(raw: &'a RawValue) -> Result<Self, RecordError> {
        let text = raw.get();
        Ok(match text.as_bytes().first() {
            Some(b'{') => Self::Object(
                parse::<BTreeMap<String, &RawValue>>(text)?
                    .into_iter()
                    .map(|(name, value)| Ok((name, Self::from_raw(value)?)))
                    .collect::<Result<_, RecordError>>()?,
            ),
            Some(b'[') => Self::Array(
                parse::<Vec<&RawValue>>(text)?
                    .into_iter()
                    .map(Self::from_raw)
                    .collect::<Result<_, _>>()?,
            ),
            Some(b'"') => Self::Text(parse(text)?),
            _ => Self::Other(raw),
        })
    }
}

impl Serialize for Node<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Object(map) => map.serialize(serializer),
            Self::Array(items) => items.serialize(serializer),
            Self::Text(text) => text.serialize(serializer),
            Self::Other(raw) => raw.serialize(serializer),
        }
    }
}

fn parse<'a, T: serde::Deserialize<'a>>(text: &'a str) -> Result<T, RecordError> {
    serde_json::from_str(text).map_err(|_| RecordError::NotJson)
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
    fn fields(&mut self, value: &Node<'_>) {
        match value {
            Node::Object(map) => {
                for (name, field) in map {
                    if let Node::Text(text) = field {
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
            Node::Array(items) => items.iter().for_each(|item| self.fields(item)),
            Node::Text(_) | Node::Other(_) => {}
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
    fn addresses(&mut self, value: &Node<'_>) {
        match value {
            Node::Text(text) if self.hosts.iter().any(|host| text.contains(host.as_str())) => {
                self.learn(ADDRESS, text);
            }
            Node::Object(map) => map.values().for_each(|field| self.addresses(field)),
            Node::Array(items) => items.iter().for_each(|item| self.addresses(item)),
            Node::Text(_) | Node::Other(_) => {}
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
    fn scrub(&self, mut body: Node<'_>) -> Result<String, RecordError> {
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
    fn replace(&self, value: &mut Node<'_>) {
        match value {
            Node::Text(text) => *text = self.replaced(text),
            Node::Object(map) => map.values_mut().for_each(|field| self.replace(field)),
            Node::Array(items) => items.iter_mut().for_each(|item| self.replace(item)),
            Node::Other(_) => {}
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

    /// Makes a Sandbox connection for `login`, with no sign-in page, and returns its public token, as a finished connect session gives one.
    pub(crate) async fn sandbox_public_token(
        &self,
        login: TestLogin,
    ) -> Result<Secret, PlaidError> {
        let request = PublicTokenRequest {
            institution_id: login.institution,
            initial_products: ["transactions"],
            options: PublicTokenOptions {
                override_username: login.username,
                override_password: PASSWORD,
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
pub(crate) struct Fail {
    code: PlaidCode,
    /// Whether Plaid refused the call as passing: a rate limit (429) or a failure on its side (5xx), which a later try may not meet.
    passing: bool,
}

impl Fail {
    /// The failure of `code`, or `UNSHAPED` when the text is not shaped as a code, so no other text is ever printed.
    pub(crate) fn new(code: &str) -> Self {
        Self {
            code: PlaidCode::parse(code).unwrap_or_else(|| PlaidCode("UNSHAPED".to_owned())),
            passing: false,
        }
    }

    pub(crate) fn code(&self) -> &str {
        self.code.as_str()
    }

    /// Whether a leg that tries again lets this failure use up a try instead of ending.
    pub(crate) fn is_passing(&self) -> bool {
        self.passing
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
            PlaidError::Refused { status, code } => Self {
                code: code.unwrap_or_else(|| Self::new(&format!("HTTP_{status}")).code),
                // As the owner commands judge a refusal: a rate limit or a failure on Plaid's side says nothing lasting.
                passing: status == 429 || status >= 500,
            },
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
            RecordError::NotEmpty => "RECORD_DIR_NOT_EMPTY",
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
    Restore,
    Repair,
    SignInByHand,
    RepairByHand,
    UnreadableCount,
    UnreadableCause,
    UnreadableCauseCount,
    RefusedSubCent,
    TrialBank,
    TrialOauthBank,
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
            Self::Restore => "restore",
            Self::Repair => "repair",
            Self::SignInByHand => "sign_in_by_hand",
            Self::RepairByHand => "repair_by_hand",
            Self::UnreadableCount => "unreadable_count",
            Self::UnreadableCause => "unreadable_cause",
            Self::UnreadableCauseCount => "unreadable_cause_count",
            Self::RefusedSubCent => "refused_sub_cent",
            Self::TrialBank => "trial_bank",
            Self::TrialOauthBank => "trial_oauth_bank",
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

/// The line a first sync prints, then, when it passed and refused any transaction, `LEG refused_sub_cent ok N_<count>`: how many amounts it refused for a digit other than `0` past their second decimal place, as ADR-0023 decision 24 requires.
pub(crate) fn first_sync_lines(result: &Result<usize, Fail>) -> Vec<String> {
    let mut lines = vec![line(Leg::FirstSync, result)];
    if let Ok(1..) = result {
        lines.push(counted_line(Leg::RefusedSubCent, result));
    }
    lines
}

/// The line of a leg that counts: `LEG <name> ok N_<count>`, or `LEG <name> fail <CODE>`.
pub(crate) fn counted_line(leg: Leg, result: &Result<usize, Fail>) -> String {
    match result {
        Ok(count) => format!("{} {}", line(leg, result), count_code(*count)),
        Err(_) => line(leg, result),
    }
}

/// The `count` transactions one sync skipped as unreadable, judged against `causes`, the causes its own pages show: `count` when each is refused for an amount with a digit other than `0` past its second decimal place, which ADR-0023 decision 24 requires. Otherwise the failure names why: the first cause in sorted order that is not such a refusal; `UNREADABLE_UNKNOWN` when the pages show fewer refusals than the engine counted; or `UNREADABLE_NOT_SKIPPED` when they show more, so the engine read a transaction the pages show it must refuse.
pub(crate) fn sub_cent_refusals(
    count: usize,
    causes: &BTreeMap<String, usize>,
) -> Result<usize, Fail> {
    if let Some(cause) = causes.keys().find(|cause| !is_sub_cent(cause)) {
        return Err(Fail::new(cause));
    }
    let shown: usize = causes.values().sum();
    if shown < count {
        Err(Fail::new("UNREADABLE_UNKNOWN"))
    } else if shown > count {
        Err(Fail::new("UNREADABLE_NOT_SKIPPED"))
    } else {
        Ok(count)
    }
}

/// Whether `cause` is exactly the cause `check_amount` names for an amount with 3 to 9 decimal places and a digit other than `0` past the second.
fn is_sub_cent(cause: &str) -> bool {
    cause
        .strip_prefix("UNREADABLE_AMOUNT_DECIMALS_")
        .and_then(|rest| rest.strip_suffix("_NONZERO_TAIL"))
        .is_some_and(|decimals| matches!(decimals, "3" | "4" | "5" | "6" | "7" | "8" | "9"))
}

/// Whether a connection stores exactly the transactions its sync pages held that read and are in US dollars: `read` names those, and `stored` each transaction the connection links, whether or not a later page removed it. Fails as `STORED_NOT_READABLE` when it stores one that was refused, not in US dollars, or never sent, and as `READABLE_NOT_STORED` when it lost one that reads.
pub(crate) fn accounted(read: &BTreeSet<String>, stored: &BTreeSet<String>) -> Result<(), Fail> {
    if !stored.is_subset(read) {
        Err(Fail::new("STORED_NOT_READABLE"))
    } else if !read.is_subset(stored) {
        Err(Fail::new("READABLE_NOT_STORED"))
    } else {
        Ok(())
    }
}

/// What the client makes of one transaction.
enum Seen {
    /// It reads and is in US dollars: its identifier.
    Kept(String),
    NotUsd,
    /// Its cause, as `unreadable_cause` names it, and whether it is marked pending.
    Unreadable {
        cause: String,
        pending: bool,
    },
}

/// What the client makes of the transaction whose JSON text is `transaction`, checked step by step as `read_transaction` reads one.
fn seen(transaction: &str) -> Seen {
    let Ok(Node::Object(fields)) = Node::read(transaction) else {
        return Seen::Unreadable {
            cause: "UNREADABLE_NOT_OBJECT".to_owned(),
            pending: false,
        };
    };
    match check_transaction(&fields) {
        Ok(Some(id)) => Seen::Kept(id.to_owned()),
        Ok(None) => Seen::NotUsd,
        Err(cause) => Seen::Unreadable {
            cause,
            pending: matches!(fields.get("pending"), Some(Node::Other(raw)) if raw.get() == "true"),
        },
    }
}

/// Why the client cannot read the transaction whose JSON text is `transaction`, checked step by step as `read_transaction` reads one, or none when it reads or is skipped as not in US dollars. The cause is a code built from fixed words and a field's name only, never from a value: `UNREADABLE_NOT_OBJECT`; `UNREADABLE_MISSING_<FIELD>` for a required field absent or null; `UNREADABLE_TYPE_<FIELD>` for a field of another JSON type; `UNREADABLE_AMOUNT_EXPONENT`; `UNREADABLE_AMOUNT_DECIMALS_<n>_ZERO_TAIL` when every digit after the second decimal is `0`, or `UNREADABLE_AMOUNT_DECIMALS_<n>_NONZERO_TAIL` when one is not, with `n` the digits after the point, 9 at most; `UNREADABLE_AMOUNT_OTHER`; `UNREADABLE_DATE_FORMAT`; or `UNREADABLE_AUTHORIZED_DATE_FORMAT`.
pub(crate) fn unreadable_cause(transaction: &str) -> Option<String> {
    match seen(transaction) {
        Seen::Unreadable { cause, .. } => Some(cause),
        Seen::Kept(_) | Seen::NotUsd => None,
    }
}

/// The checks of `unreadable_cause`, in the client's order: each field's presence and JSON type, then the currency, the amount, the date, and the authorized date. Returns the transaction's identifier when it reads and is in US dollars, and none when it is not in US dollars.
fn check_transaction<'f>(
    fields: &'f BTreeMap<String, Node<'_>>,
) -> Result<Option<&'f str>, String> {
    let id = required_text(fields, "transaction_id")?;
    required_text(fields, "account_id")?;
    // The client takes the amount as any JSON value here, so only its absence fails this early.
    let Some(amount) = fields.get("amount") else {
        return Err(missing("amount"));
    };
    let currency = optional_text(fields, "iso_currency_code")?;
    let date = required_text(fields, "date")?;
    let authorized_date = optional_text(fields, "authorized_date")?;
    required_text(fields, "name")?;
    match fields.get("pending") {
        Some(Node::Other(raw)) if matches!(raw.get(), "true" | "false") => {}
        Some(node) if !is_null(node) => return Err(wrong_type("pending")),
        _ => return Err(missing("pending")),
    }
    optional_text(fields, "pending_transaction_id")?;
    if currency != Some("USD") {
        return Ok(None);
    }
    check_amount(amount)?;
    date.parse::<Date>()
        .map_err(|_| "UNREADABLE_DATE_FORMAT".to_owned())?;
    if let Some(authorized_date) = authorized_date {
        authorized_date
            .parse::<Date>()
            .map_err(|_| "UNREADABLE_AUTHORIZED_DATE_FORMAT".to_owned())?;
    }
    Ok(Some(id))
}

/// Whether an amount is exact cents, as the client parses one from its JSON text.
fn check_amount(amount: &Node<'_>) -> Result<(), String> {
    if is_null(amount) {
        return Err(missing("amount"));
    }
    let Node::Other(raw) = amount else {
        return Err(wrong_type("amount"));
    };
    let text = raw.get();
    if !text.starts_with(|first: char| first == '-' || first.is_ascii_digit()) {
        return Err(wrong_type("amount"));
    }
    match text.parse::<Cents>() {
        Ok(_) => Ok(()),
        Err(_) if text.contains(['e', 'E']) => Err("UNREADABLE_AMOUNT_EXPONENT".to_owned()),
        Err(ParseAmountError::TooManyDecimals) => {
            let fraction = text.split_once('.').map_or("", |(_, fraction)| fraction);
            let decimals = fraction.len().min(9);
            let tail = if fraction.bytes().skip(2).all(|digit| digit == b'0') {
                "ZERO"
            } else {
                "NONZERO"
            };
            Err(format!("UNREADABLE_AMOUNT_DECIMALS_{decimals}_{tail}_TAIL"))
        }
        Err(_) => Err("UNREADABLE_AMOUNT_OTHER".to_owned()),
    }
}

/// The text of the field `name`, or none when it is absent or null.
fn optional_text<'f>(
    fields: &'f BTreeMap<String, Node<'_>>,
    name: &str,
) -> Result<Option<&'f str>, String> {
    match fields.get(name) {
        Some(Node::Text(text)) => Ok(Some(text)),
        Some(node) if !is_null(node) => Err(wrong_type(name)),
        _ => Ok(None),
    }
}

/// The text of the field `name`, which must be present and not null.
fn required_text<'f>(
    fields: &'f BTreeMap<String, Node<'_>>,
    name: &str,
) -> Result<&'f str, String> {
    optional_text(fields, name)?.ok_or_else(|| missing(name))
}

fn is_null(node: &Node<'_>) -> bool {
    matches!(node, Node::Other(raw) if raw.get() == "null")
}

fn missing(name: &str) -> String {
    format!("UNREADABLE_MISSING_{}", name.to_ascii_uppercase())
}

fn wrong_type(name: &str) -> String {
    format!("UNREADABLE_TYPE_{}", name.to_ascii_uppercase())
}

/// The lines that tell why a sync skipped `count` unreadable transactions: `LEG unreadable_count fail N_<count>`, then for each cause in sorted order, 8 at most, `LEG unreadable_cause fail <CODE>` and `LEG unreadable_cause_count fail <CODE>_N_<count>`. With no cause held, the one cause is `UNREADABLE_UNKNOWN`. Each holds fixed words and counts only.
pub(crate) fn unreadable_lines(count: usize, causes: &BTreeMap<String, usize>) -> Vec<String> {
    let mut lines = vec![line(
        Leg::UnreadableCount,
        &Err::<(), _>(Fail::new(&count_code(count))),
    )];
    if causes.is_empty() {
        lines.push(line(
            Leg::UnreadableCause,
            &Err::<(), _>(Fail::new("UNREADABLE_UNKNOWN")),
        ));
    }
    for (cause, held) in causes.iter().take(8) {
        lines.push(line(Leg::UnreadableCause, &Err::<(), _>(Fail::new(cause))));
        let counted = format!("{cause}_{}", count_code(*held));
        lines.push(line(
            Leg::UnreadableCauseCount,
            &Err::<(), _>(Fail::new(&counted)),
        ));
    }
    lines
}

/// The code that carries a count: `N_<count>`, 9999 at most.
pub(crate) fn count_code(count: usize) -> String {
    format!("N_{}", count.min(9999))
}

/// The shortest run of letters and digits that reads as one of Plaid's random identifiers when it mixes letters with digits, or capitals with small letters. Plaid's request identifiers are 15 characters long, and its other identifiers longer.
const RANDOM_RUN: usize = 12;

/// The one Plaid address a response may hold: its public documentation, which an error names. Every other `plaid.com` address, in any letter case, such as a hosted-link page on `secure.plaid.com`, can name a session.
const DOCUMENTATION: &str = "plaid.com/docs/";

/// Why `text` holds something shaped like a Plaid token or identifier, or `None`. A response file is committed only when this finds nothing in it, so a token, a Plaid address other than its documentation, a UUID, or a random identifier left by a recording never reaches the repository.
pub(crate) fn token_shaped(text: &str) -> Option<&'static str> {
    if TOKEN_SHAPES.iter().any(|shape| text.contains(shape)) {
        return Some("token prefix");
    }
    let lower = text.to_ascii_lowercase();
    let documentation =
        |at: usize| lower[..at].ends_with("://") && lower[at..].starts_with(DOCUMENTATION);
    if lower
        .match_indices("plaid.com")
        .any(|(at, _)| !documentation(at))
    {
        return Some("Plaid address");
    }
    let runs = text.split(|c: char| !c.is_ascii_alphanumeric() && c != '-');
    if runs.clone().any(uuid_shaped) {
        return Some("uuid");
    }
    let random = |run: &str| {
        let has = |class: fn(&u8) -> bool| run.bytes().any(|b| class(&b));
        run.len() >= RANDOM_RUN
            && ((has(u8::is_ascii_alphabetic) && has(u8::is_ascii_digit))
                || (has(u8::is_ascii_uppercase) && has(u8::is_ascii_lowercase)))
    };
    if runs.flat_map(|run| run.split('-')).any(random) {
        return Some("random identifier");
    }
    None
}

/// Whether `run` holds a UUID anywhere: five groups of hexadecimal digits in a row, 8, 4, 4, 4, and 12 long, joined by hyphens.
fn uuid_shaped(run: &str) -> bool {
    let groups: Vec<&str> = run.split('-').collect();
    groups.windows(5).any(|five| {
        five.iter()
            .zip([8, 4, 4, 4, 12])
            .all(|(group, len)| group.len() == len && group.bytes().all(|b| b.is_ascii_hexdigit()))
    })
}

/// The line that shows the owner a hosted page's address: `OPEN <address>`. It is printed on the standard error only, as the connect and repair commands print an address, and the Sandbox workflow never prints it.
pub(crate) fn open_line(url: &Secret) -> String {
    format!("OPEN {}", url.expose())
}

/// The record folder of the by-hand run. Refuses unless a person is at a terminal, so no workflow ever shows an address or waits on one, and unless `record` names a folder that holds nothing, since the run exists to record a finished session.
pub(crate) fn by_hand_setup(terminal: bool, record: Option<PathBuf>) -> Result<PathBuf, Fail> {
    if !terminal {
        return Err(Fail::new("NO_TERMINAL"));
    }
    let dir = record.ok_or_else(|| Fail::new("NO_RECORD_DIR"))?;
    empty(&dir)?;
    Ok(dir)
}

/// Refuses a record folder that holds anything, so the answers of two runs are never mixed. A folder not made yet is empty.
pub(crate) fn empty(dir: &Path) -> Result<(), RecordError> {
    match fs::read_dir(dir).map(|mut entries| entries.next().is_some()) {
        Ok(true) => Err(RecordError::NotEmpty),
        Ok(false) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(RecordError::Io {
            path: dir.to_path_buf(),
            source,
        }),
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
