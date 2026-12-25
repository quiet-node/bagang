//! The live Sandbox runs (ADR-0013 decision 4): the engine's own Plaid client, sign-in steps, and sync against Plaid's Sandbox.
//!
//! Both tests are ignored by default. `sandbox_round_trip`, which the Sandbox workflow runs and so may the owner, covers what runs with no person present: connecting, a first sync, a pending transaction that posts, a sync after a restore, and a repair after the Sandbox resets the login; then, each in an engine of its own, a connect, a first sync, and the removal of the two connections a new owner tries first. Finishing a session on Plaid's hosted page needs a person, so its connect takes the public token from the Sandbox, and its repair ends once the session is made. `sandbox_by_hand`, which only the owner runs, finishes one sign-in and one repair on the hosted page: it shows each page's address on the standard error as `OPEN <address>`, as the connect and repair commands do, and the server's own watch of sign-ins finishes each session once the owner signs in.
//!
//! Each run reads the keys only through the key file of the data folder that `BAGANG_DATA_DIR` names, and refuses keys of any environment but the Sandbox. Its database lives in a temporary folder, so it writes nothing to the data folder. It prints one line per leg, `LEG <name> ok` or `LEG <name> fail <CODE>`, and nothing else of meaning, so no line prints a token, a key, an identifier, an amount, or bank text. The engine refuses an amount with more than two decimal places (ADR-0023 decision 24), so a first sync that refuses only amounts with a digit other than `0` past their cents passes and also prints how many, as `LEG refused_sub_cent ok N_<count>`, or, for a connection a new owner tries first, on its one line, `LEG trial_bank ok N_<count>` or `LEG trial_oauth_bank ok N_<count>`. One that skips a transaction for any other cause fails, and prints how many it skipped and each cause with its count, found again in Plaid's answers and named by fixed words only. Plaid's answers are kept in memory for that, and written, scrubbed, into the folder `BAGANG_SANDBOX_RECORD_DIR` names, which must hold nothing: by the round trip only when it names one, and by the by-hand run always, which refuses to start without one or away from a terminal. Whatever failed, the Sandbox connection a run made is removed at its end.

use super::{Claim, SignIns, Watch, store};
use crate::key_file::PlaidKeys;
use crate::ops::{
    Agent, BackupRequest, Caller, ConnectBankRequest, RepairConnectionRequest, RestoreRequest,
    SyncStatusRequest, accounts_and_sync_status, backup, connect_bank, repair_connection, restore,
    settle,
};
use crate::plaid::sandbox::{
    DYNAMIC, Fail, Held, Leg, OWNER_TRIAL, Recorder, TestLogin, accounted, by_hand_setup,
    counted_line, empty, first_sync_lines, line, open_line, sandbox_keys, sub_cent_refusals,
    unreadable_lines,
};
use crate::plaid::{
    Bank, ConnectionState, Environment, History, PlaidClient, SessionResult, Skipped,
};
use crate::secret::Secret;
use crate::storage::testing::{add_spending_category, classify, links, repair_times, transactions};
use crate::storage::{
    self, Applied, ConnectionId, DATABASE_FILE, Database, HeldConnection, KeyId, KeyKind, Opened,
    PolledConnection, SignIn, SignInId, SignInState, TransactionId,
};
use crate::sync::{Outcome, sync};
use jiff::{SignedDuration, Timestamp};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

/// The folder the owner names to keep the scrubbed answers of a local run.
const RECORD_DIR: &str = "BAGANG_SANDBOX_RECORD_DIR";

/// How long the server's watch and the legs that try again wait between their steps.
#[derive(Clone, Copy)]
struct Pace {
    /// Between the watch's checks of a sign-in, and between the test's reads of where the sign-in stands.
    watch: Duration,
    /// Between the tries of a first sync, and of the sync after a restore.
    first_sync: Duration,
    /// Between a refresh and the sync after it, inside Plaid's limit of 2 refreshes a minute for one connection.
    post: Duration,
}

/// The round trip's pace. The watch waits longer than the whole run, so the test takes each step itself.
const ROUND_TRIP: Pace = Pace {
    watch: Duration::from_secs(3600),
    first_sync: Duration::from_secs(10),
    post: Duration::from_secs(35),
};

/// The by-hand run's pace. The watch finishes each session soon after the owner signs in.
const BY_HAND: Pace = Pace {
    watch: Duration::from_secs(10),
    ..ROUND_TRIP
};

/// The first sync, and the sync after a restore, are tried this many times: 3 minutes at most at the round trip's pace.
const FIRST_SYNC_TRIES: u32 = 18;

/// A refresh and a sync are tried this many times.
const POST_TRIES: u32 = 8;

/// How long after a sign-in's address expired the watch may take to end it, before the test stops waiting.
const ENDED_WITHIN: SignedDuration = SignedDuration::from_mins(1);

#[tokio::test]
#[ignore = "calls the live Plaid Sandbox; run by the Sandbox workflow"]
async fn sandbox_round_trip() {
    let record = std::env::var_os(RECORD_DIR).map(PathBuf::from);
    let data_dir = std::env::var_os("BAGANG_DATA_DIR").map(PathBuf::from);
    let started = record
        .as_deref()
        .map(empty)
        .transpose()
        .map_err(Fail::from)
        .and_then(|_| sandbox_keys(data_dir.as_deref()))
        .and_then(|keys| Ok((Live::start(&keys, ROUND_TRIP)?, keys)));
    report(Leg::Setup, &started);
    let Ok((mut live, keys)) = started else {
        panic!("the Sandbox round trip could not start");
    };

    let mut passed = true;
    let connected = live.connect(DYNAMIC).await;
    passed &= report(Leg::Connect, &connected);
    let synced = match &connected {
        Ok(connection) => live.first_sync(*connection).await,
        Err(_) => skipped(),
    };
    print(first_sync_lines(&synced));
    passed &= synced.is_ok();
    let (posted, restored) = match (&connected, &synced) {
        (Ok(connection), Ok(_)) => live.post_then_restore(*connection).await,
        _ => (skipped(), skipped()),
    };
    passed &= report(Leg::PendingPosts, &posted);
    passed &= report(Leg::Restore, &restored);
    let repaired = match &connected {
        Ok(connection) => live.repair(*connection).await,
        Err(_) => skipped(),
    };
    passed &= report(Leg::Repair, &repaired);
    passed &= live.end(record.as_deref(), &keys).await;
    for (leg, login) in OWNER_TRIAL {
        let refused = match Live::start(&keys, ROUND_TRIP) {
            Ok(mut live) => live.trial(login).await,
            Err(fail) => Err(fail),
        };
        print([counted_line(leg, &refused)]);
        passed &= refused.is_ok();
    }
    assert!(passed, "a leg of the Sandbox round trip failed");
}

#[tokio::test]
#[ignore = "needs a person on Plaid's hosted page; the owner runs it"]
async fn sandbox_by_hand() {
    let record = std::env::var_os(RECORD_DIR).map(PathBuf::from);
    let data_dir = std::env::var_os("BAGANG_DATA_DIR").map(PathBuf::from);
    let started = by_hand_setup(std::io::stdin().is_terminal(), record).and_then(|record| {
        let keys = sandbox_keys(data_dir.as_deref())?;
        Ok((Live::start(&keys, BY_HAND)?, keys, record))
    });
    report(Leg::Setup, &started);
    let Ok((mut live, keys, record)) = started else {
        panic!("the by-hand Sandbox run could not start");
    };

    let mut passed = true;
    let connected = live.connect_by_hand().await;
    passed &= report(Leg::SignInByHand, &connected);
    let repaired = match &connected {
        Ok(connection) => live.repair_by_hand(*connection).await,
        Err(_) => skipped(),
    };
    passed &= report(Leg::RepairByHand, &repaired);
    passed &= live.end(Some(&record), &keys).await;
    assert!(passed, "a leg of the by-hand Sandbox run failed");
}

/// Prints the line of `leg` and returns whether the leg passed.
fn report<T>(leg: Leg, result: &Result<T, Fail>) -> bool {
    print([line(leg, result)]);
    result.is_ok()
}

/// Prints `lines` straight to the standard output, which the test harness does not capture, each on a line of its own after the harness's `test ... ` text.
fn print(lines: impl IntoIterator<Item = String>) {
    let mut out = std::io::stdout().lock();
    // A line that cannot be printed changes nothing: the leg's own result still decides the run.
    for line in lines {
        let _ = writeln!(out, "\n{line}");
    }
    let _ = out.flush();
}

/// Shows the owner a hosted page's address: `OPEN <address>`, straight to the standard error, the channel the connect and repair commands print an address on, which the test harness does not capture.
fn open_on_stderr(url: &Secret) {
    let mut err = std::io::stderr().lock();
    // A line that cannot be printed leaves the session unfinished, so its leg fails.
    let _ = writeln!(err, "\n{}", open_line(url)).and_then(|()| err.flush());
}

fn skipped<T>() -> Result<T, Fail> {
    Err(Fail::new("SKIPPED"))
}

/// The transactions `synced` skipped as unreadable, when each is refused for a sub-cent amount. Otherwise prints how many it skipped and each cause the pages show with its count, 8 causes at most in sorted order, and returns why it failed. Each line is a failed leg's, so the Sandbox workflow prints it, and holds fixed words and counts only.
fn vetted(synced: &Synced) -> Result<usize, Fail> {
    let count = synced.skipped.unreadable;
    sub_cent_refusals(count, &synced.held.causes)
        .inspect_err(|_| print(unreadable_lines(count, &synced.held.causes)))
}

/// Compares what is counted after a restore with what was counted `before` it, each as sorted identifiers with their amounts. The codes say which way it is wrong and name nothing.
fn counted_once(before: &[(String, i64)], after: &[(String, i64)]) -> Result<(), Fail> {
    if before == after {
        return Ok(());
    }
    let still: BTreeSet<&String> = after.iter().map(|(identifier, _)| identifier).collect();
    let code = if before
        .iter()
        .any(|(identifier, _)| !still.contains(identifier))
    {
        "PURCHASE_LOST"
    } else if after.len() > before.len() {
        "COUNTED_TWICE"
    } else {
        "AMOUNT_CHANGED"
    };
    Err(Fail::new(code))
}

/// One sync's report, and what Plaid's pages for it held.
struct Synced {
    applied: Applied,
    skipped: Skipped,
    history: History,
    held: Held,
}

/// One run's engine: a new database in a temporary folder, the Sandbox client, the answers it receives, and the server's watch of sign-ins.
struct Live {
    dir: tempfile::TempDir,
    path: PathBuf,
    database: Arc<Database>,
    bank: Arc<Bank>,
    client: Arc<PlaidClient>,
    /// Every answer the client receives, in memory, written to disk only into a record folder the run names.
    recorder: Arc<Recorder>,
    sign_ins: SignIns,
    pace: Pace,
    /// Shows the owner a hosted page's address.
    open: fn(&Secret),
    /// The Sandbox connection's access token once the round trip exchanged it, so the connection is removed at the end whatever failed.
    access_token: Option<Secret>,
    /// The by-hand connect's sign-in, so the connection the server's watch makes from it is removed at the end whatever failed.
    connecting: Option<SignInId>,
}

impl Live {
    fn start(keys: &PlaidKeys, pace: Pace) -> Result<Self, Fail> {
        let client = PlaidClient::new(
            Environment::Sandbox,
            None,
            keys.client_id.clone(),
            keys.secret.clone(),
        )?;
        Self::with(client, pace, open_on_stderr)
    }

    /// A run's engine around `client`, which keeps every answer it receives, at `pace`, showing each hosted page's address with `open`.
    fn with(client: PlaidClient, pace: Pace, open: fn(&Secret)) -> Result<Self, Fail> {
        let dir = tempfile::tempdir().map_err(|_| Fail::new("NO_TEMPORARY_FOLDER"))?;
        let path = dir.path().join(DATABASE_FILE);
        let Ok(Opened::Ready(database)) = storage::open(&path) else {
            return Err(Fail::new("DATABASE_NOT_OPENED"));
        };
        let database = Arc::new(database);
        let recorder = Arc::new(Recorder::default());
        let client = client.recording(Arc::clone(&recorder));
        let bank = Arc::new(Bank::new(Some(client)));
        let client = bank.client().ok_or_else(|| Fail::new("NO_CLIENT"))?;
        let sign_ins = SignIns::new(Arc::clone(&database), Arc::clone(&bank), pace.watch);
        Ok(Self {
            dir,
            path,
            database,
            bank,
            client,
            recorder,
            sign_ins,
            pace,
            open,
            access_token: None,
            connecting: None,
        })
    }

    /// Connect: the real `connect_bank` makes a hosted sign-in session, which reads as waiting. The Sandbox then gives the public token a person's sign-in would, and the server's own exchange, store, and settle finish the connect.
    async fn connect(&mut self, login: TestLogin) -> Result<ConnectionId, Fail> {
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
        let public_token = self.client.sandbox_public_token(login).await?;
        let connection = self.client.exchange(&public_token).await?;
        self.access_token = Some(connection.access_token.clone());
        let held = HeldConnection {
            access_token: connection.access_token,
            provider_item: connection.item_id,
        };
        // The server's own task holds the claim on this sign-in, so this step takes one of its own.
        let mut claim = Claim::take(&std::sync::Arc::default(), session.link_token.clone())
            .ok_or_else(|| Fail::new("NO_CLAIM"))?;
        let (environment, now) = (self.client.environment(), Timestamp::now());
        if matches!(
            store(
                &self.database,
                &self.client,
                &session,
                &mut claim,
                held,
                environment,
                now
            )
            .await,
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

    /// Sign-in by hand: the real `connect_bank` makes a hosted sign-in session and shows the owner its address. Once the owner signs in on Plaid's page, the server's own watch exchanges the public token, stores the connection, and settles it.
    async fn connect_by_hand(&mut self) -> Result<ConnectionId, Fail> {
        let started = connect_bank(
            &self.database,
            Caller::Owner,
            ConnectBankRequest {},
            &self.bank,
            &self.sign_ins,
            Timestamp::now(),
        )
        .await?;
        self.connecting = Some(started.id);
        (self.open)(&started.url);
        let session = self.until_ended(started.id).await?;
        session
            .connection
            .ok_or_else(|| Fail::new("CONNECT_NOT_FINISHED"))
    }

    /// First sync: the poll's own sync, tried until Plaid reports the whole history loaded, for 3 minutes at most. Each transaction it skips as unreadable must be refused for an amount with a digit other than `0` past its second decimal place, as ADR-0023 decision 24 requires, every transaction it reads must belong to a stored account, and some must be stored. The transactions the connection then links must be exactly those Plaid's pages held that read and are in US dollars, so none refused is stored and none that reads is lost. Returns how many it refused. A refusal Plaid marks as passing uses up a try, and is the failure printed when it ends the last one; any other failure ends the leg at once.
    async fn first_sync(&self, connection: ConnectionId) -> Result<usize, Fail> {
        let (mut stored, mut refused) = (0, 0);
        let mut read = BTreeSet::new();
        let mut ended = Fail::new("HISTORY_NOT_COMPLETE");
        for _ in 0..FIRST_SYNC_TRIES {
            match self.sync_once(connection).await {
                Ok(synced) => {
                    refused += vetted(&synced)?;
                    if synced.applied.unknown_account > 0 {
                        return Err(Fail::new("UNKNOWN_ACCOUNTS"));
                    }
                    stored += synced.applied.added;
                    read.extend(synced.held.read);
                    if synced.history == History::Complete {
                        if stored == 0 {
                            return Err(Fail::new("NO_TRANSACTIONS"));
                        }
                        accounted(&read, &self.linked(connection))?;
                        return Ok(refused);
                    }
                    ended = Fail::new("HISTORY_NOT_COMPLETE");
                }
                Err(fail) if fail.is_passing() => ended = fail,
                Err(fail) => return Err(fail),
            }
            tokio::time::sleep(self.pace.first_sync).await;
        }
        Err(ended)
    }

    /// The identifier of each transaction `connection` links, whether or not its source removed it. A link is never deleted.
    fn linked(&self, connection: ConnectionId) -> BTreeSet<String> {
        links(&self.path)
            .into_iter()
            .filter(|link| link.connection == connection)
            .map(|link| link.identifier)
            .collect()
    }

    /// Gives `category` to each pending transaction stored that is not in `followed` and that no posted transaction replaced yet, and adds it to `followed`.
    fn follow(&self, followed: &mut Vec<TransactionId>, category: i64) {
        let stored = transactions(&self.path);
        let replaced: Vec<TransactionId> = stored
            .iter()
            .filter_map(|transaction| transaction.replaced_pending)
            .collect();
        for transaction in stored {
            if transaction.state == "pending"
                && !followed.contains(&transaction.id)
                && !replaced.contains(&transaction.id)
            {
                classify(&self.path, transaction.id, category);
                followed.push(transaction.id);
            }
        }
    }

    /// A pending transaction that posts: every pending transaction stored gets a category, then a refresh and a sync run 35 seconds apart, at most 8 times, until a posted transaction replaces one of them, and each that did carries its category. A refresh makes new pending transactions, so each one a later sync stores is followed too. Plaid can send a pending transaction with an amount the engine refuses, which is never stored and so never followed: with none followed after the last try, the leg fails as `NO_READABLE_PENDING` when Plaid sent a pending transaction the engine refused, and as `NO_PENDING` when it sent none. Each transaction a sync skips as unreadable must be refused for a sub-cent amount, as in the first sync. A refusal Plaid marks as passing uses up a try, and is the failure printed when it ends the last one; any other failure ends the leg at once.
    async fn pending_posts(&self, connection: ConnectionId) -> Result<(), Fail> {
        let category = add_spending_category(&self.path, "Sandbox");
        let mut pending = Vec::new();
        self.follow(&mut pending, category);
        let token = self.polled(connection).await?.access_token;
        let mut ended = Fail::new("NOTHING_POSTED");
        for _ in 0..POST_TRIES {
            let refreshed = match self
                .client
                .refresh_transactions(&token)
                .await
                .map_err(Fail::from)
            {
                Err(fail) if !fail.is_passing() => return Err(fail),
                refreshed => refreshed,
            };
            // The wait follows every refresh, even one refused as passing, so the next stays inside Plaid's limit.
            tokio::time::sleep(self.pace.post).await;
            let tried = match refreshed {
                Ok(()) => self.sync_once(connection).await,
                Err(fail) => Err(fail),
            };
            match tried {
                Ok(synced) => {
                    vetted(&synced)?;
                    ended = Fail::new("NOTHING_POSTED");
                }
                Err(fail) if fail.is_passing() => {
                    ended = fail;
                    continue;
                }
                Err(fail) => return Err(fail),
            }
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
            self.follow(&mut pending, category);
        }
        if pending.is_empty() && ended.code() == "NOTHING_POSTED" {
            let code = if self.recorder.held_since(0).pending_refused > 0 {
                "NO_READABLE_PENDING"
            } else {
                "NO_PENDING"
            };
            return Err(Fail::new(code));
        }
        Err(ended)
    }

    /// The pending post and the restore, the two legs this method runs after a first sync, in their order, and the result of each; the repair leg runs after them, from the round trip itself. The backup is made before anything posts, so its bookmark is older than what the first of them stores. When nothing posted since the backup, a restore of it proves nothing, so the second is skipped.
    async fn post_then_restore(
        &self,
        connection: ConnectionId,
    ) -> (Result<(), Fail>, Result<(), Fail>) {
        let backed_up = self.back_up().await;
        let posted = self.pending_posts(connection).await;
        let restored = match (&posted, backed_up) {
            (Err(_), _) => skipped(),
            (Ok(()), Err(fail)) => Err(fail),
            (Ok(()), Ok(file)) => self.sync_after_restore(connection, file).await,
        };
        (posted, restored)
    }

    /// The folder of the run's backups, inside its temporary folder.
    fn backups(&self) -> PathBuf {
        self.dir.path().join("backups")
    }

    /// The real `backup` of the database as it is now, for a later restore. Returns its file.
    async fn back_up(&self) -> Result<PathBuf, Fail> {
        let made = backup(
            &self.database,
            Caller::Owner,
            BackupRequest {},
            &self.backups(),
            Timestamp::now(),
        )
        .await?;
        Ok(made.file)
    }

    /// Each counted transaction, as the identifier its live link gives it and its amount, sorted. One counted under two identifiers is in the list twice.
    fn counted(&self) -> Vec<(String, i64)> {
        let amounts: BTreeMap<TransactionId, i64> = transactions(&self.path)
            .into_iter()
            .filter(|transaction| transaction.counted)
            .map(|transaction| (transaction.id, transaction.amount))
            .collect();
        let mut counted: Vec<(String, i64)> = links(&self.path)
            .into_iter()
            .filter(|link| !link.removed)
            .filter_map(|link| {
                let amount = amounts.get(&link.transaction)?;
                Some((link.identifier, *amount))
            })
            .collect();
        counted.sort();
        counted
    }

    /// The identifier of each pending transaction a live link still reports.
    fn pending(&self) -> BTreeSet<String> {
        let pending: BTreeSet<TransactionId> = transactions(&self.path)
            .into_iter()
            .filter(|transaction| transaction.state == "pending")
            .map(|transaction| transaction.id)
            .collect();
        links(&self.path)
            .into_iter()
            .filter(|link| !link.removed && pending.contains(&link.transaction))
            .map(|link| link.identifier)
            .collect()
    }

    /// A sync after a restore: the real `restore` puts back `file`, the backup made before the last leg, and its older bookmark. The poll's own sync then runs until one changes nothing, 18 times at most, and what is counted must be what was counted just before the restore: the same identifiers with the same amounts, so the same total. Plaid can add purchases meanwhile, so an identifier the engine had not linked before the restore is left out, and so is one that was still pending. A purchase Plaid sends under a new identifier is a new one here, since two real purchases can be equal in everything else. Every identifier counted just before the restore must still count after it with the same amount, even when Plaid sends that purchase again under a new identifier; one that no longer counts fails the leg. So a purchase counted a second time under an identifier never seen before is not detected. Each transaction a sync skips as unreadable must be refused for a sub-cent amount, as in the first sync. A refusal Plaid marks as passing uses up a try, and is the failure printed when it ends the last one; any other failure ends the leg at once.
    async fn sync_after_restore(
        &self,
        connection: ConnectionId,
        file: PathBuf,
    ) -> Result<(), Fail> {
        let before = self.counted();
        let known = &self.linked(connection) - &self.pending();
        let request = RestoreRequest {
            file,
            lose_connections: Vec::new(),
        };
        restore(
            &self.database,
            Caller::Owner,
            request,
            self.dir.path(),
            &self.backups(),
            Timestamp::now(),
        )
        .await?;
        let mut ended = Fail::new("CHANGES_LEFT");
        for _ in 0..FIRST_SYNC_TRIES {
            match self.sync_once(connection).await {
                Ok(synced) => {
                    vetted(&synced)?;
                    if synced.applied.batch.is_none() {
                        let mut after = self.counted();
                        after.retain(|(identifier, _)| known.contains(identifier));
                        return counted_once(&before, &after);
                    }
                    ended = Fail::new("CHANGES_LEFT");
                }
                Err(fail) if fail.is_passing() => ended = fail,
                Err(fail) => return Err(fail),
            }
            tokio::time::sleep(self.pace.first_sync).await;
        }
        Err(ended)
    }

    /// Repair: the repair is forced, and the real `repair_connection` makes a hosted session from the stored token.
    async fn repair(&self, connection: ConnectionId) -> Result<(), Fail> {
        self.force_repair(connection).await?;
        if self.start_repair(connection).await?.state == SignInState::Waiting {
            Ok(())
        } else {
            Err(Fail::new("REPAIR_NOT_WAITING"))
        }
    }

    /// Repair by hand: the repair is forced, and the real `repair_connection` makes a hosted session from the stored token and shows the owner its address. Once the owner signs in again, the server's own watch finishes the repair. The connection then keeps its token, syncs, reads as healthy at Plaid, and records when it was repaired.
    async fn repair_by_hand(&self, connection: ConnectionId) -> Result<(), Fail> {
        let token = self.force_repair(connection).await?;
        let started = self.start_repair(connection).await?;
        (self.open)(&started.url);
        self.until_ended(started.id).await?;
        if self.polled(connection).await?.access_token.expose() != token.expose() {
            return Err(Fail::new("TOKEN_CHANGED"));
        }
        self.sync_once(connection).await?;
        if self.client.connection_state(&token).await?.state != ConnectionState::Healthy {
            return Err(Fail::new("STATE_NOT_HEALTHY"));
        }
        if repair_times(&self.path, connection).1.is_none() {
            return Err(Fail::new("REPAIR_NOT_FINISHED"));
        }
        Ok(())
    }

    /// Forces a repair: the Sandbox resets the login, the poll's sync is refused and records that the connection needs repair, Plaid reports the connection's state as needing repair, and so does the status an agent reads. Returns the connection's token.
    async fn force_repair(&self, connection: ConnectionId) -> Result<Secret, Fail> {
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
        if self.client.connection_state(&token).await?.state != ConnectionState::NeedsRepair {
            return Err(Fail::new("STATE_NOT_NEEDS_REPAIR"));
        }
        if !self.status_needs_repair(connection).await? {
            return Err(Fail::new("STATUS_NOT_NEEDS_REPAIR"));
        }
        Ok(token)
    }

    /// Whether `accounts_and_sync_status`, read with a read-only agent key, reports that `connection` needs repair on every account it supplies, and supplies at least one.
    async fn status_needs_repair(&self, connection: ConnectionId) -> Result<bool, Fail> {
        let reader = Caller::Agent(Agent {
            id: KeyId(1),
            name: "sandbox".to_owned(),
            kind: KeyKind::ReadOnly,
        });
        let status = accounts_and_sync_status(
            &self.database,
            reader,
            SyncStatusRequest::default(),
            true,
            jiff::Timestamp::now(),
        )
        .await?;
        let needs: Vec<bool> = status
            .accounts
            .iter()
            .filter_map(|account| account.connection.as_ref())
            .filter(|status| status.id == connection)
            .map(|status| status.needs_repair)
            .collect();
        Ok(!needs.is_empty() && needs.iter().all(|needs| *needs))
    }

    /// The real `repair_connection` of `connection`, which makes a hosted session from the stored token and has the server watch it. Returns the repair's sign-in as stored.
    async fn start_repair(&self, connection: ConnectionId) -> Result<SignIn, Fail> {
        let started = repair_connection(
            &self.database,
            Caller::Owner,
            RepairConnectionRequest { connection },
            &self.bank,
            &self.sign_ins,
            Timestamp::now(),
        )
        .await?;
        self.sign_in(started.id).await
    }

    /// Waits until the server's watch ends the sign-in `id`, and returns it once finished. Fails when it expired or was cancelled, or when the watch has not ended it a minute after its address expired.
    async fn until_ended(&self, id: SignInId) -> Result<SignIn, Fail> {
        loop {
            let session = self.sign_in(id).await?;
            match session.state {
                SignInState::Finished => return Ok(session),
                SignInState::Expired => return Err(Fail::new("SESSION_EXPIRED")),
                SignInState::Cancelled => return Err(Fail::new("SESSION_CANCELLED")),
                SignInState::Waiting | SignInState::Answering => {}
            }
            if Timestamp::now() >= session.expires_at + ENDED_WITHIN {
                return Err(Fail::new("SESSION_NOT_ENDED"));
            }
            tokio::time::sleep(self.pace.watch).await;
        }
    }

    /// The access token of the run's Sandbox connection, or none when it made none: the token the round trip exchanged, or the one the server's watch got for the by-hand sign-in, stored with its connection or held while the sign-in waits for answers. Read once the watch is stopped, so no step of it still runs. Fails when the sign-in or its token cannot be read.
    async fn token(&self) -> Result<Option<Secret>, Fail> {
        if let Some(token) = &self.access_token {
            return Ok(Some(token.clone()));
        }
        let Some(id) = self.connecting else {
            return Ok(None);
        };
        match self.sign_in(id).await?.connection {
            Some(connection) => Ok(Some(self.polled(connection).await?.access_token)),
            None => match self
                .database
                .read(move |reader| reader.held_connection(id))
                .await
            {
                Ok(Ok(held)) => Ok(held.map(|held| held.access_token)),
                _ => Err(Fail::new("HELD_CONNECTION_NOT_READ")),
            },
        }
    }

    /// What a new owner does first, as `login`: a connect, a first sync, and the removal of the connection, which is tried whatever failed before it. Returns how many transactions the sync refused for a sub-cent amount, or why the first step that failed did.
    async fn trial(&mut self, login: TestLogin) -> Result<usize, Fail> {
        let refused = match self.connect(login).await {
            Ok(connection) => self.first_sync(connection).await,
            Err(fail) => Err(fail),
        };
        let removed = self.remove().await.unwrap_or(Ok(()));
        refused.and_then(|refused| removed.map(|()| refused))
    }

    /// Stops the server's watch and removes the run's Sandbox connection. Nothing when the run made none.
    async fn remove(&self) -> Option<Result<(), Fail>> {
        self.sign_ins.stop().await;
        match self.token().await {
            Ok(None) => None,
            Ok(Some(token)) => Some(self.client.remove(&token).await.map_err(Fail::from)),
            Err(fail) => Some(Err(fail)),
        }
    }

    /// Ends a run whatever failed: stops the server's watch, removes the Sandbox connection, and writes the scrubbed recording to `record` when it names a folder. Returns whether each step passed.
    async fn end(&self, record: Option<&Path>, keys: &PlaidKeys) -> bool {
        let mut passed = true;
        if let Some(removed) = self.remove().await {
            passed &= report(Leg::Remove, &removed);
        }
        if let Some(dir) = record {
            let written = self.recorder.write(dir, &[&keys.client_id, &keys.secret]);
            passed &= report(Leg::Record, &written.map_err(Fail::from));
        }
        passed
    }

    /// Syncs `connection` once, as the poll does, and reads what this sync's own pages held. A failed sync's reason is words, so its failure is Plaid's refusal of the sync's own call when the answers kept hold one; otherwise, as after a transport failure or a page that cannot be read, the update is fetched once more to name the failure, and one that is fetched then was not saved.
    async fn sync_once(&self, connection: ConnectionId) -> Result<Synced, Fail> {
        let polled = self.polled(connection).await?;
        let (token, cursor) = (polled.access_token.clone(), polled.cursor.clone());
        let since = self.recorder.kept();
        match sync(&self.database, &self.client, polled, Timestamp::now())
            .await
            .outcome
        {
            Outcome::Synced {
                applied,
                skipped,
                history,
            } => Ok(Synced {
                applied,
                skipped,
                history,
                held: self.recorder.held_since(since),
            }),
            Outcome::Failed { .. } => Err(
                match self.recorder.refused_since(since, "/transactions/sync") {
                    Some(refused) => refused,
                    None => match self.client.fetch_changes(&token, &cursor).await {
                        Err(error) => Fail::from(error),
                        Ok(_) => Fail::new("SYNC_NOT_SAVED"),
                    },
                },
            ),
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

#[cfg(test)]
mod tests;
