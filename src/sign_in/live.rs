//! The live Sandbox round trip (ADR-0013 decision 4): the engine's own Plaid client, sign-in steps, and sync against Plaid's Sandbox, over connecting, a first sync, a pending transaction that posts, and a repair after the Sandbox resets the login.
//!
//! The test is ignored by default; the Sandbox workflow runs it, and so may the owner. It reads the keys only through the key file of the data folder that `BAGANG_DATA_DIR` names, and refuses keys of any environment but the Sandbox. Its database lives in a temporary folder, so it writes nothing to the data folder. It prints one line per leg, `LEG <name> ok` or `LEG <name> fail <CODE>`, and nothing else of meaning, so no failure prints a token, a key, an identifier, or bank text. Finishing a session on Plaid's hosted page needs a person, so the connect takes its public token from the Sandbox, and the repair ends once its session is made. Only when `BAGANG_SANDBOX_RECORD_DIR` names a folder are Plaid's answers written there, scrubbed.

use super::{SignIns, Watch, store};
use crate::key_file::PlaidKeys;
use crate::ops::{
    Caller, ConnectBankRequest, RepairConnectionRequest, connect_bank, repair_connection, settle,
};
use crate::plaid::sandbox::{Fail, Leg, Recorder, line, sandbox_keys};
use crate::plaid::{
    Bank, ConnectionState, Environment, History, PlaidClient, SessionResult, Skipped,
};
use crate::secret::Secret;
use crate::storage::testing::{add_spending_category, classify, repair_times, transactions};
use crate::storage::{
    self, Applied, ConnectionId, DATABASE_FILE, Database, HeldConnection, Opened, PolledConnection,
    SignIn, SignInId, SignInState, TransactionId,
};
use crate::sync::{Outcome, sync};
use jiff::Timestamp;
use std::io::Write;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

/// The folder the owner names to keep the scrubbed answers of a local run.
const RECORD_DIR: &str = "BAGANG_SANDBOX_RECORD_DIR";

/// How long the server's own watch of a sign-in waits between its checks: longer than the round trip, so the test takes each step itself.
const WATCH_EVERY: Duration = Duration::from_secs(3600);

/// The first sync is tried this many times, this far apart: 3 minutes at most.
const FIRST_SYNC_TRIES: u32 = 18;
const FIRST_SYNC_WAIT: Duration = Duration::from_secs(10);

/// A refresh and a sync are tried this many times, this far apart, inside Plaid's limit of 2 refreshes a minute for one connection.
const POST_TRIES: u32 = 8;
const POST_WAIT: Duration = Duration::from_secs(35);

#[tokio::test]
#[ignore = "calls the live Plaid Sandbox; run by the Sandbox workflow"]
async fn sandbox_round_trip() {
    let record = std::env::var_os(RECORD_DIR).map(PathBuf::from);
    let recorder = record.as_ref().map(|_| Arc::new(Recorder::default()));
    let data_dir = std::env::var_os("BAGANG_DATA_DIR").map(PathBuf::from);
    let started = sandbox_keys(data_dir.as_deref())
        .and_then(|keys| Ok((Live::start(&keys, recorder.clone())?, keys)));
    report(Leg::Setup, &started);
    let Ok((mut live, keys)) = started else {
        panic!("the Sandbox round trip could not start");
    };

    let mut passed = true;
    let connected = live.connect().await;
    passed &= report(Leg::Connect, &connected);
    let synced = match &connected {
        Ok(connection) => live.first_sync(*connection).await,
        Err(_) => skipped(),
    };
    passed &= report(Leg::FirstSync, &synced);
    let posted = match (&connected, &synced) {
        (Ok(connection), Ok(())) => live.pending_posts(*connection).await,
        _ => skipped(),
    };
    passed &= report(Leg::PendingPosts, &posted);
    let repaired = match &connected {
        Ok(connection) => live.repair(*connection).await,
        Err(_) => skipped(),
    };
    passed &= report(Leg::Repair, &repaired);

    live.sign_ins.stop().await;
    if let Some(token) = &live.access_token {
        passed &= report(
            Leg::Remove,
            &live.client.remove(token).await.map_err(Fail::from),
        );
    }
    if let (Some(dir), Some(recorder)) = (record, recorder) {
        let written = recorder.write(&dir, &[&keys.client_id, &keys.secret]);
        passed &= report(Leg::Record, &written.map_err(Fail::from));
    }
    assert!(passed, "a leg of the Sandbox round trip failed");
}

/// Prints the line of `leg` straight to the standard output, which the test harness does not capture, on a line of its own after the harness's `test ... ` text, and returns whether the leg passed.
fn report<T>(leg: Leg, result: &Result<T, Fail>) -> bool {
    let mut out = std::io::stdout().lock();
    // A line that cannot be printed changes nothing: the leg's own result still decides the run.
    let _ = writeln!(out, "\n{}", line(leg, result)).and_then(|()| out.flush());
    result.is_ok()
}

fn skipped() -> Result<(), Fail> {
    Err(Fail::new("SKIPPED"))
}

/// One round trip's engine: a new database in a temporary folder, the Sandbox client, and the server's watch of sign-ins.
struct Live {
    _dir: tempfile::TempDir,
    path: PathBuf,
    database: Arc<Database>,
    bank: Arc<Bank>,
    client: Arc<PlaidClient>,
    sign_ins: SignIns,
    /// The Sandbox connection's access token once exchanged, so the connection is removed at the end whatever failed.
    access_token: Option<Secret>,
}

impl Live {
    fn start(keys: &PlaidKeys, recorder: Option<Arc<Recorder>>) -> Result<Self, Fail> {
        let mut client = PlaidClient::new(
            Environment::Sandbox,
            keys.client_id.clone(),
            keys.secret.clone(),
        )?;
        if let Some(recorder) = recorder {
            client = client.recording(recorder);
        }
        let dir = tempfile::tempdir().map_err(|_| Fail::new("NO_TEMPORARY_FOLDER"))?;
        let path = dir.path().join(DATABASE_FILE);
        let Ok(Opened::Ready(database)) = storage::open(&path) else {
            return Err(Fail::new("DATABASE_NOT_OPENED"));
        };
        let database = Arc::new(database);
        let bank = Arc::new(Bank::new(Some(client)));
        let client = bank.client().ok_or_else(|| Fail::new("NO_CLIENT"))?;
        let sign_ins = SignIns::new(Arc::clone(&database), Arc::clone(&bank), WATCH_EVERY);
        Ok(Self {
            _dir: dir,
            path,
            database,
            bank,
            client,
            sign_ins,
            access_token: None,
        })
    }

    /// Connect: the real `connect_bank` makes a hosted sign-in session, which reads as waiting. The Sandbox then gives the public token a person's sign-in would, and the server's own exchange, store, and settle finish the connect.
    async fn connect(&mut self) -> Result<ConnectionId, Fail> {
        let started = connect_bank(
            &self.database,
            Caller::Owner,
            ConnectBankRequest {},
            &self.bank,
            &self.sign_ins,
            Timestamp::now(),
        )
        .await?;
        let session = self.sign_in(started.id).await?;
        if !matches!(
            self.client.session_result(&session.link_token).await?,
            SessionResult::Waiting
        ) {
            return Err(Fail::new("SESSION_NOT_WAITING"));
        }
        let public_token = self.client.sandbox_public_token().await?;
        let connection = self.client.exchange(&public_token).await?;
        self.access_token = Some(connection.access_token.clone());
        let held = HeldConnection {
            access_token: connection.access_token,
            provider_item: connection.item_id,
        };
        let now = Timestamp::now();
        if matches!(
            store(&self.database, &self.client, &session, held, now).await,
            Watch::Answering
        ) {
            // The server settles again at its next step; settling once more here names why it failed.
            settle(&self.database, &self.client, session.id, now).await?;
        }
        let session = self.sign_in(started.id).await?;
        match (session.state, session.connection) {
            (SignInState::Finished, Some(connection)) => Ok(connection),
            _ => Err(Fail::new("CONNECT_NOT_FINISHED")),
        }
    }

    /// First sync: the poll's own sync, tried until Plaid reports the whole history loaded, for 3 minutes at most. Every transaction must be read and belong to a stored account, and some must be stored.
    async fn first_sync(&self, connection: ConnectionId) -> Result<(), Fail> {
        let mut stored = 0;
        for _ in 0..FIRST_SYNC_TRIES {
            let (applied, skipped, history) = self.sync_once(connection).await?;
            if skipped.unreadable > 0 {
                return Err(Fail::new("TRANSACTIONS_UNREADABLE"));
            }
            if applied.unknown_account > 0 {
                return Err(Fail::new("UNKNOWN_ACCOUNTS"));
            }
            stored += applied.added;
            if history == History::Complete {
                return if stored > 0 {
                    Ok(())
                } else {
                    Err(Fail::new("NO_TRANSACTIONS"))
                };
            }
            tokio::time::sleep(FIRST_SYNC_WAIT).await;
        }
        Err(Fail::new("HISTORY_NOT_COMPLETE"))
    }

    /// A pending transaction that posts: every pending transaction gets a category, then a refresh and a sync run 35 seconds apart, at most 8 times, until a posted transaction replaces one of them, and each that did carries its category.
    async fn pending_posts(&self, connection: ConnectionId) -> Result<(), Fail> {
        let category = add_spending_category(&self.path, "Sandbox");
        let pending: Vec<TransactionId> = transactions(&self.path)
            .into_iter()
            .filter(|transaction| transaction.state == "pending")
            .map(|transaction| transaction.id)
            .collect();
        if pending.is_empty() {
            return Err(Fail::new("NO_PENDING"));
        }
        for id in &pending {
            classify(&self.path, *id, category);
        }
        let token = self.polled(connection).await?.access_token;
        for _ in 0..POST_TRIES {
            self.client.refresh_transactions(&token).await?;
            tokio::time::sleep(POST_WAIT).await;
            self.sync_once(connection).await?;
            let carried: Vec<Option<i64>> = transactions(&self.path)
                .into_iter()
                .filter(|posted| {
                    posted
                        .replaced_pending
                        .is_some_and(|id| pending.contains(&id))
                })
                .map(|posted| posted.category)
                .collect();
            if !carried.is_empty() {
                return if carried.iter().all(|carried| *carried == Some(category)) {
                    Ok(())
                } else {
                    Err(Fail::new("CATEGORY_NOT_CARRIED"))
                };
            }
        }
        Err(Fail::new("NOTHING_POSTED"))
    }

    /// Repair: the Sandbox resets the login, the poll's sync is refused and records that the connection needs repair, Plaid reports the connection's state as needing repair, and the real `repair_connection` makes a hosted session from the stored token.
    async fn repair(&self, connection: ConnectionId) -> Result<(), Fail> {
        let token = self.polled(connection).await?.access_token;
        self.client.sandbox_reset_login(&token).await?;
        match self.sync_once(connection).await {
            Err(fail) if fail.code() == "ITEM_LOGIN_REQUIRED" => {}
            Err(fail) => return Err(fail),
            Ok(_) => return Err(Fail::new("SYNC_NOT_REFUSED")),
        }
        if repair_times(&self.path, connection).0.is_none() {
            return Err(Fail::new("REPAIR_NOT_RECORDED"));
        }
        if self.client.connection_state(&token).await? != ConnectionState::NeedsRepair {
            return Err(Fail::new("STATE_NOT_NEEDS_REPAIR"));
        }
        let started = repair_connection(
            &self.database,
            Caller::Owner,
            RepairConnectionRequest { connection },
            &self.bank,
            &self.sign_ins,
            Timestamp::now(),
        )
        .await?;
        if started.state == SignInState::Waiting {
            Ok(())
        } else {
            Err(Fail::new("REPAIR_NOT_WAITING"))
        }
    }

    /// Syncs `connection` once, as the poll does. A failed sync's reason is words, so the update is fetched once more to name Plaid's code.
    async fn sync_once(
        &self,
        connection: ConnectionId,
    ) -> Result<(Applied, Skipped, History), Fail> {
        let polled = self.polled(connection).await?;
        let (token, cursor) = (polled.access_token.clone(), polled.cursor.clone());
        match sync(&self.database, &self.client, polled, Timestamp::now())
            .await
            .outcome
        {
            Outcome::Synced {
                applied,
                skipped,
                history,
            } => Ok((applied, skipped, history)),
            Outcome::Failed { .. } => Err(match self.client.fetch_changes(&token, &cursor).await {
                Err(error) => Fail::from(error),
                Ok(_) => Fail::new("SYNC_NOT_SAVED"),
            }),
            Outcome::Removed => Err(Fail::new("CONNECTION_GONE")),
            Outcome::RemovedMeanwhile => Err(Fail::new("REMOVED_MEANWHILE")),
        }
    }

    async fn polled(&self, connection: ConnectionId) -> Result<PolledConnection, Fail> {
        match self
            .database
            .read(|reader| reader.connections_to_poll())
            .await
        {
            Ok(Ok(polled)) => polled
                .into_iter()
                .find(|polled| polled.id == connection)
                .ok_or_else(|| Fail::new("CONNECTION_NOT_POLLED")),
            _ => Err(Fail::new("CONNECTIONS_NOT_READ")),
        }
    }

    async fn sign_in(&self, id: SignInId) -> Result<SignIn, Fail> {
        match self.database.read(move |reader| reader.sign_in(id)).await {
            Ok(Ok(Some(session))) => Ok(session),
            _ => Err(Fail::new("SIGN_IN_NOT_READ")),
        }
    }
}
