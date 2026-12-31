//! Accounts and sync status (ADR-0025 decision 1): each account with the state of its bank connection, and the state of the backups. It carries no bank text (ADR-0008 decision 4). Each read is a line in the log (ADR-0003 decision 7); an agent's read names the agent, and the owner's read names none.

use super::{BackupState, Caller, OpError, PAGE, backup_state, gone};
use crate::storage::{AccountId, AccountStatus, Database, KeyKind, RefusedCount, StorageError};
use jiff::Timestamp;

/// The request of `accounts_and_sync_status`. Without a cursor the list starts at the first account.
#[derive(Debug, Default, serde::Serialize, serde::Deserialize, rmcp::schemars::JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
#[serde(deny_unknown_fields)]
pub(crate) struct SyncStatusRequest {
    /// The cursor the previous page gave.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) cursor: Option<AccountId>,
}

/// The answer of `accounts_and_sync_status`: one page of accounts, the cursor of the next page if there is one, how many accounts exist (ADR-0025 decision 10), the refused bank transactions still open, counted per connection and reason with a warning and no identifier, amount, or date (ADR-0023 decision 36), and the state of the backups.
#[derive(Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct SyncStatus {
    pub(crate) accounts: Vec<AccountStatus>,
    pub(crate) cursor: Option<AccountId>,
    pub(crate) total: u64,
    pub(crate) refused: Vec<RefusedCount>,
    pub(crate) backups: BackupState,
}

/// Lists each account, closed ones included, 50 at a time, with its connection's last successful update, error, need for repair, and initial import, counts the refused bank transactions still open, and gives the last backup and the last backup failure. A read-only or full key may read it (ADR-0025 decision 1), and so may the owner, on the owner socket (ADR-0025 decision 3). It warns when a connection is not read as planned or Plaid itself has not reached its bank for more than 48 hours, judged as the overview judges it, by `keys_stored` and at `now`, and when a connection's consent ends within 14 days.
pub(crate) async fn accounts_and_sync_status(
    database: &Database,
    caller: Caller,
    request: SyncStatusRequest,
    keys_stored: bool,
    now: Timestamp,
) -> Result<SyncStatus, OpError> {
    let agent = match caller {
        Caller::Agent(agent) if matches!(agent.kind, KeyKind::ReadOnly | KeyKind::Full) => {
            Some(agent)
        }
        Caller::Owner => None,
        Caller::Agent(_) => return Err(OpError::NotAllowed),
    };
    let (mut accounts, total, refused) = database
        .read(move |reader| {
            // One more than a page tells whether a next page exists.
            let accounts = reader.account_statuses(request.cursor, PAGE + 1, keys_stored, now)?;
            Ok::<_, StorageError>((
                accounts,
                reader.accounts_total()?,
                reader.refused_counts(None)?,
            ))
        })
        .await
        .map_err(gone)??;
    let cursor = if accounts.len() > PAGE {
        accounts.pop().map(|next| next.account.id)
    } else {
        None
    };
    let backups = backup_state(database).await?;
    match agent {
        Some(agent) => {
            tracing::info!(agent = %agent.name, op = "accounts_and_sync_status", count = accounts.len(), "read");
        }
        None => {
            tracing::info!(
                op = "accounts_and_sync_status",
                count = accounts.len(),
                "owner read"
            );
        }
    }
    Ok(SyncStatus {
        accounts,
        cursor,
        total,
        refused,
        backups,
    })
}

#[cfg(test)]
mod tests;
