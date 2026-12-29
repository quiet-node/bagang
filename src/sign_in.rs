//! The server's watch over bank sign-ins (ADR-0013 decision 5, ADR-0023 decision 3): a task per open sign-in asks Plaid for its result until it finishes or ends, so a command that is closed does not strand a finished sign-in.
//!
//! A finished connect's public token is exchanged once, and the connection it gives is held in the sign-in until the owner's answers finish it, or at once when no new account matches a closed one. A finished repair is recorded in one owner batch, with no exchange, and its connection keeps its stored token. The server resumes the open sign-in at its start, and waits for each task to end its step at a stop.
//!
//! A connect that finished at a bank with a live connection is refused before its exchange: its public token is never exchanged, nothing of it is stored but the refusal, and the state of that connection is read at Plaid, as the second sign-in can have ended it. Before that decision, Plaid is asked for the bank of each live connection stored without its identifier. When the bank turns out connected only as the connection is stored, the connect is refused the same way, and the connection it made is removed at Plaid.
//!
//! Plaid's result is read before the stored expiry is checked, so a sign-in the owner finished is carried on even when the check came late. A cancel does not close Plaid's page, which Plaid offers no way to do, so a cancelled connect is watched as long as an open one: until its address expires, or, while Plaid's result cannot be read, for the six hours Plaid keeps the result after that. The server resumes that watch at its start too, and after a restore. A connection the engine will not keep is removed at Plaid, with keys of the environment it was made in, and its access token is stored until then, so none is left there with its access token gone.

use crate::ops::{Settled, settle};
use crate::plaid::{Bank, Environment, PlaidClient, PlaidCode, PlaidError, SessionResult};
use crate::scheduler::sources;
use crate::secret::Secret;
use crate::storage::{
    Admission, Database, DroppedConnection, HeldConnection, RepairEnd, SignIn, SignInKind,
    SignInState, StorageError,
};
use jiff::{SignedDuration, Timestamp};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;
use tokio::task::JoinSet;

/// How often the server asks Plaid for a sign-in's result.
pub(crate) const EVERY: Duration = Duration::from_secs(5);

/// How long past its expiry a sign-in's result is asked for while Plaid does not answer: Plaid keeps a session's result for six hours after the session ended (ADR-0013, Context and decision 5).
pub(crate) const RESULT_KEPT: SignedDuration = SignedDuration::from_hours(6);

/// How long after the finish that Plaid reports a connect waits for its public token: Plaid's documentation does not say that the answer which first reports the finish holds it (ADR-0013 decision 5). Plaid's time is compared with the clock of this machine, so a clock that runs ahead shortens the wait, and one that runs behind makes it longer.
const TOKEN_GRACE: SignedDuration = SignedDuration::from_secs(30);

/// The link tokens and access tokens the running tasks work on, so no two tasks watch one sign-in or remove one connection.
#[derive(Default)]
struct Claims(Mutex<Vec<Secret>>);

/// The tokens one task works on. They are free again once it is dropped, however the task ended.
struct Claim {
    claims: Arc<Claims>,
    tokens: Vec<Secret>,
}

impl Claim {
    /// Claims `token`, unless another task works on it.
    fn take(claims: &Arc<Claims>, token: Secret) -> Option<Self> {
        let mut claim = Self {
            claims: Arc::clone(claims),
            tokens: Vec::new(),
        };
        claim.add(token).then_some(claim)
    }

    /// Claims `token` too, and returns whether it was free. A token this task already claimed stays claimed once.
    fn add(&mut self, token: Secret) -> bool {
        let mut taken = self.claims.0.lock().unwrap_or_else(PoisonError::into_inner);
        if taken.contains(&token) {
            return false;
        }
        taken.push(token.clone());
        self.tokens.push(token);
        true
    }
}

impl Drop for Claim {
    fn drop(&mut self) {
        self.claims
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|token| !self.tokens.contains(token));
    }
}

/// The tasks that watch the open sign-ins.
pub(crate) struct SignIns {
    database: Arc<Database>,
    bank: Arc<Bank>,
    every: Duration,
    tasks: Mutex<JoinSet<()>>,
    claims: Arc<Claims>,
    stopping: tokio::sync::watch::Sender<bool>,
}

impl SignIns {
    /// Watches sign-ins of `database` with the client `bank` holds, asking Plaid every `every`.
    pub(crate) fn new(database: Arc<Database>, bank: Arc<Bank>, every: Duration) -> Self {
        Self {
            database,
            bank,
            every,
            tasks: Mutex::new(JoinSet::new()),
            claims: Arc::default(),
            stopping: tokio::sync::watch::channel(false).0,
        }
    }

    /// Watches `session` in a task of its own, until it ends or the server stops, unless a task already watches it.
    pub(crate) fn watch(&self, session: SignIn) {
        let Some(claim) = Claim::take(&self.claims, session.link_token.clone()) else {
            return;
        };
        let database = Arc::clone(&self.database);
        let bank = Arc::clone(&self.bank);
        let (every, stopping) = (self.every, self.stopping.subscribe());
        self.spawn(watch(database, bank, session, claim, every, stopping));
    }

    /// Removes `dropped` at Plaid in a task of its own, unless a task already does.
    fn remove(&self, dropped: DroppedConnection) {
        let Some(claim) = Claim::take(&self.claims, dropped.access_token.clone()) else {
            return;
        };
        let database = Arc::clone(&self.database);
        let bank = Arc::clone(&self.bank);
        let (every, stopping) = (self.every, self.stopping.subscribe());
        self.spawn(remove_kept(database, bank, dropped, claim, every, stopping));
    }

    /// Runs `task` until it ends or the server stops.
    fn spawn(&self, task: impl Future<Output = ()> + Send + 'static) {
        let mut tasks = self.tasks.lock().unwrap_or_else(PoisonError::into_inner);
        // Tasks that ended are dropped, so the set holds only those still running.
        while tasks.try_join_next().is_some() {}
        tasks.spawn(task);
    }

    /// Watches the open sign-in, if there is one, and each cancelled connect the owner may still have finished at Plaid, and removes each connection still to be removed there, as the server does at its start and after a restore. What a running task already works on is left to it.
    pub(crate) async fn resume(&self) {
        if self.database.newer().is_some() {
            return;
        }
        let since = Timestamp::now() - RESULT_KEPT;
        match self.database.settle_past(since).await {
            Ok(Ok(())) => {}
            Ok(Err(error)) => log_failed(&error),
            Err(error) => log_failed(&error),
        }
        let read = self.database.read(move |reader| {
            let mut sessions = reader.cancelled_connects(since)?;
            sessions.extend(reader.open_sign_in()?);
            Ok::<_, StorageError>((sessions, reader.connections_to_remove()?))
        });
        match read.await {
            Ok(Ok((sessions, connections))) => {
                sessions.into_iter().for_each(|session| self.watch(session));
                connections
                    .into_iter()
                    .for_each(|dropped| self.remove(dropped));
            }
            Ok(Err(error)) => {
                tracing::error!(reason = %sources(&error), op = "sign_in", "the sign-ins to watch could not be read");
            }
            Err(error) => {
                tracing::error!(reason = %error, op = "sign_in", "the sign-ins to watch could not be read");
            }
        }
    }

    /// Stops every task: each ends at its next wait, after the step it is running.
    pub(crate) async fn stop(&self) {
        self.stopping.send_replace(true);
        let mut tasks =
            std::mem::take(&mut *self.tasks.lock().unwrap_or_else(PoisonError::into_inner));
        while let Some(ended) = tasks.join_next().await {
            if let Err(error) = ended {
                tracing::error!(reason = %error, op = "sign_in", "a sign-in task ended abnormally");
            }
        }
    }
}

/// Where a watched sign-in stands in this task.
#[derive(Debug)]
enum Watch {
    /// Waiting for Plaid's result.
    Waiting,
    /// Exchanged: the connection, made in this environment, is held in memory until it is stored, so the public token is never exchanged twice.
    Exchanged(HeldConnection, Environment),
    /// The connection is stored; the connect finishes once no answer is needed.
    Answering,
    /// The sign-in ended before its connection was stored: the connection is still to be removed at Plaid.
    Removing(DroppedConnection),
    Done,
}

async fn watch(
    database: Arc<Database>,
    bank: Arc<Bank>,
    session: SignIn,
    mut claim: Claim,
    every: Duration,
    mut stopping: tokio::sync::watch::Receiver<bool>,
) {
    let mut state = match session.state {
        SignInState::Waiting | SignInState::Cancelled => Watch::Waiting,
        SignInState::Answering => Watch::Answering,
        _ => Watch::Done,
    };
    let mut checks = tokio::time::interval(every);
    checks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    while !matches!(state, Watch::Done) {
        tokio::select! {
            _ = checks.tick() => {}
            _ = stopping.wait_for(|stop| *stop) => return,
        }
        state = step(
            &database,
            &bank,
            &session,
            &mut claim,
            state,
            Timestamp::now(),
        )
        .await;
    }
}

/// Removes `dropped` at Plaid, and tries again every `every` until it is removed or the server stops. Holds its claim until then.
async fn remove_kept(
    database: Arc<Database>,
    bank: Arc<Bank>,
    dropped: DroppedConnection,
    _claim: Claim,
    every: Duration,
    mut stopping: tokio::sync::watch::Receiver<bool>,
) {
    let mut checks = tokio::time::interval(every);
    checks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            _ = checks.tick() => {}
            _ = stopping.wait_for(|stop| *stop) => return,
        }
        if let Some(client) = bank.client()
            && removed(&database, &client, &dropped).await
        {
            return;
        }
    }
}

/// Takes one step of watching `session` at `now`, from `state`, and returns where it then stands. Every failure is logged and tried again at the next step.
async fn step(
    database: &Database,
    bank: &Bank,
    session: &SignIn,
    claim: &mut Claim,
    state: Watch,
    now: Timestamp,
) -> Watch {
    let Some(client) = bank.client() else {
        return state;
    };
    match state {
        Watch::Waiting => waiting(database, &client, session, claim, now).await,
        Watch::Exchanged(held, environment) => {
            store(database, &client, session, claim, held, environment, now).await
        }
        Watch::Answering => answering(database, &client, session, claim, now).await,
        Watch::Removing(dropped) => remove(database, &client, session, claim, dropped).await,
        Watch::Done => Watch::Done,
    }
}

/// Plaid's error code for a public token it cannot exchange: one that expired after 30 minutes, one that is not valid, or one of another environment.
const INVALID_PUBLIC_TOKEN: &str = "INVALID_PUBLIC_TOKEN";

/// Plaid's error code for a link token it does not know or that expired.
const INVALID_LINK_TOKEN: &str = "INVALID_LINK_TOKEN";

/// Plaid's error code for an access token that is not valid.
const INVALID_ACCESS_TOKEN: &str = "INVALID_ACCESS_TOKEN";

/// Plaid's error code once the connections of the Trial plan are used: it adds no bank.
pub(crate) const TRIAL_CONNECTION_LIMIT: &str = "TRIAL_CONNECTION_LIMIT";

/// The engine's own error code for a connect that Plaid reports finished with no public token. It is stored and shown where Plaid's code of a failure is.
pub(crate) const NO_PUBLIC_TOKEN: &str = "NO_PUBLIC_TOKEN";

/// Asks Plaid for the result of a waiting sign-in, and exchanges a finished connect's public token. The result is read before the expiry is checked: a sign-in Plaid reports finished is carried on past its expiry, and only one Plaid does not report finished, a connect it reports finished with no public token, or one whose link token Plaid refuses, ends as expired. Any other failure is asked again, until Plaid no longer keeps the result. A public token Plaid refuses ends the sign-in, as no later exchange of it can succeed, and so does an exchange Plaid refuses because the connections of the Trial plan are used. A connect at a bank that is already connected ends with no exchange, and while the bank of a stored connection is not known because it could not be read, a connect whose result names its bank waits. A sign-in that failed at Plaid ends at once as cancelled, and so does a connect that Plaid still reports finished with no public token [`TOKEN_GRACE`] after its finish, unless the owner is trying again. When the time of the finish cannot be read, it waits until its address expires.
///
/// A connect that was cancelled, by the owner or by such an answer of Plaid, or whose row a restore replaced, is asked about for as long, and its connection is removed at Plaid instead of stored.
async fn waiting(
    database: &Database,
    client: &PlaidClient,
    session: &SignIn,
    claim: &mut Claim,
    now: Timestamp,
) -> Watch {
    let id = session.id;
    let stored = match database.read(move |reader| reader.sign_in(id)).await {
        // After a restore, the identifier can name another sign-in.
        Ok(Ok(stored)) => stored.filter(|stored| stored.link_token == session.link_token),
        Ok(Err(error)) => return failed(&error, Watch::Waiting),
        Err(error) => return failed(&error, Watch::Waiting),
    };
    let dropped = match stored.map(|stored| stored.state) {
        Some(SignInState::Waiting) => false,
        Some(SignInState::Cancelled) | None => true,
        Some(_) => return Watch::Done,
    };
    // A dropped repair made no connection.
    if dropped && session.kind != SignInKind::Connect {
        return Watch::Done;
    }
    if Environment::of_link_token(&session.link_token)
        .is_some_and(|made_in| made_in != client.environment())
    {
        return of_another_environment(database, session, dropped, now).await;
    }
    let (public_token, institution_id) = match (
        client.session_result(&session.link_token).await,
        session.kind,
    ) {
        (
            Ok(SessionResult::Finished {
                public_token: Some(public_token),
                institution_id,
                ..
            }),
            SignInKind::Connect,
        ) => (public_token, institution_id),
        // Update mode keeps the stored token: a public token it may carry is never exchanged.
        (Ok(SessionResult::Finished { .. }), SignInKind::Repair(_)) => {
            // The clock is read again after Plaid's answer: by the time this step began, a sync made while Plaid answered would seem to come after the repair.
            return repaired(database, session, Timestamp::now()).await;
        }
        // A connect is asked about again, as a cancelled one: the owner may still finish it on Plaid's page.
        (Ok(SessionResult::Failed { code }), _) if !dropped => {
            return failed_at_plaid(database, session, code, now).await;
        }
        (
            Ok(SessionResult::Finished {
                ended_at: Some(ended_at),
                ..
            }),
            SignInKind::Connect,
        ) if !dropped && now.duration_since(ended_at) >= TOKEN_GRACE => {
            let code = PlaidCode::parse(NO_PUBLIC_TOKEN);
            return failed_at_plaid(database, session, code, now).await;
        }
        // Finished with no public token yet, while the owner is trying again or after it was cancelled, still open on Plaid's page, failed after it was cancelled, or not read.
        (result, _) => return unfinished(database, session, result, dropped, now).await,
    };
    let environment = client.environment();
    if let Some(institution) = institution_id {
        if !crate::sync::name_banks(database, client, now).await {
            return Watch::Waiting;
        }
        match database
            .admit_connect(session, environment, institution, now)
            .await
        {
            Ok(Ok(Admission::Exchange)) => {}
            Ok(Ok(Admission::AlreadyConnected(connection))) => {
                tracing::warn!(
                    op = "connect_bank",
                    "a bank sign-in finished at a bank that is already connected, so its public token is never exchanged; the state of the first connection is read"
                );
                crate::sync::check(database, client, connection, Timestamp::now()).await;
                return Watch::Done;
            }
            Ok(Ok(Admission::OtherSignIn)) => return Watch::Waiting,
            Ok(Err(error)) => return failed(&error, Watch::Waiting),
            Err(error) => return failed(&error, Watch::Waiting),
        }
    }
    match client.exchange(&public_token).await {
        Ok(connection) => {
            let held = HeldConnection {
                access_token: connection.access_token,
                provider_item: connection.item_id,
            };
            if dropped {
                let dropped = DroppedConnection {
                    access_token: held.access_token,
                    environment,
                };
                remove(database, client, session, claim, dropped).await
            } else {
                store(database, client, session, claim, held, environment, now).await
            }
        }
        Err(error) if refused_as(&error, INVALID_PUBLIC_TOKEN) => {
            if dropped {
                tracing::warn!(
                    op = "connect_bank",
                    reason = INVALID_PUBLIC_TOKEN,
                    "Plaid refused the public token of a finished bank sign-in that was cancelled or replaced. The engine received no access token for it now, so it cannot remove a connection that Plaid may still hold"
                );
                settle_cancelled(database, session).await
            } else {
                refused(database, session, now).await
            }
        }
        Err(PlaidError::Refused {
            code: Some(code), ..
        }) if code.as_str() == TRIAL_CONNECTION_LIMIT => {
            at_trial_limit(database, session, code, now).await
        }
        Err(error) => failed(&error, Watch::Waiting),
    }
}

/// Ends a connect whose exchange Plaid refused with `code` because the connections of the Trial plan are used. A waiting one ends as cancelled with that code, and one that had ended as cancelled with an error code takes that code in its place. One cancelled with no error code, as by the owner or a restore, keeps none.
async fn at_trial_limit(
    database: &Database,
    session: &SignIn,
    code: PlaidCode,
    now: Timestamp,
) -> Watch {
    match database.refuse_exchange(session, code, now).await {
        Ok(Ok(ended)) => {
            let next = if ended {
                "The sign-in ended, and the"
            } else {
                "The"
            };
            tracing::warn!(
                op = "connect_bank",
                reason = TRIAL_CONNECTION_LIMIT,
                "the connection limit of Plaid's Trial plan is reached, so Plaid refused to exchange the public token of a bank sign-in. {next} exchange is not tried again"
            );
            Watch::Done
        }
        Ok(Err(error)) => failed(&error, Watch::Waiting),
        Err(error) => failed(&error, Watch::Waiting),
    }
}

/// Goes on waiting, without asking Plaid, for keys of the environment the sign-in was started in, until Plaid no longer keeps its result, then ends the sign-in. Plaid would refuse its link token under the stored keys as it refuses an expired one.
async fn of_another_environment(
    database: &Database,
    session: &SignIn,
    dropped: bool,
    now: Timestamp,
) -> Watch {
    tracing::warn!(
        op = "sign_in",
        "a bank sign-in was started in another Plaid environment than that of the stored keys, so Plaid is not asked about it; a connection finished on its page stays at Plaid unless keys of its environment are stored while Plaid keeps the result"
    );
    if now < session.expires_at + RESULT_KEPT {
        return Watch::Waiting;
    }
    end(database, session, dropped, now).await.0
}

/// Ends a sign-in whose time is past, or settles it when it was `dropped`. Also returns whether this ended the sign-in: settling a dropped one ends nothing.
async fn end(
    database: &Database,
    session: &SignIn,
    dropped: bool,
    now: Timestamp,
) -> (Watch, bool) {
    if dropped {
        (settle_cancelled(database, session).await, false)
    } else {
        expire(database, session, now).await
    }
}

/// Goes on waiting after `result`, which gave nothing to store, until the sign-in's time is past, then ends the sign-in, or settles it when it was `dropped`.
async fn unfinished(
    database: &Database,
    session: &SignIn,
    result: Result<SessionResult, PlaidError>,
    dropped: bool,
    now: Timestamp,
) -> Watch {
    let unread = result
        .as_ref()
        .err()
        .filter(|error| !refused_as(error, INVALID_LINK_TOKEN));
    let asked_until = match unread {
        Some(_) => session.expires_at + RESULT_KEPT,
        None => session.expires_at,
    };
    if now < asked_until {
        return match result {
            Ok(_) => Watch::Waiting,
            Err(error) => failed(&error, Watch::Waiting),
        };
    }
    let (next, ended) = end(database, session, dropped, now).await;
    if matches!(next, Watch::Done) {
        if let Some(error) = unread {
            let so = if ended { ", so the sign-in ended" } else { "" };
            tracing::warn!(
                op = "sign_in",
                reason = %sources(error),
                "Plaid's result of a bank sign-in could not be read for as long as Plaid keeps it{so}. Plaid may still hold a connection that was finished on its page"
            );
        } else if let Ok(SessionResult::Finished { .. }) = result {
            let and = if ended { ", and the sign-in ended" } else { "" };
            tracing::warn!(
                op = "connect_bank",
                "Plaid reported a bank sign-in finished with no public token, so there was no connection to store or remove{and}"
            );
        }
    }
    next
}

/// Settles a dropped connect: the engine asks Plaid nothing more about it, now or after a start.
async fn settle_cancelled(database: &Database, session: &SignIn) -> Watch {
    match database.settle_cancelled(session).await {
        Ok(Ok(())) => Watch::Done,
        Ok(Err(error)) => failed(&error, Watch::Waiting),
        Err(error) => failed(&error, Watch::Waiting),
    }
}

/// Whether `error` is Plaid's refusal with the error code `refusal`.
pub(crate) fn refused_as(error: &PlaidError, refusal: &str) -> bool {
    matches!(error, PlaidError::Refused { code: Some(code), .. } if code.as_str() == refusal)
}

/// Ends a waiting sign-in whose address expired, and that Plaid does not report finished, or reports finished with no public token. Also returns whether it ended the sign-in.
async fn expire(database: &Database, session: &SignIn, now: Timestamp) -> (Watch, bool) {
    match database.expire_sign_in(session, now).await {
        Ok(Ok(ended)) => {
            if ended {
                tracing::info!(op = "sign_in", "a bank sign-in expired");
            }
            (Watch::Done, ended)
        }
        Ok(Err(error)) => (failed(&error, Watch::Waiting), false),
        Err(error) => (failed(&error, Watch::Waiting), false),
    }
}

/// Ends a waiting sign-in that failed at Plaid as cancelled, with Plaid's error `code`, or a connect that finished there with no public token, with [`NO_PUBLIC_TOKEN`]. The next step reads what is left to do: a repair is done, and a connect is asked about as any cancelled one.
async fn failed_at_plaid(
    database: &Database,
    session: &SignIn,
    code: Option<PlaidCode>,
    now: Timestamp,
) -> Watch {
    let reason = code
        .as_ref()
        .map_or("no readable error code", PlaidCode::as_str)
        .to_owned();
    match database.fail_sign_in(session, code, now).await {
        Ok(Ok(ended)) => {
            if ended {
                tracing::warn!(
                    op = "sign_in",
                    reason,
                    "a bank sign-in failed at Plaid, or finished there with no public token"
                );
            }
            Watch::Waiting
        }
        Ok(Err(error)) => failed(&error, Watch::Waiting),
        Err(error) => failed(&error, Watch::Waiting),
    }
}

/// Ends a connect whose public token Plaid refused: no later exchange of it can succeed. The engine never received the connection's access token, so it cannot remove a connection Plaid may have made.
async fn refused(database: &Database, session: &SignIn, now: Timestamp) -> Watch {
    match database.expire_sign_in(session, now).await {
        Ok(Ok(true)) => {
            tracing::warn!(
                op = "connect_bank",
                reason = INVALID_PUBLIC_TOKEN,
                "Plaid refused the public token of a finished bank sign-in: it expired after the 30 minutes Plaid keeps it, it is not valid, or it belongs to another Plaid environment than the stored keys. The sign-in ended with no connection. Run bagang bank connect to try again. The engine never received an access token, so it cannot remove a connection Plaid may have made"
            );
            Watch::Done
        }
        Ok(Ok(false)) => {
            tracing::warn!(
                op = "connect_bank",
                reason = INVALID_PUBLIC_TOKEN,
                "Plaid refused the public token of a finished bank sign-in that was cancelled or replaced meanwhile. The engine never received an access token, so it cannot remove a connection Plaid may have made"
            );
            Watch::Done
        }
        Ok(Err(error)) => failed(&error, Watch::Waiting),
        Err(error) => failed(&error, Watch::Waiting),
    }
}

/// Finishes a repair that Plaid reports finished: one owner batch, or, when its connection was removed meanwhile, the sign-in ends as expired with no batch.
async fn repaired(database: &Database, session: &SignIn, now: Timestamp) -> Watch {
    match database.finish_repair_of(session, now).await {
        Ok(Ok(RepairEnd::Finished)) => {
            tracing::info!(op = "repair_connection", "a bank connection was repaired");
            Watch::Done
        }
        Ok(Ok(RepairEnd::NotWaiting)) => Watch::Done,
        Ok(Ok(RepairEnd::ConnectionRemoved)) => match database.expire_sign_in(session, now).await {
            Ok(Ok(ended)) => {
                if ended {
                    tracing::warn!(
                        op = "repair_connection",
                        "a bank connection was removed while it was repaired; the repair ended"
                    );
                }
                Watch::Done
            }
            Ok(Err(error)) => failed(&error, Watch::Waiting),
            Err(error) => failed(&error, Watch::Waiting),
        },
        Ok(Err(error)) => failed(&error, Watch::Waiting),
        Err(error) => failed(&error, Watch::Waiting),
    }
}

/// Stores the connection a finished connect gave in `environment`, then settles it. A sign-in that ended meanwhile keeps no connection, so the one just made is removed at Plaid.
async fn store(
    database: &Database,
    client: &PlaidClient,
    session: &SignIn,
    claim: &mut Claim,
    held: HeldConnection,
    environment: Environment,
    now: Timestamp,
) -> Watch {
    match database.hold_connection(session, held.clone()).await {
        Ok(Ok(true)) => answering(database, client, session, claim, now).await,
        Ok(Ok(false)) => {
            let dropped = DroppedConnection {
                access_token: held.access_token,
                environment,
            };
            remove(database, client, session, claim, dropped).await
        }
        Ok(Err(error)) => failed(&error, Watch::Exchanged(held, environment)),
        Err(error) => failed(&error, Watch::Exchanged(held, environment)),
    }
}

/// Removes at Plaid a connection the engine will not keep, so it is not left there with its access token gone. The token is claimed, so a resume starts no second removal, and stored first, so a stop does not lose it, and a failed removal is tried again at the next step. A token that cannot be stored does not hold the removal back.
async fn remove(
    database: &Database,
    client: &PlaidClient,
    session: &SignIn,
    claim: &mut Claim,
    dropped: DroppedConnection,
) -> Watch {
    claim.add(dropped.access_token.clone());
    let kept = match database.drop_connection(session, dropped.clone()).await {
        Ok(kept) => kept.map_err(|error| sources(&error)),
        Err(error) => Err(error.to_string()),
    };
    if let Err(reason) = kept {
        tracing::error!(
            reason,
            op = "sign_in",
            "the access token of a bank connection to remove at Plaid could not be stored; a stop before its removal would lose it"
        );
    }
    if removed(database, client, &dropped).await {
        Watch::Done
    } else {
        Watch::Removing(dropped)
    }
}

/// Asks Plaid to remove `dropped`, then forgets its token, and returns whether nothing is left to do. A client of another environment than the connection's is never asked, as Plaid would refuse the token and it would be forgotten. A token Plaid refuses as not valid is forgotten too, as no later removal with it can succeed.
async fn removed(database: &Database, client: &PlaidClient, dropped: &DroppedConnection) -> bool {
    if client.environment() != dropped.environment {
        tracing::warn!(
            op = "sign_in",
            "a bank connection still to be removed at Plaid was made in another Plaid environment than that of the stored keys; it is removed once keys of its environment are stored"
        );
        return false;
    }
    let refused = match client.remove(&dropped.access_token).await {
        Ok(()) | Err(PlaidError::ConnectionGone) => false,
        Err(error) if refused_as(&error, INVALID_ACCESS_TOKEN) => true,
        Err(error) => {
            log_failed(&error);
            return false;
        }
    };
    match database
        .connection_removed(dropped.access_token.clone())
        .await
    {
        Ok(Ok(())) => {}
        Ok(Err(error)) => {
            log_failed(&error);
            return false;
        }
        Err(error) => {
            log_failed(&error);
            return false;
        }
    }
    if refused {
        tracing::warn!(
            op = "sign_in",
            reason = INVALID_ACCESS_TOKEN,
            "Plaid refused to remove a bank connection that was never stored: its access token is not valid. Plaid may still hold the connection, and the engine cannot remove it"
        );
    } else {
        tracing::warn!(
            op = "sign_in",
            "a bank connection was never stored; the connection was removed at Plaid"
        );
    }
    true
}

/// Finishes an answering connect when no answer is needed. One refused because its bank is connected by now has its connection removed at Plaid.
async fn answering(
    database: &Database,
    client: &PlaidClient,
    session: &SignIn,
    claim: &mut Claim,
    now: Timestamp,
) -> Watch {
    match settle(database, client, session.id, now).await {
        Ok(Settled::Finished(connected)) => {
            tracing::info!(
                op = "connect_bank",
                count = connected.accounts.len(),
                "a bank connection was stored"
            );
            Watch::Done
        }
        Ok(Settled::Refused(dropped)) => {
            tracing::warn!(
                op = "connect_bank",
                "the bank of a sign-in turned out to be already connected, so the sign-in was refused and its connection is removed at Plaid; the state of the first connection was read"
            );
            remove(database, client, session, claim, dropped).await
        }
        Ok(Settled::Asking | Settled::Ended) => Watch::Done,
        Err(error) => failed(&error, Watch::Answering),
    }
}

/// Logs a failed step, and returns the state to try again from.
fn failed(error: &dyn std::error::Error, state: Watch) -> Watch {
    log_failed(error);
    state
}

/// Logs a step that failed and is tried again.
fn log_failed(error: &dyn std::error::Error) {
    tracing::warn!(reason = %sources(error), op = "sign_in", "a step of a bank sign-in failed; it is tried again");
}

#[cfg(test)]
mod live;
#[cfg(test)]
mod tests;
