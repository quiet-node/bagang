//! The server's watch over bank sign-ins (ADR-0013 decision 5, ADR-0023 decision 3): a task per open sign-in asks Plaid for its result until it finishes or its address expires, so a command that is closed does not strand a finished sign-in.
//!
//! A finished connect's public token is exchanged once, and the connection it gives is held in the sign-in until the owner's answers finish it, or at once when no new account matches a closed one. A finished repair is recorded in one owner batch, with no exchange, and its connection keeps its stored token. The server resumes the open sign-in at its start, and waits for each task to end its step at a stop.
//!
//! Plaid's result is read before the stored expiry is checked, so a sign-in the owner finished is carried on even when the check came late. A cancel does not close Plaid's page, which Plaid offers no way to do, so a cancelled connect is watched until its address expires, and the server resumes that watch at its start too. A connection the engine will not keep is removed at Plaid, so none is left there with its access token gone.

use crate::ops::{Settled, settle};
use crate::plaid::{Bank, PlaidClient, PlaidError, SessionResult};
use crate::scheduler::sources;
use crate::storage::{
    Database, Ending, HeldConnection, RepairEnd, SignIn, SignInKind, SignInState, StorageError,
};
use jiff::{SignedDuration, Timestamp};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;
use tokio::task::JoinSet;

/// How often the server asks Plaid for a sign-in's result.
pub(crate) const EVERY: Duration = Duration::from_secs(5);

/// How long past its expiry a sign-in's result is asked for while Plaid does not answer: Plaid keeps a session's result for six hours after the session ended (ADR-0013 decision 5).
const RESULT_KEPT: SignedDuration = SignedDuration::from_hours(6);

/// The tasks that watch the open sign-ins.
pub(crate) struct SignIns {
    database: Arc<Database>,
    bank: Arc<Bank>,
    every: Duration,
    tasks: Mutex<JoinSet<()>>,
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
            stopping: tokio::sync::watch::channel(false).0,
        }
    }

    /// Watches `session` in a task of its own, until it ends or the server stops.
    pub(crate) fn watch(&self, session: SignIn) {
        let database = Arc::clone(&self.database);
        let bank = Arc::clone(&self.bank);
        let (every, stopping) = (self.every, self.stopping.subscribe());
        let mut tasks = self.tasks.lock().unwrap_or_else(PoisonError::into_inner);
        // Tasks that ended are dropped, so the set holds only those still running.
        while tasks.try_join_next().is_some() {}
        tasks.spawn(watch(database, bank, session, every, stopping));
    }

    /// Watches the open sign-in, if there is one, and each cancelled connect the owner may still have finished at Plaid, as the server does at its start.
    pub(crate) async fn resume(&self) {
        if self.database.newer().is_some() {
            return;
        }
        let since = Timestamp::now() - RESULT_KEPT;
        let read = self.database.read(move |reader| {
            let mut sessions = reader.cancelled_connects(since)?;
            sessions.extend(reader.open_sign_in()?);
            Ok::<_, StorageError>(sessions)
        });
        match read.await {
            Ok(Ok(sessions)) => sessions.into_iter().for_each(|session| self.watch(session)),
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
    /// Exchanged: the connection is held in memory until it is stored, so the public token is never exchanged twice.
    Exchanged(HeldConnection),
    /// The connection is stored; the connect finishes once no answer is needed.
    Answering,
    /// The sign-in ended before its connection was stored: the connection is held in memory until Plaid removed it.
    Removing(HeldConnection),
    Done,
}

async fn watch(
    database: Arc<Database>,
    bank: Arc<Bank>,
    session: SignIn,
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
        state = step(&database, &bank, &session, state, Timestamp::now()).await;
    }
}

/// Takes one step of watching `session` at `now`, from `state`, and returns where it then stands. Every failure is logged and tried again at the next step.
async fn step(
    database: &Database,
    bank: &Bank,
    session: &SignIn,
    state: Watch,
    now: Timestamp,
) -> Watch {
    let Some(client) = bank.client() else {
        return state;
    };
    match state {
        Watch::Waiting => waiting(database, &client, session, now).await,
        Watch::Exchanged(held) => store(database, &client, session, held, now).await,
        Watch::Answering => answering(database, &client, session, now).await,
        Watch::Removing(held) => remove(&client, held).await,
        Watch::Done => Watch::Done,
    }
}

/// Plaid's error code for a public token it cannot exchange: one that expired after 30 minutes, one that is not valid, or one of another environment.
const INVALID_PUBLIC_TOKEN: &str = "INVALID_PUBLIC_TOKEN";

/// Plaid's error code for a link token it does not know or that expired.
const INVALID_LINK_TOKEN: &str = "INVALID_LINK_TOKEN";

/// Asks Plaid for the result of a waiting sign-in, and exchanges a finished connect's public token. The result is read before the expiry is checked: a sign-in Plaid reports finished is carried on past its expiry, and only one Plaid does not report finished, or whose link token Plaid refuses, ends as expired. Any other failure is asked again, until Plaid no longer keeps the result. A public token Plaid refuses ends the sign-in, as no later exchange of it can succeed.
///
/// A connect that was cancelled, or whose row a restore replaced, is asked about for as long, and its connection is removed at Plaid instead of stored.
async fn waiting(
    database: &Database,
    client: &PlaidClient,
    session: &SignIn,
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
    let public_token = match (
        client.session_result(&session.link_token).await,
        session.kind,
    ) {
        (
            Ok(SessionResult::Finished {
                public_token: Some(public_token),
            }),
            SignInKind::Connect,
        ) => public_token,
        // Update mode keeps the stored token: a public token it may carry is never exchanged.
        (Ok(SessionResult::Finished { .. }), SignInKind::Repair(_)) => {
            return repaired(database, session, now).await;
        }
        (result, _) => {
            let asked_until = match &result {
                Err(error) if !refused_as(error, INVALID_LINK_TOKEN) => {
                    session.expires_at + RESULT_KEPT
                }
                _ => session.expires_at,
            };
            let next = match result {
                Ok(_) => Watch::Waiting,
                Err(error) => failed(&error, Watch::Waiting),
            };
            return match (now >= asked_until, dropped) {
                (false, _) => next,
                (true, true) => Watch::Done,
                (true, false) => expire(database, session, now).await,
            };
        }
    };
    match client.exchange(&public_token).await {
        Ok(connection) => {
            let held = HeldConnection {
                access_token: connection.access_token,
                provider_item: connection.item_id,
            };
            if dropped {
                remove(client, held).await
            } else {
                store(database, client, session, held, now).await
            }
        }
        Err(error) if refused_as(&error, INVALID_PUBLIC_TOKEN) => {
            if dropped {
                tracing::warn!(
                    op = "connect_bank",
                    reason = INVALID_PUBLIC_TOKEN,
                    "Plaid refused the public token of a cancelled bank sign-in that was finished. The engine received no access token for it now, so it cannot remove a connection that Plaid may still hold"
                );
                Watch::Done
            } else {
                refused(database, session, now).await
            }
        }
        Err(error) => failed(&error, Watch::Waiting),
    }
}

/// Whether `error` is Plaid's refusal with the error code `refusal`.
fn refused_as(error: &PlaidError, refusal: &str) -> bool {
    matches!(error, PlaidError::Refused { code: Some(code), .. } if code.as_str() == refusal)
}

/// Ends a waiting sign-in whose address expired, and that Plaid does not report finished.
async fn expire(database: &Database, session: &SignIn, now: Timestamp) -> Watch {
    match database.end_sign_in(session.id, Ending::Expired, now).await {
        Ok(Ok(_)) => {
            tracing::info!(op = "sign_in", "a bank sign-in expired");
            Watch::Done
        }
        Ok(Err(error)) => failed(&error, Watch::Waiting),
        Err(error) => failed(&error, Watch::Waiting),
    }
}

/// Ends a connect whose public token Plaid refused: no later exchange of it can succeed. The engine never received the connection's access token, so it cannot remove a connection Plaid may have made.
async fn refused(database: &Database, session: &SignIn, now: Timestamp) -> Watch {
    match database.end_sign_in(session.id, Ending::Expired, now).await {
        Ok(Ok(_)) => {
            tracing::warn!(
                op = "connect_bank",
                reason = INVALID_PUBLIC_TOKEN,
                "Plaid refused the public token of a finished bank sign-in: it expired after the 30 minutes Plaid keeps it, it is not valid, or it belongs to another Plaid environment than the stored keys. The sign-in ended with no connection. Run bagang bank connect to try again. The engine never received an access token, so it cannot remove a connection Plaid may have made"
            );
            Watch::Done
        }
        Ok(Err(error)) => failed(&error, Watch::Waiting),
        Err(error) => failed(&error, Watch::Waiting),
    }
}

/// Finishes a repair that Plaid reports finished: one owner batch, or, when its connection was removed meanwhile, the sign-in ends as expired with no batch.
async fn repaired(database: &Database, session: &SignIn, now: Timestamp) -> Watch {
    match database.finish_repair(session.id, now).await {
        Ok(Ok(RepairEnd::Finished)) => {
            tracing::info!(op = "repair_connection", "a bank connection was repaired");
            Watch::Done
        }
        Ok(Ok(RepairEnd::NotWaiting)) => Watch::Done,
        Ok(Ok(RepairEnd::ConnectionRemoved)) => {
            match database.end_sign_in(session.id, Ending::Expired, now).await {
                Ok(Ok(_)) => {
                    tracing::warn!(
                        op = "repair_connection",
                        "a bank connection was removed while it was repaired; the repair ended"
                    );
                    Watch::Done
                }
                Ok(Err(error)) => failed(&error, Watch::Waiting),
                Err(error) => failed(&error, Watch::Waiting),
            }
        }
        Ok(Err(error)) => failed(&error, Watch::Waiting),
        Err(error) => failed(&error, Watch::Waiting),
    }
}

/// Stores the connection a finished connect gave, then settles it. A sign-in that ended meanwhile keeps no connection, so the one just made is removed at Plaid.
async fn store(
    database: &Database,
    client: &PlaidClient,
    session: &SignIn,
    held: HeldConnection,
    now: Timestamp,
) -> Watch {
    match database.sign_in_answered(session.id, held.clone()).await {
        Ok(Ok(true)) => answering(database, client, session, now).await,
        Ok(Ok(false)) => remove(client, held).await,
        Ok(Err(error)) => failed(&error, Watch::Exchanged(held)),
        Err(error) => failed(&error, Watch::Exchanged(held)),
    }
}

/// Removes at Plaid a connection the engine will not keep, so it is not left there with its access token gone. A failed removal is tried again at the next step.
async fn remove(client: &PlaidClient, held: HeldConnection) -> Watch {
    match client.remove(&held.access_token).await {
        Ok(()) | Err(PlaidError::ConnectionGone) => {
            tracing::warn!(
                op = "sign_in",
                "a bank sign-in ended before its connection was stored; the connection was removed at Plaid"
            );
            Watch::Done
        }
        Err(error) => failed(&error, Watch::Removing(held)),
    }
}

/// Finishes an answering connect when no answer is needed.
async fn answering(
    database: &Database,
    client: &PlaidClient,
    session: &SignIn,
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
        Ok(Settled::Asking | Settled::Ended) => Watch::Done,
        Err(error) => failed(&error, Watch::Answering),
    }
}

/// Logs a failed step, and returns the state to try again from.
fn failed(error: &dyn std::error::Error, state: Watch) -> Watch {
    tracing::warn!(reason = %sources(error), op = "sign_in", "a step of a bank sign-in failed; it is tried again");
    state
}

#[cfg(test)]
mod live;
#[cfg(test)]
mod tests;
