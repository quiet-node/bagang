//! Connecting a bank (ADR-0013 decisions 5, 6 and 13, ADR-0023 decisions 1 to 3): the owner commands that start a sign-in on Plaid's hosted page, show where it stands, answer its questions, and cancel it; repair a connection in Plaid's update mode; and remove a connection.
//!
//! The server holds the sign-in and asks Plaid for its result (`crate::sign_in`), so a command that is closed does not strand it. A connect whose new accounts match no closed account finishes there; otherwise the owner says, for each match, whether it is the same account. A repair finishes once Plaid reports its session finished. Finishing a connect or a repair, and removing a connection, are each one owner batch that cannot be undone (ADR-0013 decision 13).

use super::{Caller, OpError, gone, owner_only};
use crate::bank_text::invisible;
use crate::plaid::{Bank, PlaidClient, PlaidError, SessionKind};
use crate::secret::Secret;
use crate::sign_in::SignIns;
use crate::storage::{
    Account, AccountId, Connected, ConnectionId, ConnectionToken, Database, Ending, NewAccount,
    NewSignIn, SignIn, SignInId, SignInKind, SignInState, StorageError,
};
use jiff::Timestamp;
use std::collections::{BTreeMap, BTreeSet};

/// The most characters of an account name (ADR-0008 decision 9).
const NAME_LIMIT: usize = 40;

/// The name of an account whose name from Plaid holds nothing once cleaned.
const UNNAMED: &str = "Bank account";

/// The request of `connect_bank`. It takes no fields; an unknown field is refused.
#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ConnectBankRequest {}

/// The request of `repair_connection`: the connection to repair, by its identifier.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RepairConnectionRequest {
    pub(crate) connection: ConnectionId,
}

/// The request of `remove_connection`: the connection to remove, by its identifier.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RemoveConnectionRequest {
    pub(crate) connection: ConnectionId,
}

/// The answer of `remove_connection`: false when the connection was already removed, and nothing changed.
#[derive(Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct RemovedConnection {
    pub(crate) removed: bool,
}

/// The request of `new_accounts`: the connection whose new accounts are listed, by its identifier.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct NewAccountsRequest {
    pub(crate) connection: ConnectionId,
}

/// The answer of `new_accounts`: each account Plaid reports for the connection that the connection does not hold, with its closed matches.
#[derive(Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct NewAccounts {
    pub(crate) connection: ConnectionId,
    pub(crate) accounts: Vec<Question>,
}

/// The request of `add_accounts`: the connection, and each account to add, by Plaid's identifier, with the closed account it is, or none when it is a new account.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct AddAccountsRequest {
    pub(crate) connection: ConnectionId,
    pub(crate) add: Vec<SignInAnswer>,
}

/// The answer of `add_accounts`: each account created or reopened, in the order named. Empty when every account named is already held.
#[derive(Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct AddedAccounts {
    pub(crate) accounts: Vec<AccountId>,
}

/// The request of `sign_in` and `cancel_sign_in`: the sign-in, by its identifier.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SignInRequest {
    pub(crate) id: SignInId,
}

/// The request of `answer_sign_in`: for each new account that matches a closed one, whether it is one of them.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct AnswerSignInRequest {
    pub(crate) id: SignInId,
    pub(crate) answers: Vec<SignInAnswer>,
}

/// One answer: the new account, by Plaid's identifier, and the closed account it is, or none when it is a new account.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SignInAnswer {
    pub(crate) provider_account: String,
    #[serde(default)]
    pub(crate) same_as: Option<AccountId>,
}

/// The answer of `connect_bank`: the sign-in and the address the owner opens to sign in. The address is shown to the owner only.
#[derive(Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct SignInStarted {
    pub(crate) id: SignInId,
    #[serde(serialize_with = "crate::secret::send")]
    pub(crate) url: Secret,
    pub(crate) expires_at: Timestamp,
    pub(crate) state: SignInState,
}

impl From<SignIn> for SignInStarted {
    fn from(session: SignIn) -> Self {
        Self {
            id: session.id,
            url: session.url,
            expires_at: session.expires_at,
            state: session.state,
        }
    }
}

/// The answer of `sign_in`: where the sign-in stands, its questions while it is answering, and the connection it made once finished.
#[derive(Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct SignInView {
    pub(crate) id: SignInId,
    pub(crate) state: SignInState,
    #[serde(serialize_with = "crate::secret::send")]
    pub(crate) url: Secret,
    pub(crate) expires_at: Timestamp,
    pub(crate) questions: Vec<Question>,
    pub(crate) connection: Option<ConnectionId>,
}

/// One account the new connection supplies, and the closed accounts of the same institution with the same last four digits. Each one with matches needs an answer.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct Question {
    pub(crate) provider_account: String,
    pub(crate) name: String,
    pub(crate) institution: Option<String>,
    pub(crate) last_four: Option<String>,
    pub(crate) matches: Vec<Account>,
}

/// The answer of `cancel_sign_in`.
#[derive(Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct SignInCancelled {
    pub(crate) id: SignInId,
    pub(crate) state: SignInState,
}

/// Starts a sign-in on Plaid's hosted page that connects a new bank, asking for 730 days of history, and has the server watch it. An open connect sign-in is returned as it is, so a command run again resumes it; an open repair is refused. An owner command.
pub(crate) async fn connect_bank(
    database: &Database,
    caller: Caller,
    _request: ConnectBankRequest,
    bank: &Bank,
    sign_ins: &SignIns,
    now: Timestamp,
) -> Result<SignInStarted, OpError> {
    owner_only(&caller)?;
    let client = bank.client().ok_or(OpError::PlaidKeysMissing)?;
    let open = database
        .read(|reader| reader.open_sign_in())
        .await
        .map_err(gone)??;
    if let Some(open) = open {
        return resumed(open);
    }
    let session = client
        .create_session(SessionKind::Connect, now)
        .await
        .map_err(|error| plaid_failure(error, "connect_bank"))?;
    let new = NewSignIn {
        kind: SignInKind::Connect,
        link_token: session.link_token,
        url: session.url,
        expires_at: session.expires_at,
        now,
    };
    let (stored, made) = database.start_sign_in(new).await.map_err(gone)??;
    if !made {
        // Another command opened a sign-in meanwhile; the session just made at Plaid is left to expire.
        return resumed(stored);
    }
    sign_ins.watch(stored.clone());
    Ok(stored.into())
}

/// The open sign-in a connect resumes: a connect, never a repair.
fn resumed(open: SignIn) -> Result<SignInStarted, OpError> {
    match open.kind {
        SignInKind::Connect => Ok(open.into()),
        SignInKind::Repair(_) => Err(OpError::SignInWaiting { id: open.id }),
    }
}

/// Starts a sign-in on Plaid's hosted page that repairs `request.connection` in Plaid's update mode, from its stored access token, and has the server watch it (ADR-0013 decision 6). No exchange takes place, the stored token is kept, and no connection is made. An open repair of the same connection is returned as it is, so a command run again resumes it; any other open sign-in is refused. A removed connection, or one Plaid no longer knows, is not repaired. An owner command.
pub(crate) async fn repair_connection(
    database: &Database,
    caller: Caller,
    request: RepairConnectionRequest,
    bank: &Bank,
    sign_ins: &SignIns,
    now: Timestamp,
) -> Result<SignInStarted, OpError> {
    owner_only(&caller)?;
    let connection = request.connection;
    let held = token(database, connection).await?;
    if held.removed {
        return Err(OpError::ConnectionRemoved);
    }
    let client = bank.client().ok_or(OpError::PlaidKeysMissing)?;
    let open = database
        .read(|reader| reader.open_sign_in())
        .await
        .map_err(gone)??;
    if let Some(open) = open {
        return repair_resumed(open, connection);
    }
    let session = match client
        .create_session(
            SessionKind::Repair {
                access_token: &held.access_token,
            },
            now,
        )
        .await
    {
        Ok(session) => session,
        // Plaid no longer knows it; the next sync marks it removed (ADR-0013 decision 13).
        Err(PlaidError::ConnectionGone) => return Err(OpError::ConnectionRemoved),
        Err(error) => return Err(plaid_failure(error, "repair_connection")),
    };
    let new = NewSignIn {
        kind: SignInKind::Repair(connection),
        link_token: session.link_token,
        url: session.url,
        expires_at: session.expires_at,
        now,
    };
    let (stored, made) = database.start_sign_in(new).await.map_err(gone)??;
    if !made {
        // Another command opened a sign-in meanwhile; the session just made at Plaid is left to expire.
        return repair_resumed(stored, connection);
    }
    sign_ins.watch(stored.clone());
    Ok(stored.into())
}

/// The open sign-in a repair of `connection` resumes: a repair of the same connection, never another sign-in.
fn repair_resumed(open: SignIn, connection: ConnectionId) -> Result<SignInStarted, OpError> {
    if open.kind == SignInKind::Repair(connection) {
        Ok(open.into())
    } else {
        Err(OpError::SignInWaiting { id: open.id })
    }
}

/// Removes `request.connection`: Plaid's remove call first, then one owner batch that marks the connection removed at `now`, so polling it stops, ends its links to pending transactions, and closes its accounts, whose links to posted transactions stay live (ADR-0013 decision 13). A connection Plaid no longer knows is still marked removed; any other failure at Plaid changes nothing. Removing a removed connection calls nothing and changes nothing. An owner command; it cannot be undone.
pub(crate) async fn remove_connection(
    database: &Database,
    caller: Caller,
    request: RemoveConnectionRequest,
    bank: &Bank,
    now: Timestamp,
) -> Result<RemovedConnection, OpError> {
    owner_only(&caller)?;
    let connection = request.connection;
    let held = token(database, connection).await?;
    if held.removed {
        return Ok(RemovedConnection { removed: false });
    }
    let client = bank.client().ok_or(OpError::PlaidKeysMissing)?;
    match client.remove(&held.access_token).await {
        Ok(()) | Err(PlaidError::ConnectionGone) => {}
        Err(error) => return Err(plaid_failure(error, "remove_connection")),
    }
    let removed = database
        .remove_connection(connection, now)
        .await
        .map_err(gone)??;
    Ok(RemovedConnection { removed })
}

/// Lists each account Plaid reports for `connection` that the connection does not hold, with its closed matches (ADR-0013 decision 14). An owner command that changes nothing. An unknown connection is refused, and a removed one, before Plaid is called.
pub(crate) async fn new_accounts(
    database: &Database,
    caller: Caller,
    request: NewAccountsRequest,
    bank: &Bank,
) -> Result<NewAccounts, OpError> {
    owner_only(&caller)?;
    let connection = request.connection;
    let held = open_connection(database, connection).await?;
    let client = bank.client().ok_or(OpError::PlaidKeysMissing)?;
    let (accounts, _) = unheld(database, &client, connection, held, "new_accounts").await?;
    Ok(NewAccounts {
        connection,
        accounts,
    })
}

/// Adds the accounts the owner names to `connection`, each new or reopening one of its closed matches, in one owner batch that cannot be undone, and empties the connection's bookmark so the next sync reads the whole history again (ADR-0013 decision 14). An account the connection already holds, named as it is held, is skipped, so a repeat adds nothing and saves nothing. An account the bank does not report, an account named twice, a closed account that is not one of its matches, or a closed account named twice is refused, and nothing is saved.
pub(crate) async fn add_accounts(
    database: &Database,
    caller: Caller,
    request: AddAccountsRequest,
    bank: &Bank,
    now: Timestamp,
) -> Result<AddedAccounts, OpError> {
    owner_only(&caller)?;
    let connection = request.connection;
    let held = open_connection(database, connection).await?;
    if request.add.is_empty() {
        return Ok(AddedAccounts {
            accounts: Vec::new(),
        });
    }
    let client = bank.client().ok_or(OpError::PlaidKeysMissing)?;
    let (asked, owned) = unheld(database, &client, connection, held, "add_accounts").await?;
    let adding = fit_new(asked, &owned, request.add)?;
    if adding.is_empty() {
        return Ok(AddedAccounts {
            accounts: Vec::new(),
        });
    }
    let accounts = match database
        .add_accounts(connection, adding, now)
        .await
        .map_err(gone)?
    {
        Err(StorageError::SignInAnswersInvalid) => return Err(OpError::NewAccountsInvalid),
        added => added?,
    };
    Ok(AddedAccounts { accounts })
}

/// The stored connection `connection` with its access token, refused when no connection has this identifier or when it was removed.
async fn open_connection(
    database: &Database,
    connection: ConnectionId,
) -> Result<ConnectionToken, OpError> {
    let held = token(database, connection).await?;
    if held.removed {
        return Err(OpError::ConnectionRemoved);
    }
    Ok(held)
}

/// The accounts Plaid reports for `connection` that it does not hold, each with its closed matches, and the accounts it holds, by Plaid's identifier. Plaid no longer knowing the connection is refused as a removed connection.
async fn unheld(
    database: &Database,
    client: &PlaidClient,
    connection: ConnectionId,
    held: ConnectionToken,
    op: &'static str,
) -> Result<(Vec<Question>, BTreeMap<String, AccountId>), OpError> {
    let reported = match client.accounts(&held.access_token).await {
        Ok(reported) => reported,
        Err(PlaidError::ConnectionGone) => return Err(OpError::ConnectionRemoved),
        Err(error) => return Err(plaid_failure(error, op)),
    };
    if reported.item_id != held.provider_item {
        return Err(OpError::Internal(
            "Plaid reported the accounts of another connection".into(),
        ));
    }
    let owned: BTreeMap<String, AccountId> = database
        .read(move |reader| reader.connection_accounts(connection))
        .await
        .map_err(gone)??
        .into_iter()
        .collect();
    let institution = reported.institution_name;
    let asked = reported
        .accounts
        .into_iter()
        .filter(|account| !owned.contains_key(&account.account_id))
        .map(|account| Question {
            name: account_name(&account.name),
            provider_account: account.account_id,
            institution: institution.clone(),
            last_four: account.mask,
            matches: Vec::new(),
        })
        .collect();
    Ok((with_matches(database, asked).await?, owned))
}

/// The accounts an add stores, from the accounts the connection does not hold, `asked`, the accounts it holds, `owned`, and the owner's list, `add`. An account named as it is held is skipped; see [`add_accounts`] for what is refused.
fn fit_new(
    asked: Vec<Question>,
    owned: &BTreeMap<String, AccountId>,
    add: Vec<SignInAnswer>,
) -> Result<Vec<NewAccount>, OpError> {
    let mut asked: BTreeMap<String, Question> = asked
        .into_iter()
        .map(|question| (question.provider_account.clone(), question))
        .collect();
    let mut named = BTreeSet::new();
    let mut reopened = BTreeSet::new();
    let mut accounts = Vec::with_capacity(add.len());
    for answer in add {
        if !named.insert(answer.provider_account.clone()) {
            return Err(OpError::NewAccountsInvalid);
        }
        if let Some(account) = owned.get(&answer.provider_account) {
            if answer.same_as.is_some_and(|same| same != *account) {
                return Err(OpError::NewAccountsInvalid);
            }
            continue;
        }
        let question = asked
            .remove(&answer.provider_account)
            .ok_or(OpError::NewAccountsInvalid)?;
        if let Some(same) = answer.same_as {
            let fits = question.matches.iter().any(|closed| closed.id == same);
            if !fits || !reopened.insert(same) {
                return Err(OpError::NewAccountsInvalid);
            }
        }
        accounts.push(NewAccount {
            provider_account: question.provider_account,
            name: question.name,
            institution: question.institution,
            last_four: question.last_four,
            reopen: answer.same_as,
        });
    }
    Ok(accounts)
}

/// The stored access token of `connection`, and whether it was removed.
async fn token(database: &Database, connection: ConnectionId) -> Result<ConnectionToken, OpError> {
    database
        .read(move |reader| reader.connection_token(connection))
        .await
        .map_err(gone)??
        .ok_or(OpError::ConnectionNotFound)
}

/// Shows where a sign-in stands. While it is answering, its questions are read again from Plaid with the connection it holds. An owner command.
pub(crate) async fn sign_in(
    database: &Database,
    caller: Caller,
    request: SignInRequest,
    bank: &Bank,
    now: Timestamp,
) -> Result<SignInView, OpError> {
    owner_only(&caller)?;
    let mut session = read(database, request.id).await?;
    let mut asked = Vec::new();
    if session.state == SignInState::Answering {
        let client = bank.client().ok_or(OpError::PlaidKeysMissing)?;
        match questions(database, &client, request.id, now).await? {
            Some(found) => asked = found,
            None => session = read(database, request.id).await?,
        }
    }
    Ok(SignInView {
        id: session.id,
        state: session.state,
        url: session.url,
        expires_at: session.expires_at,
        questions: asked,
        connection: match session.kind {
            SignInKind::Connect => session.connection,
            SignInKind::Repair(_) => None,
        },
    })
}

/// Finishes an answering connect with the owner's answers: one owner batch that stores the connection and creates or reopens each of its accounts. Every account with a closed match needs an answer, and each closed account is named once at most. An owner command; it cannot be undone.
pub(crate) async fn answer_sign_in(
    database: &Database,
    caller: Caller,
    request: AnswerSignInRequest,
    bank: &Bank,
    now: Timestamp,
) -> Result<Connected, OpError> {
    owner_only(&caller)?;
    let session = read(database, request.id).await?;
    if session.state != SignInState::Answering {
        return Err(OpError::SignInNotWaiting {
            id: session.id,
            state: session.state,
        });
    }
    let client = bank.client().ok_or(OpError::PlaidKeysMissing)?;
    let Some(asked) = questions(database, &client, request.id, now).await? else {
        let session = read(database, request.id).await?;
        return Err(OpError::SignInNotWaiting {
            id: session.id,
            state: session.state,
        });
    };
    let accounts = fit(asked, &request.answers)?;
    Ok(database
        .finish_connect(request.id, client.environment(), accounts, now)
        .await
        .map_err(gone)??)
}

/// Cancels a waiting sign-in. An answering connect holds a connection made at Plaid, so it is answered, not cancelled. Cancelling a cancelled sign-in changes nothing. An owner command.
pub(crate) async fn cancel_sign_in(
    database: &Database,
    caller: Caller,
    request: SignInRequest,
    now: Timestamp,
) -> Result<SignInCancelled, OpError> {
    owner_only(&caller)?;
    let id = request.id;
    match database
        .end_sign_in(id, Ending::Cancelled, now)
        .await
        .map_err(gone)??
    {
        None => Err(OpError::SignInNotFound),
        Some(SignInState::Waiting | SignInState::Cancelled) => Ok(SignInCancelled {
            id,
            state: SignInState::Cancelled,
        }),
        Some(state) => Err(OpError::SignInNotWaiting { id, state }),
    }
}

/// What settling an answering connect did.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Settled {
    /// No new account matched a closed one, so the connect finished.
    Finished(Connected),
    /// Some new account matches a closed one: the owner answers.
    Asking,
    /// The sign-in is no longer answering.
    Ended,
}

/// Finishes the answering connect `id` at once when none of its new accounts matches a closed one, as the server does once a sign-in's connection is held, with no command attached.
pub(crate) async fn settle(
    database: &Database,
    client: &PlaidClient,
    id: SignInId,
    now: Timestamp,
) -> Result<Settled, OpError> {
    let Some(asked) = questions(database, client, id, now).await? else {
        return Ok(Settled::Ended);
    };
    if asked.iter().any(|question| !question.matches.is_empty()) {
        return Ok(Settled::Asking);
    }
    let accounts = fit(asked, &[])?;
    match database
        .finish_connect(id, client.environment(), accounts, now)
        .await
        .map_err(gone)?
    {
        Ok(connected) => Ok(Settled::Finished(connected)),
        // The owner's answer finished it first.
        Err(StorageError::SignInAnswersInvalid) => Ok(Settled::Ended),
        Err(error) => Err(error.into()),
    }
}

async fn read(database: &Database, id: SignInId) -> Result<SignIn, OpError> {
    database
        .read(move |reader| reader.sign_in(id))
        .await
        .map_err(gone)??
        .ok_or(OpError::SignInNotFound)
}

/// The questions of the answering connect `id`: each account of the connection it holds, read from Plaid, with its closed matches. `None` when it is not answering, or when Plaid no longer knows the connection: then the sign-in is ended as expired and the connection it held is dropped.
async fn questions(
    database: &Database,
    client: &PlaidClient,
    id: SignInId,
    now: Timestamp,
) -> Result<Option<Vec<Question>>, OpError> {
    let held = database
        .read(move |reader| reader.held_connection(id))
        .await
        .map_err(gone)??;
    let Some(held) = held else {
        return Ok(None);
    };
    let reported = match client.accounts(&held.access_token).await {
        Ok(reported) => reported,
        Err(PlaidError::ConnectionGone) => {
            database
                .end_sign_in(id, Ending::Expired, now)
                .await
                .map_err(gone)??;
            return Ok(None);
        }
        Err(error) => return Err(plaid_failure(error, "connect_bank")),
    };
    if reported.item_id != held.provider_item {
        return Err(OpError::Internal(
            "Plaid reported the accounts of another connection".into(),
        ));
    }
    let institution = reported.institution_name;
    let asked: Vec<Question> = reported
        .accounts
        .into_iter()
        .map(|account| Question {
            name: account_name(&account.name),
            provider_account: account.account_id,
            institution: institution.clone(),
            last_four: account.mask,
            matches: Vec::new(),
        })
        .collect();
    Ok(Some(with_matches(database, asked).await?))
}

/// Each of `asked` with its closed matches: the closed accounts of its institution and last four digits.
async fn with_matches(database: &Database, asked: Vec<Question>) -> Result<Vec<Question>, OpError> {
    Ok(database
        .read(move |reader| {
            asked
                .into_iter()
                .map(|mut question| {
                    question.matches = reader.closed_matches(
                        question.institution.as_deref(),
                        question.last_four.as_deref(),
                    )?;
                    Ok(question)
                })
                .collect::<Result<Vec<_>, StorageError>>()
        })
        .await
        .map_err(gone)??)
}

/// The accounts a connect stores, from its questions and the owner's answers. An answer that names no question, a question answered twice, a question with matches left unanswered, a closed account that is not one of the question's matches, or one named twice, is refused.
fn fit(asked: Vec<Question>, answers: &[SignInAnswer]) -> Result<Vec<NewAccount>, OpError> {
    let mut given = BTreeMap::new();
    for answer in answers {
        if given
            .insert(answer.provider_account.as_str(), answer.same_as)
            .is_some()
        {
            return Err(OpError::SignInAnswersInvalid);
        }
    }
    let mut reopened = BTreeSet::new();
    let mut accounts = Vec::with_capacity(asked.len());
    for question in asked {
        let reopen = match given.remove(question.provider_account.as_str()) {
            None if question.matches.is_empty() => None,
            None => return Err(OpError::SignInAnswersInvalid),
            Some(None) => None,
            Some(Some(same)) => {
                let fits = question.matches.iter().any(|closed| closed.id == same);
                if !fits || !reopened.insert(same) {
                    return Err(OpError::SignInAnswersInvalid);
                }
                Some(same)
            }
        };
        accounts.push(NewAccount {
            provider_account: question.provider_account,
            name: question.name,
            institution: question.institution,
            last_four: question.last_four,
            reopen,
        });
    }
    if !given.is_empty() {
        return Err(OpError::SignInAnswersInvalid);
    }
    Ok(accounts)
}

/// The name of an account Plaid reports, cleaned as an owner's account name is: control and invisible characters removed, the ends trimmed, and cut to 40 characters. A name with nothing left is "Bank account".
fn account_name(reported: &str) -> String {
    let kept: String = reported
        .chars()
        .filter(|c| !c.is_control() && !invisible(*c))
        .collect();
    let cut: String = kept.trim().chars().take(NAME_LIMIT).collect();
    let cut = cut.trim_end();
    if cut.is_empty() {
        UNNAMED.to_owned()
    } else {
        cut.to_owned()
    }
}

/// The error for a failed call to Plaid during the owner command `op`: unreachable when Plaid could not be reached, sent an answer the engine could not read, or failed on its side; internal otherwise, with Plaid's error code in the log.
fn plaid_failure(error: PlaidError, op: &'static str) -> OpError {
    match error {
        PlaidError::Transport(source) => {
            tracing::warn!(reason = %source, op, "Plaid could not be reached");
            OpError::PlaidUnreachable
        }
        PlaidError::Unreadable => OpError::PlaidUnreachable,
        PlaidError::Refused { status, .. } if status == 429 || status >= 500 => {
            OpError::PlaidUnreachable
        }
        other => OpError::Internal(Box::new(other)),
    }
}

#[cfg(test)]
mod tests;
