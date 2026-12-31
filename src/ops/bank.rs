//! Connecting a bank (ADR-0013 decisions 5, 6 and 13, ADR-0023 decisions 1 to 3): the owner commands that start a sign-in on Plaid's hosted page, show where it stands, answer its questions, and cancel it; repair a connection in Plaid's update mode; remove a connection; and correct which stored account a bank's account belongs to.
//!
//! The server holds the sign-in and asks Plaid for its result (`crate::sign_in`), so a command that is closed does not strand it. A connect whose new accounts match no closed account finishes there; otherwise the owner says, for each match, whether it is the same account. A repair finishes once Plaid reports its session finished. A connect at a bank that is already connected is refused, and the first connection is read at Plaid. Finishing a connect or a repair, and removing a connection, are each one owner batch that cannot be undone (ADR-0013 decision 13).

use super::{Caller, OpError, gone, owner_only};
use crate::bank_text::invisible;
use crate::plaid::{Bank, PlaidClient, PlaidCode, PlaidError, SessionKind};
use crate::secret::Secret;
use crate::sign_in::{SignIns, TRIAL_CONNECTION_LIMIT, refused_as};
use crate::storage::{
    Account, AccountId, Actor, BankAccount, BatchId, Connected, ConnectionId, ConnectionToken,
    Database, DroppedConnection, Ending, Mode, NewAccount, NewBatch, NewSignIn, Operation,
    RemovableConnection, SignIn, SignInId, SignInKind, SignInState, StorageError,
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

/// The request of `check_remove_connection`: the connection to remove, by its identifier.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct CheckRemovalRequest {
    pub(crate) connection: ConnectionId,
}

/// The request of `remove_connection`: the connection to remove, by its identifier, and what `check_remove_connection` answered for it. A restore can give the identifier to another connection, so the identifier alone does not say what the owner confirmed.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RemoveConnectionRequest {
    pub(crate) connection: ConnectionId,
    pub(crate) shown: RemovableConnection,
}

/// The answer of `remove_connection`: false when the connection was already removed, and nothing changed.
#[derive(Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct RemovedConnection {
    pub(crate) removed: bool,
}

/// The request of `bank_accounts`: the connection to the bank, by its identifier.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct BankAccountsRequest {
    pub(crate) connection: ConnectionId,
}

/// The answer of `bank_accounts`: each account the connection reports, then each one that a removed connection of the same bank reported.
#[derive(Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct BankAccounts {
    pub(crate) accounts: Vec<BankAccount>,
}

/// The request of `correct_account`: an account of `bank_accounts`, by its connection and the provider's identifier, the stored account it belongs to, and the one it belongs to instead. Without `to`, that is a new account. When no other account of a bank belongs to `from` and no other source ever reported a transaction of it, `from` is that new account already, and nothing changes.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct CorrectAccountRequest {
    pub(crate) connection: ConnectionId,
    pub(crate) provider_account: String,
    pub(crate) from: AccountId,
    pub(crate) to: Option<AccountId>,
}

/// The answer of `correct_account`: the stored account the bank's account belongs to now, the other accounts that may have reported a purchase of `from` or of that account, and the batch, or none when nothing changed, because it belonged there already. While the bank's account behind one of `unsure` belongs to the wrong stored account too, a total can be too high.
#[derive(Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct CorrectedAccount {
    pub(crate) account: AccountId,
    pub(crate) unsure: Vec<Account>,
    pub(crate) batch: Option<BatchId>,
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
    /// The address the owner opens to sign in, while the sign-in waits for it. An ended sign-in never shows it: a sign-in finished there is not kept.
    #[serde(serialize_with = "crate::secret::send_optional")]
    pub(crate) url: Option<Secret>,
    pub(crate) expires_at: Timestamp,
    pub(crate) questions: Vec<Question>,
    pub(crate) connection: Option<ConnectionId>,
    /// Plaid's error code, when the sign-in ended because it failed at Plaid, or the engine's own code when Plaid reported a connect finished with no public token.
    pub(crate) error_code: Option<PlaidCode>,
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

/// Starts a sign-in on Plaid's hosted page that connects a new bank, asking for 730 days of history, and has the server watch it. An open connect sign-in is returned as it is, so a command run again resumes it; an open repair is refused, and so is a waiting connect whose address expired, until the server ended it. `now` is the time of the call; a wait for keys being checked or a restore is added to it. Dropping the future lets go of the turn before a sign-in being stored is stored, so the server runs it in a task of its own. An owner command.
pub(crate) async fn connect_bank(
    database: &Database,
    caller: Caller,
    _request: ConnectBankRequest,
    bank: &Bank,
    sign_ins: &SignIns,
    now: Timestamp,
) -> Result<SignInStarted, OpError> {
    owner_only(&caller)?;
    let asked = std::time::Instant::now();
    // Held until the sign-in is stored, so keys of another environment are not stored meanwhile.
    let _turn = database.environment_turn().await;
    // The turn can take as long as a check of keys at Plaid, and an address can expire meanwhile.
    let now = now + asked.elapsed();
    let client = bank.client().ok_or(OpError::PlaidKeysMissing)?;
    let open = database
        .read(|reader| reader.open_sign_in())
        .await
        .map_err(gone)??;
    if let Some(open) = open {
        return resumed(open, SignInKind::Connect, now);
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
        return resumed(stored, SignInKind::Connect, now);
    }
    sign_ins.watch(stored.clone());
    Ok(stored.into())
}

/// The open sign-in a command for `kind` resumes at `now`: one of the same kind, never another sign-in, and never one still waiting whose address expired, as its address no longer works.
fn resumed(open: SignIn, kind: SignInKind, now: Timestamp) -> Result<SignInStarted, OpError> {
    let stands = OpenSignIn::of(&open, now);
    if open.kind == kind && !matches!(stands, Some(OpenSignIn::Expired(_))) {
        Ok(open.into())
    } else {
        Err(OpError::SignInWaiting {
            id: open.id,
            stands,
        })
    }
}

/// Where an open sign-in stands, which decides what the owner can do with it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OpenSignIn {
    /// It waits for the owner at its address, which the command of its kind shows again.
    Waiting(SignInKind),
    /// It waits for its result at Plaid, and its address no longer works.
    Expired(SignInKind),
    /// It holds a connection made at Plaid and waits for the owner's answers.
    Answering,
}

impl OpenSignIn {
    /// Where `session` stands at `now`, or `None` when it is no longer open.
    pub(super) fn of(session: &SignIn, now: Timestamp) -> Option<Self> {
        match session.state {
            SignInState::Waiting if session.expires_at <= now => Some(Self::Expired(session.kind)),
            SignInState::Waiting => Some(Self::Waiting(session.kind)),
            SignInState::Answering => Some(Self::Answering),
            SignInState::Finished | SignInState::Cancelled | SignInState::Expired => None,
        }
    }
}

/// Starts a sign-in on Plaid's hosted page that repairs `request.connection` in Plaid's update mode, from its stored access token, and has the server watch it (ADR-0013 decision 6). No exchange takes place, the stored token is kept, and no connection is made. An open repair of the same connection is returned as it is, so a command run again resumes it, unless its address expired; any other open sign-in is refused. A removed connection, or one Plaid no longer knows, is not repaired. `now` is the time of the call; a wait for keys being checked or a restore is added to it. Dropping the future lets go of the turn before a sign-in being stored is stored, so the server runs it in a task of its own. An owner command.
pub(crate) async fn repair_connection(
    database: &Database,
    caller: Caller,
    request: RepairConnectionRequest,
    bank: &Bank,
    sign_ins: &SignIns,
    now: Timestamp,
) -> Result<SignInStarted, OpError> {
    owner_only(&caller)?;
    let asked = std::time::Instant::now();
    // Held until the sign-in is stored, so no restore puts another connection under the identifier meanwhile.
    let _turn = database.environment_turn().await;
    let now = now + asked.elapsed();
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
        return resumed(open, SignInKind::Repair(connection), now);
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
        return resumed(stored, SignInKind::Repair(connection), now);
    }
    sign_ins.watch(stored.clone());
    Ok(stored.into())
}

/// Reads what removing `request.connection` would end, which the removal command shows before it asks. It calls nothing at Plaid and changes nothing. An owner command.
pub(crate) async fn check_remove_connection(
    database: &Database,
    caller: Caller,
    request: CheckRemovalRequest,
) -> Result<RemovableConnection, OpError> {
    owner_only(&caller)?;
    database
        .read(move |reader| reader.removable_connection(request.connection))
        .await
        .map_err(gone)??
        .ok_or(OpError::ConnectionNotFound)
}

/// Removes `request.connection`: Plaid's remove call first, then one owner batch that marks the connection removed at `now`, so polling it stops, ends its links to pending transactions, and closes its accounts, whose links to posted transactions stay live (ADR-0013 decision 13). A connection Plaid no longer knows is still marked removed; any other failure at Plaid changes nothing. Removing a removed connection calls nothing and changes nothing. An owner command; it cannot be undone. It refuses a connection that is no longer what `request.shown` says, before it calls Plaid, and marks nothing when a restore put another connection in its place during that call.
pub(crate) async fn remove_connection(
    database: &Database,
    caller: Caller,
    request: RemoveConnectionRequest,
    bank: &Bank,
    now: Timestamp,
) -> Result<RemovedConnection, OpError> {
    owner_only(&caller)?;
    let connection = request.connection;
    // Both are read in one job, which a restore waits for, so the token is that of the connection compared.
    let (stored, held) = database
        .read(move |reader| {
            Ok::<_, StorageError>((
                reader.removable_connection(connection)?,
                reader.connection_token(connection)?,
            ))
        })
        .await
        .map_err(gone)??;
    let (Some(stored), Some(held)) = (stored, held) else {
        return Err(OpError::ConnectionNotFound);
    };
    if held.removed {
        return Ok(RemovedConnection { removed: false });
    }
    if stored != request.shown {
        return Err(OpError::RemovalNotConfirmed { connection });
    }
    let client = bank.client().ok_or(OpError::PlaidKeysMissing)?;
    match client.remove(&held.access_token).await {
        Ok(()) | Err(PlaidError::ConnectionGone) => {}
        Err(error) => return Err(plaid_failure(error, "remove_connection")),
    }
    let removed = database
        .remove_item(connection, held.provider_item, now)
        .await
        .map_err(gone)??;
    Ok(RemovedConnection { removed })
}

/// Lists the accounts of a bank, each with the stored account it belongs to and the others the owner can choose with [`correct_account`]. It asks the bank nothing.
pub(crate) async fn bank_accounts(
    database: &Database,
    caller: Caller,
    request: BankAccountsRequest,
) -> Result<BankAccounts, OpError> {
    owner_only(&caller)?;
    let accounts = database
        .read(move |reader| reader.bank_accounts(request.connection))
        .await
        .map_err(gone)??;
    Ok(BankAccounts { accounts })
}

/// Makes an account of a bank belong to another stored account, or to a new one, in one owner batch, and asks the bank nothing. The owner takes it back with a second correction, not with an undo.
pub(crate) async fn correct_account(
    database: &Database,
    caller: Caller,
    request: CorrectAccountRequest,
    now: Timestamp,
) -> Result<CorrectedAccount, OpError> {
    owner_only(&caller)?;
    let batch = NewBatch {
        actor: Actor::Owner,
        operation: Operation::CorrectAccount,
        now,
    };
    let (batch, corrected) = database
        .write(batch, Mode::Save, move |journal| {
            journal.correct_account(
                request.connection,
                &request.provider_account,
                request.from,
                request.to,
            )
        })
        .await
        .map_err(gone)??;
    Ok(CorrectedAccount {
        account: corrected.account,
        unsure: corrected.unsure,
        batch,
    })
}

/// The stored access token of `connection`, and whether it was removed.
async fn token(database: &Database, connection: ConnectionId) -> Result<ConnectionToken, OpError> {
    database
        .read(move |reader| reader.connection_token(connection))
        .await
        .map_err(gone)??
        .ok_or(OpError::ConnectionNotFound)
}

/// Shows where a sign-in stands. While it is answering, its questions are read again from Plaid with the connection it holds. A connect that was refused, as its bank is already connected, is answered with that error, or with the removal of that connection when it was removed since. An owner command.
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
            Some(found) => asked = found.questions,
            None => session = read(database, request.id).await?,
        }
    }
    if let Some(connection) = session.refused_for {
        return Err(refused_for(database, connection).await);
    }
    Ok(SignInView {
        id: session.id,
        state: session.state,
        url: (session.state == SignInState::Waiting).then_some(session.url),
        expires_at: session.expires_at,
        questions: asked,
        connection: match session.kind {
            SignInKind::Connect => session.connection,
            SignInKind::Repair(_) => None,
        },
        error_code: session.error_code,
    })
}

/// Finishes an answering connect with the owner's answers: one owner batch that stores the connection and creates or reopens each of its accounts. Every account with a closed match needs an answer, and each closed account is named once at most. When the bank got a live connection since the exchange, the connect is refused as in [`sign_in`], and its connection is left for the server to remove at Plaid. An owner command; it cannot be undone.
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
        return Err(not_waiting(&session));
    }
    let client = bank.client().ok_or(OpError::PlaidKeysMissing)?;
    let Some(asked) = questions(database, &client, request.id, now).await? else {
        return Err(not_waiting(&read(database, request.id).await?));
    };
    let finished = match fit(asked.questions, &request.answers) {
        Ok(accounts) => finish(database, &client, request.id, asked.named, accounts, now).await,
        Err(error) => Err(error),
    };
    match finished {
        Ok(Finish::Connected(connected)) => Ok(connected),
        Ok(Finish::Refused(connection)) => Err(refused_for(database, connection).await),
        Err(OpError::SignInAnswersInvalid) => {
            // The sign-in can have ended while Plaid was asked about the accounts, as when the server finished it first.
            let session = read(database, request.id).await?;
            if session.state == SignInState::Answering {
                Err(OpError::SignInAnswersInvalid)
            } else {
                Err(not_waiting(&session))
            }
        }
        Err(error) => Err(error),
    }
}

/// The error of an answer to `session`, which is not answering.
fn not_waiting(session: &SignIn) -> OpError {
    OpError::SignInNotWaiting {
        id: session.id,
        state: session.state,
    }
}

/// The error of a connect refused for `connection`: that its bank is already connected, or, once `connection` is removed, that it was, as there is nothing left to repair and the bank can be connected again.
async fn refused_for(database: &Database, connection: ConnectionId) -> OpError {
    match token(database, connection).await {
        Ok(ConnectionToken { removed: true, .. }) => OpError::ConnectionRemoved,
        Ok(_) => OpError::BankAlreadyConnected { connection },
        Err(error) => error,
    }
}

/// What finishing an answering connect did.
enum Finish {
    Connected(Connected),
    /// Its bank has this live connection by now.
    Refused(ConnectionId),
}

/// Finishes the answering connect `id` with `accounts` of the bank that Plaid's answer about them identifies by `named`. When it is refused, the state of the first connection is read at Plaid, as the second sign-in can have ended it.
async fn finish(
    database: &Database,
    client: &PlaidClient,
    id: SignInId,
    named: Option<String>,
    accounts: Vec<NewAccount>,
    now: Timestamp,
) -> Result<Finish, OpError> {
    match database
        .finish_connect_at(id, client.environment(), named, accounts, now)
        .await
        .map_err(gone)?
    {
        Ok(connected) => Ok(Finish::Connected(connected)),
        Err(StorageError::BankAlreadyConnected(connection)) => {
            crate::sync::check(database, client, connection, now).await;
            Ok(Finish::Refused(connection))
        }
        Err(error) => Err(error.into()),
    }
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
    /// The bank has a live connection by now, so the connect was refused: the connection it made is still to be removed at Plaid.
    Refused(DroppedConnection),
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
    if asked
        .questions
        .iter()
        .any(|question| !question.matches.is_empty())
    {
        return Ok(Settled::Asking);
    }
    let accounts = fit(asked.questions, &[])?;
    let held = database
        .read(move |reader| reader.held_connection(id))
        .await
        .map_err(gone)??;
    let Some(held) = held else {
        return Ok(Settled::Ended);
    };
    match finish(database, client, id, asked.named, accounts, now).await {
        Ok(Finish::Connected(connected)) => Ok(Settled::Finished(connected)),
        Ok(Finish::Refused(_)) => Ok(Settled::Refused(DroppedConnection {
            access_token: held.access_token,
            environment: client.environment(),
        })),
        // The owner's answer finished it first.
        Err(OpError::SignInAnswersInvalid) => Ok(Settled::Ended),
        Err(error) => Err(error),
    }
}

async fn read(database: &Database, id: SignInId) -> Result<SignIn, OpError> {
    database
        .read(move |reader| reader.sign_in(id))
        .await
        .map_err(gone)??
        .ok_or(OpError::SignInNotFound)
}

/// What an answering connect asks the owner.
struct Asked {
    questions: Vec<Question>,
    /// Plaid's identifier for the bank, as the answer about the accounts names it.
    named: Option<String>,
}

/// The questions of the answering connect `id`: each account of the connection it holds, read from Plaid, with its closed matches. `None` when it is not answering, also when it ended before Plaid's call failed, or when Plaid no longer knows the connection: then the sign-in is ended as expired and the connection it held is dropped.
async fn questions(
    database: &Database,
    client: &PlaidClient,
    id: SignInId,
    now: Timestamp,
) -> Result<Option<Asked>, OpError> {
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
        Err(error) => {
            // A failure counts only while the sign-in is answering: the server can have finished it while Plaid was asked.
            if read(database, id).await?.state != SignInState::Answering {
                return Ok(None);
            }
            return Err(plaid_failure(error, "connect_bank"));
        }
    };
    if reported.item_id != held.provider_item {
        return Err(OpError::Internal(
            "Plaid reported the accounts of another connection".into(),
        ));
    }
    let named = reported.institution_id;
    if let Some(institution) = named.clone() {
        database
            .name_held_institution(id, client.environment(), reported.item_id, institution)
            .await
            .map_err(gone)??;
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
    let (environment, identifier) = (client.environment(), named.clone());
    let questions = database
        .read(move |reader| {
            asked
                .into_iter()
                .map(|mut question| {
                    question.matches = reader.closed_matches_at(
                        id,
                        environment,
                        identifier.clone(),
                        question.institution.as_deref(),
                        question.last_four.as_deref(),
                    )?;
                    Ok(question)
                })
                .collect::<Result<Vec<_>, StorageError>>()
        })
        .await
        .map_err(gone)??;
    Ok(Some(Asked { questions, named }))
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

/// The error for a failed call to Plaid during the owner command `op`: its own for the Trial plan's connection limit; unreachable when Plaid could not be reached, sent an answer the engine could not read, or failed on its side; internal otherwise, with Plaid's error code in the log.
fn plaid_failure(error: PlaidError, op: &'static str) -> OpError {
    match error {
        error if refused_as(&error, TRIAL_CONNECTION_LIMIT) => OpError::PlaidTrialConnectionLimit,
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
