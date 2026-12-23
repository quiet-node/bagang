//! Each account with the state of its provider connection, as Accounts and sync status reads it (ADR-0025 decision 1, ADR-0013 decision 9). It reads no bank text.

use super::{Account, AccountId, ConnectionId, Reader, StorageError};
use jiff::Timestamp;
use rusqlite::{Row, params};

/// An account and the state of its provider connection, if it has one.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct AccountStatus {
    #[serde(flatten)]
    pub(crate) account: Account,
    pub(crate) connection: Option<ConnectionStatus>,
}

/// The state of a provider connection.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct ConnectionStatus {
    pub(crate) id: ConnectionId,
    /// The time of the last successful update.
    pub(crate) last_ok_at: Option<Timestamp>,
    /// The error of the last update, in words that name no secret, until an update succeeds.
    pub(crate) error: Option<String>,
    /// Whether the provider has not yet sent the whole history, so counts are not yet complete (ADR-0013 decision 9). A removed connection is no longer polled, so its import is not running.
    pub(crate) initial_import_running: bool,
    /// Whether the owner must sign in to the bank again before the connection can update (ADR-0013 decision 6). A removed connection is no longer polled or repaired, so it never needs repair.
    pub(crate) needs_repair: bool,
    /// When the bank's consent for the connection ends, for a bank whose consent expires (ADR-0013 decision 6).
    pub(crate) consent_expires_at: Option<Timestamp>,
    /// In words, that the consent ends within [`CONSENT_WARNING_DAYS`] days or has ended, and that the owner signs in again before then. A removed connection has none.
    pub(crate) consent_warning: Option<String>,
    /// When the connection was removed.
    pub(crate) removed_at: Option<Timestamp>,
}

/// A connection that is not removed and whose provider has not yet sent the whole history, so totals can be too low (ADR-0004 decision 8).
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct LoadingConnection {
    pub(crate) connection: ConnectionId,
    /// Whether the last sync failed, so the load is stopped until a sync succeeds. Otherwise it still runs, or waits for its first sync.
    pub(crate) last_sync_failed: bool,
    /// What that means for the totals, in words that hold no text of the bank.
    pub(crate) warning: &'static str,
}

/// The warning for a load that still runs.
const LOADING: &str = "This bank is still sending its history, so the totals can still be too low. Say so when you give them.";

/// The warning for a load whose last sync failed.
const LOAD_FAILED: &str = "This bank has not sent its whole history and its last sync failed, so the totals can be too low until a sync succeeds and the history is complete. Say so when you give them. Accounts and sync status shows the error.";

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
    needs_repair: bool,
    consent_expires_at: Option<i64>,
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
            needs_repair: row.get(9)?,
            consent_expires_at: row.get(10)?,
        })
    }

    fn into_status(
        self,
        loading: &[LoadingConnection],
        now: Timestamp,
    ) -> Result<AccountStatus, StorageError> {
        let connection = match self.connection {
            None => None,
            Some(id) => {
                let removed_at = time(self.removed_at)?;
                let consent_expires_at = time(self.consent_expires_at)?;
                let consent_warning = consent_expires_at
                    .filter(|_| removed_at.is_none())
                    .and_then(|ends| consent_warning(ends, now));
                Some(ConnectionStatus {
                    id: ConnectionId(id),
                    last_ok_at: time(self.last_ok_at)?,
                    error: self.error,
                    initial_import_running: loading.iter().any(|bank| bank.connection.0 == id),
                    needs_repair: self.needs_repair,
                    consent_expires_at,
                    consent_warning,
                    removed_at,
                })
            }
        };
        Ok(AccountStatus {
            account: self.account,
            connection,
        })
    }
}

impl Reader<'_> {
    /// Every connection whose first load is not complete, in the order made. The overview's notice and `initial_import_running` of sync status both come from here, so they cannot disagree.
    pub(super) fn loading_connections(&self) -> Result<Vec<LoadingConnection>, StorageError> {
        let mut statement = self.conn.prepare(
            "SELECT id, last_error IS NOT NULL FROM provider_connections
             WHERE history_complete = 0 AND removed_at IS NULL ORDER BY id",
        )?;
        let rows = statement.query_map([], |row| {
            let last_sync_failed = row.get(1)?;
            Ok(LoadingConnection {
                connection: ConnectionId(row.get(0)?),
                last_sync_failed,
                warning: if last_sync_failed {
                    LOAD_FAILED
                } else {
                    LOADING
                },
            })
        })?;
        rows.map(|row| row.map_err(StorageError::from)).collect()
    }

    /// At most `limit` accounts (consent warnings judged at `now`) with the state of their connections, closed ones included, in the order made, starting at the account `from` when given.
    pub(crate) fn account_statuses(
        &self,
        from: Option<AccountId>,
        limit: usize,
        now: Timestamp,
    ) -> Result<Vec<AccountStatus>, StorageError> {
        // One read transaction, so an account's import and the rest of its state are from the same moment.
        let snapshot = self.conn.unchecked_transaction()?;
        let loading = self.loading_connections()?;
        let mut statement = snapshot.prepare(
            "SELECT accounts.id, accounts.name, accounts.institution, accounts.last_four, accounts.closed,
                    provider_connections.id, provider_connections.last_ok_at, provider_connections.last_error,
                    provider_connections.removed_at,
                    provider_connections.repair_needed_at IS NOT NULL AND provider_connections.removed_at IS NULL,
                    provider_connections.consent_expires_at
             FROM accounts LEFT JOIN provider_connections ON provider_connections.id = accounts.provider_connection_id
             WHERE accounts.id >= ?1 ORDER BY accounts.id LIMIT ?2",
        )?;
        let from = from.map_or(i64::MIN, |account| account.0);
        let limit =
            i64::try_from(limit).map_err(|error| StorageError::Internal(Box::new(error)))?;
        let rows = statement.query_map(params![from, limit], RawStatus::read)?;
        rows.map(|row| row.map_err(StorageError::from)?.into_status(&loading, now))
            .collect()
    }
}
