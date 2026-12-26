//! Sign-in sessions on Plaid's hosted page: create one, read its result, and exchange the result for an access token (ADR-0013 decisions 5 and 6).

use super::item::named;
use super::{PlaidClient, PlaidCode, PlaidError, WireError, read_optional_secret, read_secret};
use crate::secret::Secret;
use serde::Serialize;

/// The days of transaction history every connect session asks for (ADR-0013 decision 5).
pub(super) const HISTORY_DAYS: u32 = 730;

/// How long Plaid's hosted address of a session works, in seconds: 4 hours, the lifetime of a connect's link token. Plaid's default for an address it does not deliver is 30 minutes; its limit is 21 days.
pub(super) const ADDRESS_LIFETIME_SECONDS: u32 = 4 * 60 * 60;

// Plaid refuses a lifetime that is not positive or is longer than 21 days.
const _: () =
    assert!(ADDRESS_LIFETIME_SECONDS > 0 && ADDRESS_LIFETIME_SECONDS <= 21 * 24 * 60 * 60);

/// The name Plaid's page shows the owner.
const CLIENT_NAME: &str = "Bagang";

/// Plaid's identifier for the engine's one user. Plaid requires one and the engine serves one owner.
const CLIENT_USER_ID: &str = "owner";

/// What a sign-in session is for.
#[derive(Clone, Copy, Debug)]
pub(crate) enum SessionKind<'a> {
    /// Connect a new bank.
    Connect,
    /// Repair an existing connection in Plaid's update mode. No new connection is made and the access token is kept (ADR-0013 decision 6).
    Repair { access_token: &'a Secret },
}

/// A sign-in session that Plaid hosts. The address is shown to the owner only; it and the link token are secrets.
#[derive(Debug)]
pub(crate) struct Session {
    pub(crate) link_token: Secret,
    pub(crate) url: Secret,
    pub(crate) expires_at: jiff::Timestamp,
}

/// Where a sign-in session stands.
#[derive(Debug)]
pub(crate) enum SessionResult {
    /// No session has finished yet.
    Waiting,
    /// The owner left a session with no success and no error. The address may still be open until it expires.
    Exited,
    /// A session ended with an error at Plaid, no session that started after it is open, and none finished with success. The code is kept only when it is shaped like one.
    Failed { code: Option<PlaidCode> },
    /// A session finished with success.
    Finished {
        /// The token to exchange, when Plaid's success holds one. A connect needs it; a repair may come with or without one and never exchanges it.
        public_token: Option<Secret>,
        /// Plaid's identifier for the bank signed in to, when it names one.
        institution_id: Option<String>,
        /// With no public token, when the last session ended that failed or finished with success. `None` when the time of such a success cannot be read, or while a session that started after it is open: the owner may be trying again.
        ended_at: Option<jiff::Timestamp>,
    },
}

/// A new connection: its access token and Plaid's identifier for it.
#[derive(Debug)]
pub(crate) struct Connection {
    pub(crate) access_token: Secret,
    pub(crate) item_id: String,
}

#[derive(Serialize)]
struct CreateRequest<'a> {
    client_name: &'static str,
    language: &'static str,
    country_codes: [&'static str; 1],
    user: User,
    hosted_link: HostedLink,
    #[serde(skip_serializing_if = "Option::is_none")]
    products: Option<[&'static str; 1]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    transactions: Option<TransactionsOptions>,
    #[serde(skip_serializing_if = "Option::is_none")]
    access_token: Option<&'a str>,
}

#[derive(Serialize)]
struct User {
    client_user_id: &'static str,
}

/// Asks for Plaid's hosted page, with an address that works for [`ADDRESS_LIFETIME_SECONDS`].
#[derive(Serialize)]
struct HostedLink {
    url_lifetime_seconds: u32,
}

#[derive(Serialize)]
struct TransactionsOptions {
    days_requested: u32,
}

#[derive(serde::Deserialize)]
struct CreateResponse {
    #[serde(deserialize_with = "read_secret")]
    link_token: Secret,
    expiration: String,
    #[serde(default, deserialize_with = "read_optional_secret")]
    hosted_link_url: Option<Secret>,
}

#[derive(Serialize)]
struct GetRequest<'a> {
    link_token: &'a str,
}

#[derive(serde::Deserialize)]
struct GetResponse {
    link_sessions: Option<Vec<WireSession>>,
}

#[derive(serde::Deserialize)]
struct WireSession {
    started_at: Option<String>,
    finished_at: Option<String>,
    results: Option<WireResults>,
    on_success: Option<WireOnSuccess>,
    exit: Option<WireExit>,
    /// The older field of an exit, which Plaid's documentation says some integrations get in place of `exit`.
    on_exit: Option<WireExit>,
}

/// How a session ended with no success. Plaid leaves the error, or its fields, null when there was none.
#[derive(serde::Deserialize)]
struct WireExit {
    error: Option<WireError>,
}

#[derive(serde::Deserialize)]
struct WireResults {
    item_add_results: Option<Vec<WireSuccess>>,
}

/// A success. Plaid's documentation does not say whether the success of a repair holds a public token, so one without it is read too.
#[derive(serde::Deserialize)]
struct WireSuccess {
    #[serde(default, deserialize_with = "read_optional_secret")]
    public_token: Option<Secret>,
    institution: Option<WireInstitution>,
}

/// The older shape of a success, which names the bank in its metadata.
#[derive(serde::Deserialize)]
struct WireOnSuccess {
    #[serde(default, deserialize_with = "read_optional_secret")]
    public_token: Option<Secret>,
    metadata: Option<WireMetadata>,
}

#[derive(serde::Deserialize)]
struct WireMetadata {
    institution: Option<WireInstitution>,
}

#[derive(serde::Deserialize)]
struct WireInstitution {
    institution_id: Option<String>,
}

/// Plaid's identifier for `institution`, when it names one.
fn identifier(institution: Option<WireInstitution>) -> Option<String> {
    named(institution?.institution_id)
}

/// A time in Plaid's answer about a session, when it is there and can be read.
fn time(text: Option<&str>) -> Option<jiff::Timestamp> {
    text?.parse().ok()
}

impl WireSession {
    /// Whether Plaid names a success in the session, with or without a public token.
    fn succeeded(&self) -> bool {
        let added = self
            .results
            .as_ref()
            .and_then(|results| results.item_add_results.as_ref());
        self.on_success.is_some() || added.is_some_and(|added| !added.is_empty())
    }

    /// The public token of the session's first added connection that has one, and the bank it is at. `results` is read before the older `on_success`, whose bank counts when it is about the same connection and `results` names none.
    fn success(self) -> Option<(Secret, Option<String>)> {
        let added = self
            .results
            .and_then(|results| results.item_add_results)
            .and_then(|added| {
                added
                    .into_iter()
                    .find_map(|added| Some((added.public_token?, identifier(added.institution))))
            });
        let older = self.on_success.and_then(|success| {
            let institution = success.metadata.and_then(|metadata| metadata.institution);
            Some((success.public_token?, identifier(institution)))
        });
        match (added, older) {
            (Some((token, None)), Some((older, institution))) if token == older => {
                Some((token, institution))
            }
            (added, older) => added.or(older),
        }
    }
}

#[derive(Serialize)]
struct ExchangeRequest<'a> {
    public_token: &'a str,
}

#[derive(serde::Deserialize)]
struct ExchangeResponse {
    #[serde(deserialize_with = "read_secret")]
    access_token: Secret,
    item_id: String,
}

/// Whether `address` starts with `https://` and holds only the characters RFC 3986 allows in an address. The command-line tool prints it as it is, so a control character in it would reach the owner's terminal.
fn plain_https_address(address: &Secret) -> bool {
    address
        .expose()
        .strip_prefix("https://")
        .is_some_and(|rest| {
            !rest.is_empty()
                && rest
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "-._~:/?#[]@!$&'()*+,;=%".contains(c))
        })
}

impl PlaidClient {
    /// Creates a sign-in session on Plaid's hosted page at `now`. It expires when its address or its link token stops working, whichever is first.
    pub(crate) async fn create_session(
        &self,
        kind: SessionKind<'_>,
        now: jiff::Timestamp,
    ) -> Result<Session, PlaidError> {
        let (products, transactions, access_token) = match kind {
            SessionKind::Connect => (
                Some(["transactions"]),
                Some(TransactionsOptions {
                    days_requested: HISTORY_DAYS,
                }),
                None,
            ),
            SessionKind::Repair { access_token } => (None, None, Some(access_token.expose())),
        };
        let request = CreateRequest {
            client_name: CLIENT_NAME,
            language: "en",
            country_codes: ["US"],
            user: User {
                client_user_id: CLIENT_USER_ID,
            },
            hosted_link: HostedLink {
                url_lifetime_seconds: ADDRESS_LIFETIME_SECONDS,
            },
            products,
            transactions,
            access_token,
        };
        let response: CreateResponse = self.call("/link/token/create", &request).await?;
        let token_ends: jiff::Timestamp = response
            .expiration
            .parse()
            .map_err(|_| PlaidError::Unreadable)?;
        let address_ends = now
            .checked_add(jiff::SignedDuration::from_secs(i64::from(
                ADDRESS_LIFETIME_SECONDS,
            )))
            .map_err(|_| PlaidError::Unreadable)?;
        Ok(Session {
            link_token: response.link_token,
            url: response
                .hosted_link_url
                .filter(plain_https_address)
                .ok_or(PlaidError::Unreadable)?,
            expires_at: token_ends.min(address_ends),
        })
    }

    /// Reads where the sign-in session of `link_token` stands. A success in any of its sessions wins over an exit in the same one or in another, and an error in one over an exit without, whichever came first. An error is not the result yet while a session that started after it is open: the owner is trying again. A session opened before the error and left open does not hold it back. A success with no public token is the result at once, with no end while the owner is trying again or when the time of a finish cannot be read.
    pub(crate) async fn session_result(
        &self,
        link_token: &Secret,
    ) -> Result<SessionResult, PlaidError> {
        let request = GetRequest {
            link_token: link_token.expose(),
        };
        let response: GetResponse = self.call("/link/token/get", &request).await?;
        let mut result = SessionResult::Waiting;
        let mut open = Vec::new();
        // The error of the session that failed last.
        let mut failure: Option<WireError> = None;
        // When the last session ended that failed or finished with no public token.
        let mut last_end: Option<jiff::Timestamp> = None;
        let mut without_token = false;
        // Whether a session finished with no public token at a time that is not known.
        let mut unknown_finish = false;
        for mut session in response.link_sessions.unwrap_or_default() {
            let Some(finished_at) = &session.finished_at else {
                open.push(time(session.started_at.as_deref()));
                continue;
            };
            let ended = time(Some(finished_at));
            let exit = session.exit.take().or_else(|| session.on_exit.take());
            if let Some(exit) = exit.filter(|_| !session.succeeded()) {
                match exit.error.filter(|error| error.error_code.is_some()) {
                    Some(error) => {
                        if last_end <= ended {
                            failure = Some(error);
                            last_end = ended;
                        }
                    }
                    None => result = SessionResult::Exited,
                }
                continue;
            }
            match session.success() {
                Some((public_token, institution_id)) => {
                    return Ok(SessionResult::Finished {
                        public_token: Some(public_token),
                        institution_id,
                        ended_at: None,
                    });
                }
                None => {
                    without_token = true;
                    unknown_finish |= ended.is_none();
                    last_end = last_end.max(ended);
                }
            }
        }
        // A time Plaid did not give, or that cannot be read, counts as a new try, so no sign-in ends too early.
        let trying_again = open.iter().any(|started| match (started, last_end) {
            (Some(started), Some(ended)) => *started >= ended,
            _ => true,
        });
        Ok(match failure {
            _ if without_token => SessionResult::Finished {
                public_token: None,
                institution_id: None,
                ended_at: last_end.filter(|_| !unknown_finish && !trying_again),
            },
            Some(_) if trying_again => SessionResult::Waiting,
            Some(error) => SessionResult::Failed { code: error.code() },
            None => result,
        })
    }

    /// Exchanges a finished session's public token for the connection's access token.
    pub(crate) async fn exchange(&self, public_token: &Secret) -> Result<Connection, PlaidError> {
        let request = ExchangeRequest {
            public_token: public_token.expose(),
        };
        let response: ExchangeResponse = self.call("/item/public_token/exchange", &request).await?;
        Ok(Connection {
            access_token: response.access_token,
            item_id: response.item_id,
        })
    }
}

#[cfg(test)]
mod tests;
