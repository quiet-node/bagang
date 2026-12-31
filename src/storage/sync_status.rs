//! Each account with the state of its provider connection, as Accounts and sync status reads it (ADR-0025 decision 1, ADR-0013 decision 9). It reads no bank text.

use super::find::date;
use super::{Account, AccountId, ConnectionId, Reader, RefusedCount, StorageError};
use jiff::Timestamp;
use jiff::civil::Date;
use rusqlite::{OptionalExtension, Row, params};

/// An account and the state of its provider connection, if it has one.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct AccountStatus {
    #[serde(flatten)]
    pub(crate) account: Account,
    /// In words, that the bank's list has not named this open account for more than 24 hours, so its new purchases and refunds can be missing. The overview gives the same warning. None while the account's connection has a warning of its own.
    pub(crate) not_listed_warning: Option<&'static str>,
    pub(crate) connection: Option<ConnectionStatus>,
    /// The newest posted date among the account's counted transactions, or none when it has none.
    pub(crate) latest_posted_date: Option<Date>,
}

/// The state of a provider connection.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct ConnectionStatus {
    pub(crate) id: ConnectionId,
    /// The time of the last successful update.
    pub(crate) last_ok_at: Option<Timestamp>,
    /// The error of the last update, or that the bank needs a new sign-in, in words that name no secret. A successful update clears it, and a state read that then asks for a repair sets it again.
    pub(crate) error: Option<String>,
    /// Whether the provider has not yet sent the whole history, so counts are not yet complete (ADR-0013 decision 9). A removed connection is no longer polled, so its import is not running.
    pub(crate) initial_import_running: bool,
    /// Whether the owner must sign in to the bank again before the connection can update (ADR-0013 decision 6). A removed connection is no longer polled or repaired, so it never needs repair.
    pub(crate) needs_repair: bool,
    /// When Plaid last reached the bank, as Plaid reports it. `None` while Plaid has reported no time: how current the bank's data is at Plaid is then not known, and no warning says so.
    pub(crate) provider_reached_at: Option<Timestamp>,
    /// In words, why the connection is not read as planned or what Plaid holds of it is old, so totals can be too low, or, while the history is not complete, too low or too high. The overview gives the same warning, in its notice of a load while the history is not complete. A removed connection has none.
    pub(crate) not_updating_warning: Option<&'static str>,
    /// When the bank's consent for the connection ends, for a bank whose consent expires (ADR-0013 decision 6).
    pub(crate) consent_expires_at: Option<Timestamp>,
    /// In words, that the consent ends within [`CONSENT_WARNING_DAYS`] days or has ended, and that the owner signs in again before then. A removed connection has none.
    pub(crate) consent_warning: Option<String>,
    /// When the connection was removed.
    pub(crate) removed_at: Option<Timestamp>,
}

/// What removing a provider connection would end. It names no token and no identifier of the provider.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RemovableConnection {
    /// The bank, as Plaid last named it for this connection. Until that name is stored, as after an upgrade, it is a name its accounts hold.
    pub(crate) institution: Option<String>,
    /// How many open accounts the removal closes.
    pub(crate) open_accounts: u32,
    /// When the connection was made. A restore can give the identifier of a connection to another one, which was made at another time.
    pub(crate) connected_at: Timestamp,
    /// Whether the connection was removed already, so a removal changes nothing.
    pub(crate) removed: bool,
}

/// A connection that is not removed and whose provider has not yet sent the whole history, so totals can be too low or too high (ADR-0004 decision 8).
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct LoadingConnection {
    pub(crate) connection: ConnectionId,
    /// Whether the last sync failed, or the state read after it asked for a repair, so the load is stopped until a sync succeeds. Otherwise it still runs, waits for its first sync, or is stopped for the reason the warning gives.
    pub(crate) last_sync_failed: bool,
    /// What that means for the totals, in words that hold no text of the bank.
    pub(crate) warning: &'static str,
}

/// A connection that is not removed, has its whole history, and is not read as planned or not reached by Plaid itself, or one account that the bank's list no longer names, so totals can be too low (ADR-0004 decision 8).
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct StoppedConnection {
    pub(crate) connection: ConnectionId,
    /// The one account the warning is about, when it is not about the whole connection.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) account: Option<AccountId>,
    /// The time of the last successful update.
    pub(crate) last_ok_at: Option<Timestamp>,
    /// Why its data can be old and what that means for the totals, in words that hold no text of the bank.
    pub(crate) warning: &'static str,
}

/// What the overview lists beside its totals because it can leave them wrong. A connection is in one of the first two lists at most, and only while it is not removed. The second list also names each account the bank no longer lists, whether or not its connection still loads.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Notices {
    pub(crate) still_loading: Vec<LoadingConnection>,
    pub(crate) not_updating: Vec<StoppedConnection>,
    /// The refused transactions still open that concern the period, those of a removed connection included (ADR-0023 decision 36).
    pub(crate) refused: Vec<RefusedCount>,
}

/// The warning for a load that still runs.
const LOADING: &str = "This bank is still sending its history, so the totals can still be too low or too high. Say so when you give them.";

/// The warning for a load whose last sync failed.
const LOAD_FAILED: &str = "This bank has not sent its whole history and its last sync failed, so the totals can be too low or too high until a sync succeeds and the history is complete. Say so when you give them. Accounts and sync status shows the error.";

/// The warning for a connection while no Plaid keys are stored.
const NO_KEYS: &str = "No Plaid keys are stored, so this bank is not read and the totals can be too low. Say so when you give them. The owner stores the keys with bagang bank keys.";

/// The warning for a connection that needs a new sign-in.
const SIGN_IN_NEEDED: &str = "This bank needs the owner to sign in again, so it is tried only every 4 hours and the totals can be too low. Say so when you give them. The owner signs in again with bagang bank repair and the number of the connection.";

/// The warning for a connection whose last successful sync is further away than [`CURRENT_FOR`].
const NOT_SYNCED: &str = "This bank has had no successful sync in the last 24 hours, so the totals can be too low. Say so when you give them. Accounts and sync status shows any error.";

/// The warning for a connection whose bank Plaid itself last reached further away than [`REACHED_FOR`].
const NOT_REACHED: &str = "Plaid has reported no successful update from this bank in the last 48 hours, so the totals can be too low even when the syncs with Plaid succeed. Say so when you give them.";

/// The warning for an account that the bank's list last named further away than [`LISTED_FOR`]. Plaid leaves an account out for each of the three reasons, and does not say which. A refund that does not arrive leaves the total too high.
const NOT_LISTED: &str = "The bank has not listed this account for more than 24 hours, so its new purchases and refunds can be missing and the totals can be too low or too high. Say so when you give them. The account may be unticked, closed or replaced at the bank.";

/// How long an account counts as shared by the bank after its list named it.
const LISTED_FOR: jiff::SignedDuration = jiff::SignedDuration::from_hours(24);

/// The same reasons for a bank whose history is not complete: a refund that has not arrived yet also makes a total too high.
const LOADING_NO_KEYS: &str = "No Plaid keys are stored, so this bank is not read and the totals can be too low or too high. Say so when you give them. The owner stores the keys with bagang bank keys.";
const LOADING_SIGN_IN_NEEDED: &str = "This bank needs the owner to sign in again, so it is tried only every 4 hours and the totals can be too low or too high. Say so when you give them. The owner signs in again with bagang bank repair and the number of the connection.";
const LOADING_NOT_SYNCED: &str = "This bank has had no successful sync in the last 24 hours, so the totals can be too low or too high. Say so when you give them. Accounts and sync status shows any error.";

/// How long a connection counts as read after a successful sync.
const CURRENT_FOR: jiff::SignedDuration = jiff::SignedDuration::from_hours(24);

/// How long Plaid's own data counts as current after Plaid last reached the bank. Plaid checks some banks only once a day, so a limit of 24 hours would warn about a bank that is read as planned.
const REACHED_FOR: jiff::SignedDuration = jiff::SignedDuration::from_hours(48);

/// Why a connection's data can be old at `now`, or `None` when nothing says so. `since` is its last successful sync, or the time it was made before the first one. It is judged by its age and not by a stored error, which can be missing when the failure could not be stored. A time further ahead of `now` than [`CURRENT_FOR`] means the clock was set back, so its age is unknown and it counts as old. `reached` is when Plaid last reached the bank, judged in the same way by [`REACHED_FOR`]; `None` means that it is not known, or not to be judged, and gives no reason. A bank that is `loading` gets the words for a history that is not complete.
fn stopped(
    keys_stored: bool,
    needs_repair: bool,
    since: Timestamp,
    reached: Option<Timestamp>,
    now: Timestamp,
    loading: bool,
) -> Option<&'static str> {
    let worded = |complete, unfinished| Some(if loading { unfinished } else { complete });
    if !keys_stored {
        worded(NO_KEYS, LOADING_NO_KEYS)
    } else if needs_repair {
        worded(SIGN_IN_NEEDED, LOADING_SIGN_IN_NEEDED)
    } else if now.duration_since(since).abs() > CURRENT_FOR {
        worded(NOT_SYNCED, LOADING_NOT_SYNCED)
    } else if reached.is_some_and(|reached| now.duration_since(reached).abs() > REACHED_FOR) {
        Some(NOT_REACHED)
    } else {
        None
    }
}

/// The state of a connection that is not removed, as the overview and sync status both judge it.
pub(super) struct LiveConnection {
    id: ConnectionId,
    loading: bool,
    last_sync_failed: bool,
    needs_repair: bool,
    last_ok_at: Option<Timestamp>,
    /// When the engine last tried to read the bank's account list, whether or not that worked.
    list_tried_at: Option<Timestamp>,
    /// Why the connection's data can be old, as [`stopped`] judges it.
    stopped: Option<&'static str>,
}

/// How many days before its end the status warns about a connection's consent: twice the 7 days of notice Plaid gives, so an owner away for a week still has time to repair.
pub(crate) const CONSENT_WARNING_DAYS: i64 = 14;

/// The warning for a consent that ends at `ends` when it is `now`, or `None` when it ends later than the warning window.
fn consent_warning(ends: Timestamp, now: Timestamp) -> Option<String> {
    if ends > now + jiff::SignedDuration::from_hours(24 * CONSENT_WARNING_DAYS) {
        None
    } else if ends <= now {
        Some("the bank's consent has ended: sign in again with the repair command".to_owned())
    } else {
        Some(format!(
            "the bank's consent ends {ends}: sign in again with the repair command before then"
        ))
    }
}

/// A stored time, in milliseconds since the Unix epoch.
fn time(millisecond: Option<i64>) -> Result<Option<Timestamp>, StorageError> {
    millisecond
        .map(Timestamp::from_millisecond)
        .transpose()
        .map_err(|error| StorageError::Internal(Box::new(error)))
}

/// An account and its connection as stored, before the times are read into their type.
struct RawStatus {
    account: Account,
    connection: Option<i64>,
    last_ok_at: Option<i64>,
    error: Option<String>,
    removed_at: Option<i64>,
    consent_expires_at: Option<i64>,
    provider_reached_at: Option<i64>,
    latest_posted_date: Option<String>,
}

impl RawStatus {
    fn read(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            account: Account {
                id: AccountId(row.get(0)?),
                name: row.get(1)?,
                institution: row.get(2)?,
                last_four: row.get(3)?,
                closed: row.get(4)?,
            },
            connection: row.get(5)?,
            last_ok_at: row.get(6)?,
            error: row.get(7)?,
            removed_at: row.get(8)?,
            consent_expires_at: row.get(9)?,
            provider_reached_at: row.get(10)?,
            latest_posted_date: row.get(11)?,
        })
    }

    fn into_status(
        self,
        live: &[LiveConnection],
        unlisted: &[(AccountId, &LiveConnection)],
        now: Timestamp,
    ) -> Result<AccountStatus, StorageError> {
        let connection = match self.connection {
            None => None,
            Some(id) => {
                let live = live.iter().find(|live| live.id.0 == id);
                let removed_at = time(self.removed_at)?;
                let consent_expires_at = time(self.consent_expires_at)?;
                let consent_warning = consent_expires_at
                    .filter(|_| removed_at.is_none())
                    .and_then(|ends| consent_warning(ends, now));
                Some(ConnectionStatus {
                    id: ConnectionId(id),
                    last_ok_at: time(self.last_ok_at)?,
                    error: self.error,
                    initial_import_running: live.is_some_and(|live| live.loading),
                    needs_repair: live.is_some_and(|live| live.needs_repair),
                    provider_reached_at: time(self.provider_reached_at)?,
                    not_updating_warning: live.and_then(|live| live.stopped),
                    consent_expires_at,
                    consent_warning,
                    removed_at,
                })
            }
        };
        let not_listed_warning = unlisted
            .iter()
            .any(|(account, _)| *account == self.account.id)
            .then_some(NOT_LISTED);
        Ok(AccountStatus {
            account: self.account,
            not_listed_warning,
            connection,
            latest_posted_date: self.latest_posted_date.as_deref().map(date).transpose()?,
        })
    }
}

impl Reader<'_> {
    /// Every connection that is not removed, in the order made, judged at `now` and by whether Plaid keys are stored. The overview's notices and the state in sync status both come from here, so they cannot disagree.
    pub(super) fn live_connections(
        &self,
        keys_stored: bool,
        now: Timestamp,
    ) -> Result<Vec<LiveConnection>, StorageError> {
        let mut statement = self.conn.prepare(
            "SELECT provider_connections.id, history_complete, last_error IS NOT NULL, repair_needed_at IS NOT NULL,
                    last_ok_at, batches.created_at, provider_reached_at, list_tried_at
             FROM provider_connections JOIN batches ON batches.id = provider_connections.created_batch_id
             WHERE removed_at IS NULL ORDER BY provider_connections.id",
        )?;
        let mut rows = statement.query([])?;
        let mut live = Vec::new();
        while let Some(row) = rows.next()? {
            let complete: bool = row.get(1)?;
            let needs_repair = row.get(3)?;
            let last_ok_at = time(row.get(4)?)?;
            let made_at = Timestamp::from_millisecond(row.get(5)?)
                .map_err(|error| StorageError::Internal(Box::new(error)))?;
            // A bank that still sends its history has its own notice, so the age of Plaid's data is not judged yet.
            let reached = time(row.get(6)?)?.filter(|_| complete);
            live.push(LiveConnection {
                id: ConnectionId(row.get(0)?),
                loading: !complete,
                last_sync_failed: row.get(2)?,
                needs_repair,
                last_ok_at,
                list_tried_at: time(row.get(7)?)?,
                stopped: stopped(
                    keys_stored,
                    needs_repair,
                    last_ok_at.unwrap_or(made_at),
                    reached,
                    now,
                    !complete,
                ),
            });
        }
        Ok(live)
    }

    /// The open accounts, in the order made, that the bank's list last named further away from `now` than [`LISTED_FOR`], each with its connection of `live`. A connection with a warning of its own has none: its list can be old because it is not read, which says nothing about its accounts. For the same reason a connection whose list was not tried within [`LISTED_FOR`] has none: after a long stop the sync succeeds before the list is read. The overview, the status and the close of an account all judge by this.
    pub(super) fn unlisted_accounts<'l>(
        &self,
        live: &'l [LiveConnection],
        now: Timestamp,
    ) -> Result<Vec<(AccountId, &'l LiveConnection)>, StorageError> {
        let mut statement = self.conn.prepare(
            "SELECT id, provider_connection_id, last_listed_at FROM accounts
             WHERE closed = 0 AND provider_connection_id IS NOT NULL AND last_listed_at IS NOT NULL ORDER BY id",
        )?;
        let mut rows = statement.query([])?;
        let mut unlisted = Vec::new();
        while let Some(row) = rows.next()? {
            let connection = ConnectionId(row.get(1)?);
            let listed = Timestamp::from_millisecond(row.get(2)?)
                .map_err(|error| StorageError::Internal(Box::new(error)))?;
            if now.duration_since(listed).abs() > LISTED_FOR
                && let Some(live) = live
                    .iter()
                    .find(|live| live.id == connection && live.stopped.is_none())
                    .filter(|live| {
                        live.list_tried_at
                            .is_some_and(|tried| now.duration_since(tried).abs() <= LISTED_FOR)
                    })
            {
                unlisted.push((AccountId(row.get(0)?), live));
            }
        }
        Ok(unlisted)
    }

    /// How many connections are not removed.
    pub(crate) fn live_connection_count(&self) -> Result<i64, StorageError> {
        Ok(self.conn.query_row(
            "SELECT count(*) FROM provider_connections WHERE removed_at IS NULL",
            [],
            |row| row.get(0),
        )?)
    }

    /// What the overview lists beside its totals: the connections, judged as [`Reader::live_connections`] judges them, and the refused transactions, counted for the days `from` to `to` as [`Reader::refused_counts`] counts them.
    pub(super) fn notices(
        &self,
        from: Date,
        to: Date,
        keys_stored: bool,
        now: Timestamp,
    ) -> Result<Notices, StorageError> {
        let live = self.live_connections(keys_stored, now)?;
        Ok(Notices {
            still_loading: live
                .iter()
                .filter(|live| live.loading)
                .map(|live| LoadingConnection {
                    connection: live.id,
                    last_sync_failed: live.last_sync_failed,
                    warning: live.stopped.unwrap_or(if live.last_sync_failed {
                        LOAD_FAILED
                    } else {
                        LOADING
                    }),
                })
                .collect(),
            not_updating: live
                .iter()
                .filter(|live| !live.loading)
                .filter_map(|live| {
                    live.stopped.map(|warning| StoppedConnection {
                        connection: live.id,
                        account: None,
                        last_ok_at: live.last_ok_at,
                        warning,
                    })
                })
                .chain(
                    self.unlisted_accounts(&live, now)?
                        .into_iter()
                        .map(|(account, live)| StoppedConnection {
                            connection: live.id,
                            account: Some(account),
                            last_ok_at: live.last_ok_at,
                            warning: NOT_LISTED,
                        }),
                )
                .collect(),
            refused: self.refused_counts(Some((from, to)))?,
        })
    }

    /// What removing connection `id` would end, or `None` when no connection has this identifier.
    pub(crate) fn removable_connection(
        &self,
        id: ConnectionId,
    ) -> Result<Option<RemovableConnection>, StorageError> {
        self.conn
            .query_row(
                "SELECT coalesce(provider_connections.bank_name, max(accounts.institution)),
                        count(accounts.id) FILTER (WHERE accounts.closed = 0),
                        batches.created_at, provider_connections.removed_at IS NOT NULL
                 FROM provider_connections
                     JOIN batches ON batches.id = provider_connections.created_batch_id
                     LEFT JOIN accounts ON accounts.provider_connection_id = provider_connections.id
                 WHERE provider_connections.id = ?1
                 GROUP BY provider_connections.id",
                [id.0],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .optional()?
            .map(|(institution, open_accounts, connected_at, removed)| {
                Ok(RemovableConnection {
                    institution,
                    open_accounts,
                    connected_at: Timestamp::from_millisecond(connected_at)
                        .map_err(|error| StorageError::Internal(Box::new(error)))?,
                    removed,
                })
            })
            .transpose()
    }

    /// At most `limit` accounts (warnings judged at `now` and by whether Plaid keys are stored) with the state of their connections, closed ones included, in the order made, starting at the account `from` when given.
    pub(crate) fn account_statuses(
        &self,
        from: Option<AccountId>,
        limit: usize,
        keys_stored: bool,
        now: Timestamp,
    ) -> Result<Vec<AccountStatus>, StorageError> {
        // One read transaction, so an account's import and the rest of its state are from the same moment.
        let snapshot = self.conn.unchecked_transaction()?;
        let live = self.live_connections(keys_stored, now)?;
        let unlisted = self.unlisted_accounts(&live, now)?;
        let mut statement = snapshot.prepare(
            "SELECT accounts.id, accounts.name, accounts.institution, accounts.last_four, accounts.closed,
                    provider_connections.id, provider_connections.last_ok_at, provider_connections.last_error,
                    provider_connections.removed_at,
                    provider_connections.consent_expires_at, provider_connections.provider_reached_at,
                    (SELECT max(posted_date) FROM counted_transactions WHERE account_id = accounts.id)
             FROM accounts LEFT JOIN provider_connections ON provider_connections.id = accounts.provider_connection_id
             WHERE accounts.id >= ?1 ORDER BY accounts.id LIMIT ?2",
        )?;
        let from = from.map_or(i64::MIN, |account| account.0);
        let limit =
            i64::try_from(limit).map_err(|error| StorageError::Internal(Box::new(error)))?;
        let rows = statement.query_map(params![from, limit], RawStatus::read)?;
        rows.map(|row| {
            row.map_err(StorageError::from)?
                .into_status(&live, &unlisted, now)
        })
        .collect()
    }
}
