//! Sign-in sessions as stored, and the one batch that finishes a connect or a repair (ADR-0023 decisions 1 to 3, ADR-0013 decisions 5 and 6).
//!
//! A session's own rows are the engine's bookkeeping and write no batch. Finishing a connect is one owner batch that cannot be undone (ADR-0013 decision 13): the new connection, journaled without its access token, and each of its accounts, created or reopened. Finishing a repair is one owner batch too: the time of the repair, journaled on the connection, whose access token is kept.

use super::accounts::{Bank, reporters};
use super::jobs::{self, Job};
use super::journal::{self, Actor, Mode, NewBatch, Operation, Record};
use super::{Account, AccountId, ConnectionId, Database, Reader, Reply, StorageError};
use crate::bank_text::readable;
use crate::plaid::{Environment, PlaidCode};
use crate::secret::Secret;
use jiff::Timestamp;
use rusqlite::{Connection, OptionalExtension, Row, Transaction, TransactionBehavior, params};
use serde_json::json;

/// A sign-in session's identifier.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
#[serde(transparent)]
pub(crate) struct SignInId(pub(crate) i64);

/// What a sign-in session is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SignInKind {
    /// Connect a new bank.
    Connect,
    /// Repair the connection named, in Plaid's update mode.
    Repair(ConnectionId),
}

/// Where a sign-in session stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SignInState {
    /// The server asks Plaid for the result.
    Waiting,
    /// A connect session finished at Plaid, and waits for the owner to say which new account is a closed one.
    Answering,
    Finished,
    Cancelled,
    Expired,
}

impl SignInState {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Waiting => "waiting",
            Self::Answering => "answering",
            Self::Finished => "finished",
            Self::Cancelled => "cancelled",
            Self::Expired => "expired",
        }
    }

    fn parse(name: &str) -> rusqlite::Result<Self> {
        Ok(match name {
            "waiting" => Self::Waiting,
            "answering" => Self::Answering,
            "finished" => Self::Finished,
            "cancelled" => Self::Cancelled,
            "expired" => Self::Expired,
            _ => return Err(unknown("a sign-in session state")),
        })
    }
}

/// A stored sign-in session. Its `Debug` prints the link token and the address as `[redacted]`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SignIn {
    pub(crate) id: SignInId,
    pub(crate) kind: SignInKind,
    pub(crate) link_token: Secret,
    pub(crate) url: Secret,
    pub(crate) expires_at: Timestamp,
    pub(crate) state: SignInState,
    /// The connection a finished connect made, or the connection a repair repairs.
    pub(crate) connection: Option<ConnectionId>,
    /// The live connection at whose bank this connect finished, which is why it was refused. Its state is then expired.
    pub(crate) refused_for: Option<ConnectionId>,
    /// Plaid's error code, when the sign-in failed at Plaid with one the engine can keep. Its state is then cancelled.
    pub(crate) error_code: Option<PlaidCode>,
}

/// Whether a finished connect's public token is exchanged, as [`Database::admit_connect`] decides.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Admission {
    /// No live connection is at the bank: the token is exchanged.
    Exchange,
    /// The bank already has this live connection: the token is never exchanged.
    AlreadyConnected(ConnectionId),
    /// The open sign-in finished at the same bank, and its connection is not stored yet. This one was cancelled, so it waits until the open one ends: then it is refused when that made a connection, and exchanged to be removed at Plaid when it did not.
    OtherSignIn,
}

/// A sign-in session about to be stored, as Plaid created it.
#[derive(Debug)]
pub(crate) struct NewSignIn {
    pub(crate) kind: SignInKind,
    pub(crate) link_token: Secret,
    pub(crate) url: Secret,
    pub(crate) expires_at: Timestamp,
    pub(crate) now: Timestamp,
}

/// The connection a connect session holds while the owner answers: its access token and Plaid's identifier for it.
#[derive(Clone, Debug)]
pub(crate) struct HeldConnection {
    pub(crate) access_token: Secret,
    pub(crate) provider_item: String,
}

/// A connection the engine will not keep and still has to remove at Plaid, which only keys of its environment can do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DroppedConnection {
    pub(crate) access_token: Secret,
    pub(crate) environment: Environment,
}

/// One account of a new connection, as the connect stores it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct NewAccount {
    /// Plaid's identifier for the account.
    pub(crate) provider_account: String,
    /// The name, cleaned to 1 to 40 characters on one line.
    pub(crate) name: String,
    pub(crate) institution: Option<String>,
    pub(crate) last_four: Option<String>,
    /// The closed account the owner said this one is, which is reopened and joined to the new connection instead of a new account being made.
    pub(crate) reopen: Option<AccountId>,
}

/// What a finished connect stored.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct Connected {
    pub(crate) connection: ConnectionId,
    /// The connection's accounts, in the order Plaid reported them: created or reopened.
    pub(crate) accounts: Vec<AccountId>,
}

/// What finishing a repair session did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RepairEnd {
    /// The repair is journaled and the session finished.
    Finished,
    /// The session is not a waiting repair, so nothing changed.
    NotWaiting,
    /// The connection was removed while the owner signed in again, so nothing changed and the session is left open for its caller to end.
    ConnectionRemoved,
}

/// How a session ended without finishing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Ending {
    /// The owner cancelled a waiting session.
    Cancelled,
    /// A waiting session's address expired, Plaid refused a waiting connect's public token, a connect finished at a bank that is already connected, a waiting repair's connection was removed, or the connection an answering connect holds is gone at Plaid.
    Expired,
}

/// The session of one identifier, read by [`sign_in`].
const BY_ID: &str = "SELECT id, kind, provider_connection_id, link_token, url, expires_at, state, refused_for, error_code FROM sign_in_sessions WHERE id = ?1";

/// The open session, read by [`sign_in`].
const OPEN: &str = "SELECT id, kind, provider_connection_id, link_token, url, expires_at, state, refused_for, error_code FROM sign_in_sessions WHERE state IN ('waiting', 'answering')";

/// The connects cancelled by the owner or by a failure at Plaid that are not settled and whose address expires after ?1, oldest first, read by [`sign_in`].
const CANCELLED_CONNECTS: &str = "SELECT id, kind, provider_connection_id, link_token, url, expires_at, state, refused_for, error_code FROM sign_in_sessions
WHERE kind = 'connect' AND state = 'cancelled' AND settled = 0 AND expires_at > ?1 ORDER BY id";

/// Keeps a connection still to be removed at Plaid: its access token and its environment. Keeping it again changes nothing.
pub(super) const KEEP_DROPPED: &str = "INSERT INTO connections_to_remove (access_token, environment) VALUES (?1, ?2) ON CONFLICT DO NOTHING";

fn unknown(what: &str) -> rusqlite::Error {
    rusqlite::Error::InvalidColumnType(0, what.to_owned(), rusqlite::types::Type::Text)
}

fn timestamp(millisecond: i64) -> rusqlite::Result<Timestamp> {
    Timestamp::from_millisecond(millisecond).map_err(|_| unknown("a time"))
}

fn sign_in(row: &Row<'_>) -> rusqlite::Result<SignIn> {
    let connection = row.get::<_, Option<i64>>(2)?.map(ConnectionId);
    let kind = match (row.get::<_, String>(1)?.as_str(), connection) {
        ("connect", _) => SignInKind::Connect,
        ("repair", Some(connection)) => SignInKind::Repair(connection),
        _ => return Err(unknown("a sign-in session kind")),
    };
    Ok(SignIn {
        id: SignInId(row.get(0)?),
        kind,
        link_token: Secret::new(row.get(3)?),
        url: Secret::new(row.get(4)?),
        expires_at: timestamp(row.get(5)?)?,
        state: SignInState::parse(&row.get::<_, String>(6)?)?,
        connection,
        refused_for: row.get::<_, Option<i64>>(7)?.map(ConnectionId),
        error_code: row
            .get::<_, Option<String>>(8)?
            .map(|code| PlaidCode::parse(&code).ok_or_else(|| unknown("Plaid's error code")))
            .transpose()?,
    })
}

/// The open session, waiting or answering, read in `conn`.
fn open_in(conn: &rusqlite::Connection) -> Result<Option<SignIn>, StorageError> {
    Ok(conn.query_row(OPEN, [], sign_in).optional()?)
}

impl Reader<'_> {
    /// The session `id`, in any state.
    pub(crate) fn sign_in(&self, id: SignInId) -> Result<Option<SignIn>, StorageError> {
        Ok(self.conn.query_row(BY_ID, [id.0], sign_in).optional()?)
    }

    /// The open session, waiting or answering, if there is one. At most one is open.
    pub(crate) fn open_sign_in(&self) -> Result<Option<SignIn>, StorageError> {
        open_in(self.conn)
    }

    /// The connects cancelled by the owner or by a failure at Plaid that are not settled and whose address expires after `since`: the owner may still have finished them at Plaid.
    pub(crate) fn cancelled_connects(&self, since: Timestamp) -> Result<Vec<SignIn>, StorageError> {
        let mut statement = self.conn.prepare(CANCELLED_CONNECTS)?;
        let rows = statement.query_map([since.as_millisecond()], sign_in)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The Plaid environment of each connect that may still make a connection: the open one, and each of [`Reader::cancelled_connects`]. A link token that names no environment is left out.
    pub(crate) fn connect_environments(
        &self,
        since: Timestamp,
    ) -> Result<Vec<Environment>, StorageError> {
        let mut connects = self.cancelled_connects(since)?;
        connects.extend(
            self.open_sign_in()?
                .filter(|open| open.kind == SignInKind::Connect),
        );
        Ok(connects
            .iter()
            .filter_map(|connect| Environment::of_link_token(&connect.link_token))
            .collect())
    }

    /// The connections still to be removed at Plaid.
    pub(crate) fn connections_to_remove(&self) -> Result<Vec<DroppedConnection>, StorageError> {
        let mut statement = self.conn.prepare(
            "SELECT access_token, environment FROM connections_to_remove ORDER BY access_token",
        )?;
        let rows = statement.query_map([], |row| {
            Ok((row.get(0).map(Secret::new)?, row.get::<_, String>(1)?))
        })?;
        rows.map(|row| {
            let (access_token, name) = row?;
            Ok(DroppedConnection {
                access_token,
                environment: super::sync::environment(&name)?,
            })
        })
        .collect()
    }

    /// The connection an answering connect session holds.
    pub(crate) fn held_connection(
        &self,
        id: SignInId,
    ) -> Result<Option<HeldConnection>, StorageError> {
        Ok(self
            .conn
            .query_row(
                "SELECT access_token, provider_item FROM sign_in_sessions WHERE id = ?1 AND state = 'answering'",
                [id.0],
                |row| {
                    Ok(HeldConnection {
                        access_token: Secret::new(row.get(0)?),
                        provider_item: row.get(1)?,
                    })
                },
            )
            .optional()?)
    }

    /// The closed accounts that a new account of the connect `id` may be, as [`closed_accounts`] finds them. The new account is at a bank of `environment` called `institution`, which Plaid's answer about the accounts identifies by `named`, and ends in `last_four`.
    pub(crate) fn closed_matches_at(
        &self,
        id: SignInId,
        environment: Environment,
        named: Option<String>,
        institution: Option<&str>,
        last_four: Option<&str>,
    ) -> Result<Vec<Account>, StorageError> {
        let identifier: Option<Option<String>> = self
            .conn
            .query_row(
                "SELECT provider_institution FROM sign_in_sessions WHERE id = ?1",
                [id.0],
                |row| row.get(0),
            )
            .optional()?;
        let bank = sign_in_bank(environment, identifier.flatten(), named);
        closed_accounts(self.conn, &bank, institution, last_four)
    }

    /// [`Reader::closed_matches_at`] for a test in which Plaid names no other identifier than the sign-in holds.
    #[cfg(test)]
    pub(crate) fn closed_matches(
        &self,
        id: SignInId,
        environment: Environment,
        institution: Option<&str>,
        last_four: Option<&str>,
    ) -> Result<Vec<Account>, StorageError> {
        self.closed_matches_at(id, environment, None, institution, last_four)
    }
}

/// The bank of a connect: by the identifier the sign-in holds, or else by `named`, the one in Plaid's answer about the accounts. The sign-in does not hold that one while a live connection has it.
fn sign_in_bank(environment: Environment, held: Option<String>, named: Option<String>) -> Bank {
    Bank {
        environment: environment.as_str().to_owned(),
        institution: held.or(named),
        removed: false,
    }
}

/// The closed accounts of `bank` whose last four digits are `last_four`, in the order made, without one that a connection still reports. Missing last four digits match nothing.
///
/// No connection of another bank ever reported such an account, nor did connections of two banks. When no connection that reported it is surely of `bank`, because Plaid's identifier is missing on one side, its bank has the name `name`; a name with nothing to read is no name.
fn closed_accounts(
    conn: &Connection,
    bank: &Bank,
    name: Option<&str>,
    last_four: Option<&str>,
) -> Result<Vec<Account>, StorageError> {
    let mut statement = conn.prepare(
        "SELECT accounts.id, accounts.name, accounts.institution, accounts.last_four, accounts.closed
         FROM accounts LEFT JOIN provider_connections ON provider_connections.id = accounts.provider_connection_id
         WHERE accounts.closed = 1 AND accounts.last_four = ?1
             AND (accounts.provider_connection_id IS NULL OR provider_connections.removed_at IS NOT NULL)
         ORDER BY accounts.id",
    )?;
    let mut closed = statement
        .query_map(params![last_four], Account::stored)?
        .collect::<Result<Vec<_>, _>>()?;
    if closed.is_empty() {
        return Ok(closed);
    }
    let reporters = reporters(conn)?;
    closed.retain(|account| {
        let banks = reporters.get(&account.id).map_or(&[][..], Vec::as_slice);
        let named = name.is_some_and(readable) && account.institution.as_deref() == name;
        let one_bank = |reporter: &Bank| {
            reporter.may_be(bank) && banks.iter().all(|other| reporter.may_be(other))
        };
        banks.iter().all(one_bank) && (named || banks.iter().any(|reporter| reporter.is(bank)))
    });
    Ok(closed)
}

/// Runs `work` in one immediate transaction on the write connection, as engine bookkeeping with no batch.
fn keep<T: Send + 'static>(
    database: &Database,
    work: impl FnOnce(&Transaction<'_>) -> Result<T, StorageError> + Send + 'static,
) -> Reply<Result<T, StorageError>> {
    let (reply, receiver) = tokio::sync::oneshot::channel();
    database.writer.submit(Box::new(move |conn| {
        let _ = reply.send(keep_in(conn, work));
    }));
    receiver
}

/// Runs `work` in one immediate transaction on `conn`, as [`keep`] does.
fn keep_in<T>(
    conn: &mut rusqlite::Connection,
    work: impl FnOnce(&Transaction<'_>) -> Result<T, StorageError>,
) -> Result<T, StorageError> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let value = work(&tx)?;
    tx.commit()?;
    Ok(value)
}

/// Holds `held` in the waiting connect session `id` whose link token is `link_token`, and returns whether there was one. The link token is matched too, as a restore can put another session under the identifier.
fn hold(
    tx: &Transaction<'_>,
    id: SignInId,
    link_token: &Secret,
    held: &HeldConnection,
) -> Result<bool, StorageError> {
    let changed = tx.execute(
        "UPDATE sign_in_sessions SET state = 'answering', access_token = ?1, provider_item = ?2
         WHERE id = ?3 AND link_token = ?4 AND kind = 'connect' AND state = 'waiting'",
        params![
            held.access_token.expose(),
            held.provider_item,
            id.0,
            link_token.expose()
        ],
    )?;
    Ok(changed == 1)
}

/// Ends the waiting session of `id` and `link_token` as cancelled at `now`, with Plaid's error `code`. Returns false, and changes nothing, when the session is not waiting.
fn mark_failed(
    tx: &Transaction<'_>,
    id: SignInId,
    link_token: &Secret,
    code: Option<&PlaidCode>,
    now: Timestamp,
) -> Result<bool, StorageError> {
    let changed = tx.execute(
        "UPDATE sign_in_sessions SET state = 'cancelled', ended_at = ?1, error_code = ?2 WHERE id = ?3 AND link_token = ?4 AND state = 'waiting'",
        params![
            now.as_millisecond(),
            code.map(PlaidCode::as_str),
            id.0,
            link_token.expose()
        ],
    )?;
    Ok(changed == 1)
}

/// Marks the cancelled connect whose link token is `link_token` settled, if there is one. The link token alone names it, as a restore can give it another identifier.
fn mark_settled(tx: &Transaction<'_>, link_token: &Secret) -> Result<(), StorageError> {
    tx.execute(
        "UPDATE sign_in_sessions SET settled = 1 WHERE link_token = ?1 AND state = 'cancelled'",
        [link_token.expose()],
    )?;
    Ok(())
}

/// Refuses the answering connect `id` at `now` when its bank has a live connection of `environment` by now, and returns that connection: the session ends as expired, and the connection it held is kept to remove at Plaid.
fn refuse_held(
    tx: &Transaction<'_>,
    id: SignInId,
    environment: Environment,
    now: Timestamp,
) -> Result<Option<ConnectionId>, StorageError> {
    let found: Option<(i64, String)> = tx
        .query_row(
            "SELECT live.id, held.access_token FROM sign_in_sessions AS held
             JOIN provider_connections AS live ON live.provider_institution = held.provider_institution
             WHERE held.id = ?1 AND held.state = 'answering' AND live.environment = ?2 AND live.removed_at IS NULL",
            params![id.0, environment.as_str()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let Some((connection, access_token)) = found else {
        return Ok(None);
    };
    tx.execute(KEEP_DROPPED, params![access_token, environment.as_str()])?;
    tx.execute(
        "UPDATE sign_in_sessions SET state = 'expired', ended_at = ?1, refused_for = ?2, access_token = NULL, provider_item = NULL WHERE id = ?3",
        params![now.as_millisecond(), connection, id.0],
    )?;
    Ok(Some(ConnectionId(connection)))
}

impl Database {
    /// Stores `new` as a waiting session, unless a session is open: then nothing is stored, and the open one is returned with `false`. One sign-in is open at a time. A repair of a removed connection is refused with [`StorageError::ConnectionRemoved`], and of an unknown one with [`StorageError::ConnectionNotFound`], and stores nothing.
    pub(crate) fn start_sign_in(
        &self,
        new: NewSignIn,
    ) -> Reply<Result<(SignIn, bool), StorageError>> {
        keep(self, move |tx| {
            if let SignInKind::Repair(connection) = new.kind {
                let removed: Option<bool> = tx
                    .query_row(
                        "SELECT removed_at IS NOT NULL FROM provider_connections WHERE id = ?1",
                        [connection.0],
                        |row| row.get(0),
                    )
                    .optional()?;
                match removed {
                    None => return Err(StorageError::ConnectionNotFound),
                    Some(true) => return Err(StorageError::ConnectionRemoved),
                    Some(false) => {}
                }
            }
            if let Some(open) = open_in(tx)? {
                return Ok((open, false));
            }
            let (kind, connection) = match new.kind {
                SignInKind::Connect => ("connect", None),
                SignInKind::Repair(connection) => ("repair", Some(connection.0)),
            };
            tx.execute(
                "INSERT INTO sign_in_sessions (kind, provider_connection_id, link_token, url, created_at, expires_at, state)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'waiting')",
                params![
                    kind,
                    connection,
                    new.link_token.expose(),
                    new.url.expose(),
                    new.now.as_millisecond(),
                    new.expires_at.as_millisecond()
                ],
            )?;
            let id = SignInId(tx.last_insert_rowid());
            let stored = tx.query_row(BY_ID, [id.0], sign_in)?;
            Ok((stored, true))
        })
    }

    /// Decides whether the public token of the connect `session`, which finished at `institution` of `environment`, is exchanged. The search for a live connection and the decision are one transaction. A waiting session is refused, ended at `now` with the connection it is refused for, or keeps the institution for the connection it makes; a cancelled one refused for a live connection is settled, and one that waits for the open sign-in at its bank is left as it is.
    pub(crate) fn admit_connect(
        &self,
        session: &SignIn,
        environment: Environment,
        institution: String,
        now: Timestamp,
    ) -> Reply<Result<Admission, StorageError>> {
        let (id, link_token) = (session.id, session.link_token.clone());
        keep(self, move |tx| {
            let live: Option<i64> = tx
                .query_row(
                    "SELECT id FROM provider_connections WHERE environment = ?1 AND provider_institution = ?2 AND removed_at IS NULL",
                    params![environment.as_str(), institution],
                    |row| row.get(0),
                )
                .optional()?;
            if let Some(connection) = live {
                tx.execute(
                    "UPDATE sign_in_sessions SET state = 'expired', ended_at = ?1, refused_for = ?2
                     WHERE id = ?3 AND link_token = ?4 AND kind = 'connect' AND state = 'waiting'",
                    params![now.as_millisecond(), connection, id.0, link_token.expose()],
                )?;
                mark_settled(tx, &link_token)?;
                return Ok(Admission::AlreadyConnected(ConnectionId(connection)));
            }
            // One session is open at a time, so only a cancelled one can meet another here.
            let other: bool = tx.query_row(
                "SELECT EXISTS (SELECT 1 FROM sign_in_sessions
                 WHERE state IN ('waiting', 'answering') AND provider_institution = ?1 AND link_token <> ?2)",
                params![institution, link_token.expose()],
                |row| row.get(0),
            )?;
            if other {
                return Ok(Admission::OtherSignIn);
            }
            tx.execute(
                "UPDATE sign_in_sessions SET provider_institution = ?1
                 WHERE id = ?2 AND link_token = ?3 AND kind = 'connect' AND state = 'waiting'",
                params![institution, id.0, link_token.expose()],
            )?;
            Ok(Admission::Exchange)
        })
    }

    /// Holds the connection the waiting connect `session` made at Plaid until the owner answers. Returns false, and holds nothing, when the session is no longer waiting or a restore replaced it.
    pub(crate) fn hold_connection(
        &self,
        session: &SignIn,
        held: HeldConnection,
    ) -> Reply<Result<bool, StorageError>> {
        let (id, link_token) = (session.id, session.link_token.clone());
        keep(self, move |tx| hold(tx, id, &link_token, &held))
    }

    /// Stores `institution`, Plaid's identifier for the bank of the connection `provider_item` that the answering connect `id` holds, when the sign-in's result named none. Changes nothing when a live connection of `environment` has the identifier: the sign-in was let through, and one bank has one live connection by it.
    pub(crate) fn name_held_institution(
        &self,
        id: SignInId,
        environment: Environment,
        provider_item: String,
        institution: String,
    ) -> Reply<Result<(), StorageError>> {
        keep(self, move |tx| {
            tx.execute(
                "UPDATE sign_in_sessions SET provider_institution = ?1
                 WHERE id = ?2 AND provider_item = ?3 AND state = 'answering' AND provider_institution IS NULL
                     AND NOT EXISTS (SELECT 1 FROM provider_connections
                         WHERE environment = ?4 AND provider_institution = ?1 AND removed_at IS NULL)",
                params![institution, id.0, provider_item, environment.as_str()],
            )?;
            Ok(())
        })
    }

    /// [`Database::hold_connection`] for a test that names the session by its identifier.
    #[cfg(test)]
    pub(crate) fn sign_in_answered(
        &self,
        id: SignInId,
        held: HeldConnection,
    ) -> Reply<Result<bool, StorageError>> {
        keep(self, move |tx| {
            let session = tx.query_row(BY_ID, [id.0], sign_in).optional()?;
            session.map_or(Ok(false), |session| {
                hold(tx, id, &session.link_token, &held)
            })
        })
    }

    /// Keeps `dropped`, a connection `session` made and the engine will not store, until [`Database::connection_removed`], and settles the session when it was cancelled. Keeping it again changes nothing.
    pub(crate) fn drop_connection(
        &self,
        session: &SignIn,
        dropped: DroppedConnection,
    ) -> Reply<Result<(), StorageError>> {
        let link_token = session.link_token.clone();
        keep(self, move |tx| {
            tx.execute(
                KEEP_DROPPED,
                params![dropped.access_token.expose(), dropped.environment.as_str()],
            )?;
            mark_settled(tx, &link_token)
        })
    }

    /// Settles the cancelled connect `session`: Plaid is asked nothing more about it.
    pub(crate) fn settle_cancelled(&self, session: &SignIn) -> Reply<Result<(), StorageError>> {
        let link_token = session.link_token.clone();
        keep(self, move |tx| mark_settled(tx, &link_token))
    }

    /// Settles each cancelled connect whose address expired at `since` or before: Plaid no longer keeps its result.
    pub(crate) fn settle_past(&self, since: Timestamp) -> Reply<Result<(), StorageError>> {
        keep(self, move |tx| {
            tx.execute(
                "UPDATE sign_in_sessions SET settled = 1 WHERE kind = 'connect' AND state = 'cancelled' AND settled = 0 AND expires_at <= ?1",
                [since.as_millisecond()],
            )?;
            Ok(())
        })
    }

    /// Forgets `access_token`, whose connection needs no removal at Plaid any more.
    pub(crate) fn connection_removed(
        &self,
        access_token: Secret,
    ) -> Reply<Result<(), StorageError>> {
        keep(self, move |tx| {
            tx.execute(
                "DELETE FROM connections_to_remove WHERE access_token = ?1",
                [access_token.expose()],
            )?;
            Ok(())
        })
    }

    /// Ends the waiting `session` as expired at `now`. Returns false, and changes nothing, when it is no longer waiting or a restore replaced it.
    pub(crate) fn expire_sign_in(
        &self,
        session: &SignIn,
        now: Timestamp,
    ) -> Reply<Result<bool, StorageError>> {
        let (id, link_token) = (session.id, session.link_token.clone());
        keep(self, move |tx| {
            let ended = tx.execute(
                "UPDATE sign_in_sessions SET state = 'expired', ended_at = ?1 WHERE id = ?2 AND link_token = ?3 AND state = 'waiting'",
                params![now.as_millisecond(), id.0, link_token.expose()],
            )?;
            Ok(ended == 1)
        })
    }

    /// Ends the waiting `session` as cancelled at `now` because it failed at Plaid, with Plaid's error `code`. A connect the owner still finishes on Plaid's page is then removed there, as after the owner's cancel. Returns false, and changes nothing, when the session is no longer waiting or a restore replaced it.
    pub(crate) fn fail_sign_in(
        &self,
        session: &SignIn,
        code: Option<PlaidCode>,
        now: Timestamp,
    ) -> Reply<Result<bool, StorageError>> {
        let (id, link_token) = (session.id, session.link_token.clone());
        keep(self, move |tx| {
            mark_failed(tx, id, &link_token, code.as_ref(), now)
        })
    }

    /// Ends the connect `session` for good at `now`, after Plaid refused the exchange of its public token with the error `code` and no later exchange can succeed: a waiting session ends as cancelled with the code, one already cancelled with an error code takes this code in its place, and one cancelled with no error code, as by the owner or a restore, keeps none. Plaid is asked nothing more about either, also after a start. Returns whether it ended the session.
    pub(crate) fn refuse_exchange(
        &self,
        session: &SignIn,
        code: PlaidCode,
        now: Timestamp,
    ) -> Reply<Result<bool, StorageError>> {
        let (id, link_token) = (session.id, session.link_token.clone());
        keep(self, move |tx| {
            let ended = mark_failed(tx, id, &link_token, Some(&code), now)?;
            tx.execute(
                "UPDATE sign_in_sessions SET error_code = ?1 WHERE id = ?2 AND link_token = ?3 AND state = 'cancelled' AND error_code IS NOT NULL",
                params![code.as_str(), id.0, link_token.expose()],
            )?;
            mark_settled(tx, &link_token)?;
            Ok(ended)
        })
    }

    /// Ends session `id` as `ending` at `now`, and drops the connection it holds. A cancel ends only a waiting session; an expiry ends a waiting or an answering one. Returns the state the session was in, or `None` when no session has this identifier. A session in any other state is left as it was.
    pub(crate) fn end_sign_in(
        &self,
        id: SignInId,
        ending: Ending,
        now: Timestamp,
    ) -> Reply<Result<Option<SignInState>, StorageError>> {
        keep(self, move |tx| {
            let Some(state) = tx
                .query_row(
                    "SELECT state FROM sign_in_sessions WHERE id = ?1",
                    [id.0],
                    |row| SignInState::parse(&row.get::<_, String>(0)?),
                )
                .optional()?
            else {
                return Ok(None);
            };
            let (to, ends) = match ending {
                Ending::Cancelled => (SignInState::Cancelled, state == SignInState::Waiting),
                Ending::Expired => (
                    SignInState::Expired,
                    matches!(state, SignInState::Waiting | SignInState::Answering),
                ),
            };
            if ends {
                tx.execute(
                    "UPDATE sign_in_sessions SET state = ?1, ended_at = ?2, access_token = NULL, provider_item = NULL WHERE id = ?3",
                    params![to.as_str(), now.as_millisecond(), id.0],
                )?;
            }
            Ok(Some(state))
        })
    }

    /// Finishes the answering connect session `id` in one owner batch that cannot be undone: stores the connection it holds, made in `environment`, and journals it without its access token; creates each of `accounts`, or reopens the closed account the owner named and joins it to the new connection; then marks the session finished and drops the token it held.
    ///
    /// A session that is not answering, or an account to reopen that is not one of the [`closed_accounts`] of this bank with the same last four digits, or is named twice, is refused with [`StorageError::SignInAnswersInvalid`] and nothing is saved.
    ///
    /// The bank can have got a live connection since the exchange, as when a poll names the bank of a connection stored without its identifier. Then the connect is refused with [`StorageError::BankAlreadyConnected`], the session ends, and the connection it held is kept until [`Database::connection_removed`].
    pub(crate) fn finish_connect_at(
        &self,
        id: SignInId,
        environment: Environment,
        named: Option<String>,
        accounts: Vec<NewAccount>,
        now: Timestamp,
    ) -> Reply<Result<Connected, StorageError>> {
        let batch = NewBatch {
            actor: Actor::Owner,
            operation: Operation::ConnectBank,
            now,
        };
        let (reply, receiver) = tokio::sync::oneshot::channel();
        self.writer.submit(Box::new(move |conn| {
            let refused = keep_in(conn, |tx| refuse_held(tx, id, environment, now));
            let written = refused.and_then(|refused| match refused {
                Some(connection) => Err(StorageError::BankAlreadyConnected(connection)),
                None => journal::write_batch(conn, &batch, Mode::Save, |journal| {
                    journal.finish_connect(id, environment, named, &accounts)
                })
                .map(|(_, connected)| connected),
            });
            let _ = reply.send(written);
        }));
        receiver
    }

    /// [`Database::finish_connect_at`] for a test in which Plaid names no other identifier than the sign-in holds.
    #[cfg(test)]
    pub(crate) fn finish_connect(
        &self,
        id: SignInId,
        environment: Environment,
        accounts: Vec<NewAccount>,
        now: Timestamp,
    ) -> Reply<Result<Connected, StorageError>> {
        self.finish_connect_at(id, environment, None, accounts, now)
    }
}

impl Database {
    /// Finishes the waiting repair `session`, which Plaid reports finished in update mode, in one owner batch that cannot be undone (ADR-0013 decisions 6 and 13): journals the time of the repair on its connection, clears the connection's need of repair and its error, and marks the session finished. The connection's access token is kept, and no connection is made. Nothing changes when the session is no longer waiting or a restore replaced it.
    pub(crate) fn finish_repair_of(
        &self,
        session: &SignIn,
        now: Timestamp,
    ) -> Reply<Result<RepairEnd, StorageError>> {
        let batch = NewBatch {
            actor: Actor::Owner,
            operation: Operation::RepairConnection,
            now,
        };
        let (id, link_token) = (session.id, session.link_token.clone());
        let (reply, receiver) = tokio::sync::oneshot::channel();
        self.writer.submit(Box::new(move |conn| {
            let written = journal::write_batch(conn, &batch, Mode::Save, |journal| {
                journal.finish_repair(id, &link_token)
            });
            let _ = reply.send(written.map(|(_, end)| end));
        }));
        receiver
    }
}

impl super::Journal<'_> {
    fn finish_repair(
        &mut self,
        id: SignInId,
        link_token: &Secret,
    ) -> Result<RepairEnd, StorageError> {
        let Some(connection) = self
            .tx
            .query_row(
                "SELECT provider_connection_id FROM sign_in_sessions WHERE id = ?1 AND link_token = ?2 AND kind = 'repair' AND state = 'waiting'",
                params![id.0, link_token.expose()],
                |row| row.get::<_, i64>(0),
            )
            .optional()?
        else {
            return Ok(RepairEnd::NotWaiting);
        };
        let (removed, repaired_at): (bool, Option<i64>) = self.tx.query_row(
            "SELECT removed_at IS NOT NULL, repaired_at FROM provider_connections WHERE id = ?1",
            [connection],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        if removed {
            return Ok(RepairEnd::ConnectionRemoved);
        }
        self.tx.execute(
            "UPDATE provider_connections SET repaired_at = ?1, repair_needed_at = NULL, last_error = NULL, last_failed_at = NULL WHERE id = ?2",
            params![self.now, connection],
        )?;
        self.record(
            Record::ProviderConnection(ConnectionId(connection)),
            Some("repaired_at"),
            repaired_at.map(|at| json!(at)).as_ref(),
            Some(&json!(self.now)),
        )?;
        self.tx.execute(
            "UPDATE sign_in_sessions SET state = 'finished', ended_at = ?1 WHERE id = ?2",
            params![self.now, id.0],
        )?;
        jobs::make_due(self.tx, Job::BankPoll)?;
        Ok(RepairEnd::Finished)
    }

    fn finish_connect(
        &mut self,
        id: SignInId,
        environment: Environment,
        named: Option<String>,
        accounts: &[NewAccount],
    ) -> Result<Connected, StorageError> {
        let held = self
            .tx
            .query_row(
                "SELECT access_token, provider_item, provider_institution FROM sign_in_sessions WHERE id = ?1 AND state = 'answering'",
                [id.0],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, Option<String>>(2)?,
                    ))
                },
            )
            .optional()?
            .ok_or(StorageError::SignInAnswersInvalid)?;
        let (access_token, provider_item, institution) = held;
        // One answer of Plaid names the bank for all of them. Like the times a later sync stores, the name is bookkeeping that the journal does not hold.
        let bank_name = accounts
            .first()
            .and_then(|account| account.institution.as_deref())
            .filter(|name| readable(name));
        self.tx.execute(
            "INSERT INTO provider_connections (environment, provider_item, access_token, created_batch_id, provider_institution, bank_name)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                environment.as_str(),
                provider_item,
                access_token,
                self.batch().0,
                institution,
                bank_name
            ],
        )?;
        let connection = ConnectionId(self.tx.last_insert_rowid());
        let row = json!({
            "environment": environment.as_str(),
            "provider_item": provider_item,
            "provider_institution": institution,
        });
        self.record(
            Record::ProviderConnection(connection),
            None,
            None,
            Some(&row),
        )?;
        let bank = sign_in_bank(environment, institution, named);
        let mut made = Vec::with_capacity(accounts.len());
        for account in accounts {
            made.push(match account.reopen {
                Some(closed) => self.reopen_account(closed, connection, account, &bank)?,
                None => self.connected_account(connection, account)?,
            });
        }
        self.tx.execute(
            "UPDATE sign_in_sessions SET state = 'finished', ended_at = ?1, access_token = NULL, provider_item = NULL,
                    provider_connection_id = ?2
             WHERE id = ?3",
            params![self.now, connection.0, id.0],
        )?;
        jobs::make_due(self.tx, Job::BankPoll)?;
        Ok(Connected {
            connection,
            accounts: made,
        })
    }

    /// Creates an open account of `connection`, listed by the bank now, and journals the new row.
    pub(super) fn connected_account(
        &mut self,
        connection: ConnectionId,
        account: &NewAccount,
    ) -> Result<AccountId, StorageError> {
        self.tx.execute(
            "INSERT INTO accounts (name, institution, last_four, provider_connection_id, provider_account, last_listed_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                account.name,
                account.institution,
                account.last_four,
                connection.0,
                account.provider_account,
                self.now
            ],
        )?;
        let id = AccountId(self.tx.last_insert_rowid());
        let row = json!({
            "name": account.name,
            "institution": account.institution,
            "last_four": account.last_four,
            "closed": false,
            "provider_connection": connection.0,
            "provider_account": account.provider_account,
        });
        self.record(Record::Account(id), None, None, Some(&row))?;
        Ok(id)
    }

    /// Reopens the closed account `closed` and joins it to `connection` as `account`, journaling each field it changes. The account must be one that [`closed_accounts`] finds for `account`, which is at `bank`.
    fn reopen_account(
        &mut self,
        closed: AccountId,
        connection: ConnectionId,
        account: &NewAccount,
        bank: &Bank,
    ) -> Result<AccountId, StorageError> {
        let fits = closed_accounts(
            self.tx,
            bank,
            account.institution.as_deref(),
            account.last_four.as_deref(),
        )?
        .iter()
        .any(|fitting| fitting.id == closed);
        if !fits {
            return Err(StorageError::SignInAnswersInvalid);
        }
        self.set_feed(closed, Some((connection, &account.provider_account)), false)?;
        self.give_bank_account(
            closed,
            connection,
            &account.provider_account,
            &account.name,
            account.last_four.as_deref(),
        )?;
        Ok(closed)
    }
}

#[cfg(test)]
mod tests;
