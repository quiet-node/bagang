//! Accounts (ADR-0024 decisions 12 and 13, ADR-0023 decision 1): the owner commands that list accounts, create an account with no provider, and close an account.

use super::categories::clean;
use super::{Caller, OpError, PAGE, gone, not_plaid_only, owner_only};
use crate::storage::{
    Account, AccountId, Actor, BatchId, Database, Mode, NewBatch, Operation, StorageError,
};

/// The request of `list_accounts`. Without a cursor the list starts at the first account.
#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ListAccountsRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) cursor: Option<AccountId>,
}

/// The answer of `list_accounts`: one page, the cursor of the next page if there is one, and how many accounts exist (ADR-0025 decision 10).
#[derive(Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct AccountList {
    pub(crate) accounts: Vec<Account>,
    pub(crate) cursor: Option<AccountId>,
    pub(crate) total: u64,
}

/// The request of `create_account`: the account's name. An account the owner creates has no provider; file import feeds it. Refused while [`super::PLAID_ONLY`] is set.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct CreateAccountRequest {
    pub(crate) name: String,
}

/// The request of `close_account`.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct CloseAccountRequest {
    pub(crate) id: AccountId,
}

/// The answer of `close_account`: false when the account was already closed, and nothing changed; and the owner batch that closed it, which the owner undo command names, or none when nothing changed.
#[derive(Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct ClosedAccount {
    pub(crate) closed: bool,
    pub(crate) batch: Option<BatchId>,
}

/// Lists the accounts, closed ones included, 50 at a time. An owner command (ADR-0025 decision 3).
pub(crate) async fn list_accounts(
    database: &Database,
    caller: Caller,
    request: ListAccountsRequest,
) -> Result<AccountList, OpError> {
    owner_only(&caller)?;
    let (mut accounts, total) = database
        .read(move |reader| {
            // One more than a page tells whether a next page exists.
            let accounts = reader.accounts(request.cursor, PAGE + 1)?;
            Ok::<_, StorageError>((accounts, reader.accounts_total()?))
        })
        .await
        .map_err(gone)??;
    let cursor = if accounts.len() > PAGE {
        accounts.pop().map(|next| next.id)
    } else {
        None
    };
    Ok(AccountList {
        accounts,
        cursor,
        total,
    })
}

/// Creates an open account with no provider in one owner batch. It cannot be undone; an account created by mistake is closed (ADR-0024 decision 13). The name is cleaned as a category name is: control and invisible characters are removed and the ends trimmed, leaving 1 to 40 characters. An owner command.
pub(crate) async fn create_account(
    database: &Database,
    caller: Caller,
    request: CreateAccountRequest,
    now: jiff::Timestamp,
) -> Result<Account, OpError> {
    owner_only(&caller)?;
    not_plaid_only()?;
    let name = clean(&request.name).ok_or(OpError::AccountNameInvalid)?;
    let batch = NewBatch {
        actor: Actor::Owner,
        operation: Operation::CreateAccount,
        now,
    };
    let stored = name.clone();
    let (_, id) = database
        .write(batch, Mode::Save, move |journal| {
            journal.create_account(&stored)
        })
        .await
        .map_err(gone)??;
    Ok(Account {
        id,
        name,
        institution: None,
        last_four: None,
        closed: false,
    })
}

/// Closes an account in one owner batch. It keeps its history, and its transactions stay counted (ADR-0024 decision 13). Closing a closed account changes nothing and writes no batch. An account whose bank connection exists is refused, because removing the connection closes it, unless the bank's lists have left the account out for so long that the status warns about it. The status gives no such warning unless `keys_stored`, whether Plaid keys are stored. An owner command.
pub(crate) async fn close_account(
    database: &Database,
    caller: Caller,
    request: CloseAccountRequest,
    keys_stored: bool,
    now: jiff::Timestamp,
) -> Result<ClosedAccount, OpError> {
    owner_only(&caller)?;
    let batch = NewBatch {
        actor: Actor::Owner,
        operation: Operation::CloseAccount,
        now,
    };
    let (batch, closed) = database
        .write(batch, Mode::Save, move |journal| {
            journal.close_account(request.id, keys_stored)
        })
        .await
        .map_err(gone)??;
    Ok(ClosedAccount { closed, batch })
}

#[cfg(test)]
mod tests;
