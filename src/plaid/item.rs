//! A connection's accounts, its state, and its removal (ADR-0013 decisions 5, 6, and 13).

use super::{ForConnection, PlaidClient, PlaidCode, PlaidError, WireError};
use crate::secret::Secret;
use jiff::Timestamp;

/// The accounts of one connection, with its institution as Plaid reports it (ADR-0023 decision 1).
#[derive(Debug)]
pub(crate) struct Accounts {
    pub(crate) item_id: String,
    /// Plaid's identifier for the bank, when it names one.
    pub(crate) institution_id: Option<String>,
    pub(crate) institution_name: Option<String>,
    pub(crate) accounts: Vec<Account>,
}

/// One account. `mask` is the last digits of the account number as Plaid reports them, when it does.
#[derive(Debug)]
pub(crate) struct Account {
    pub(crate) account_id: String,
    pub(crate) name: String,
    pub(crate) mask: Option<String>,
}

/// What `/item/get` reports for a connection: its state, its bank, when its consent ends for a bank whose consent expires, and when Plaid last reached the bank.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct ItemState {
    /// Plaid's identifier for the bank, when it names one.
    pub(crate) institution_id: Option<String>,
    pub(crate) state: ConnectionState,
    /// `None` when Plaid reports no end.
    pub(crate) consent_expires_at: Result<Option<Timestamp>, UnreadableTime>,
    /// When Plaid last connected with the bank successfully, whether or not that brought new data. `None` when Plaid reports no time.
    pub(crate) provider_reached_at: Result<Option<Timestamp>, UnreadableTime>,
}

/// Plaid sent a time that cannot be read. It is not the same as no time.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct UnreadableTime;

/// The state Plaid reports for a connection.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ConnectionState {
    Healthy,
    /// The owner must sign in again: Plaid's `ITEM_LOGIN_REQUIRED` or `ACCESS_NOT_GRANTED` (ADR-0013 decision 6).
    NeedsRepair,
    /// Another error. `code` is Plaid's error code, when it gave one.
    Failing {
        code: Option<PlaidCode>,
    },
}

#[derive(serde::Deserialize)]
struct AccountsResponse {
    accounts: Vec<WireAccount>,
    item: WireItem,
}

#[derive(serde::Deserialize)]
struct WireAccount {
    account_id: String,
    name: String,
    mask: Option<String>,
}

#[derive(serde::Deserialize)]
struct WireItem {
    item_id: String,
    institution_id: Option<String>,
    institution_name: Option<String>,
}

#[derive(serde::Deserialize)]
struct ItemResponse {
    item: WireItemState,
    /// Plaid's record of its own updates from the bank. It is read as plain JSON, so a form the client does not know never fails the read.
    #[serde(default)]
    status: serde_json::Value,
}

#[derive(serde::Deserialize)]
struct WireItemState {
    institution_id: Option<String>,
    error: Option<WireError>,
    consent_expiration_time: Option<String>,
}

/// Plaid's identifier for a bank, or `None` when Plaid names none or an empty one.
pub(super) fn named(institution_id: Option<String>) -> Option<String> {
    institution_id.filter(|id| !id.is_empty())
}

impl PlaidClient {
    /// Reads the accounts of a connection.
    pub(crate) async fn accounts(&self, access_token: &Secret) -> Result<Accounts, PlaidError> {
        let request = ForConnection {
            access_token: access_token.expose(),
        };
        let response: AccountsResponse = self.call("/accounts/get", &request).await?;
        Ok(Accounts {
            item_id: response.item.item_id,
            institution_id: named(response.item.institution_id),
            institution_name: response.item.institution_name,
            accounts: response
                .accounts
                .into_iter()
                .map(|account| Account {
                    account_id: account.account_id,
                    name: account.name,
                    mask: account.mask,
                })
                .collect(),
        })
    }

    /// Reads the state of a connection, its bank, when its consent ends, and when Plaid last reached the bank. A time that cannot be read does not fail the read, because a field the client does not understand never causes a failure (ADR-0013 decision 2), and it is kept apart from no time, so it never clears a stored one.
    pub(crate) async fn connection_state(
        &self,
        access_token: &Secret,
    ) -> Result<ItemState, PlaidError> {
        let request = ForConnection {
            access_token: access_token.expose(),
        };
        let response: ItemResponse = self.call("/item/get", &request).await?;
        let consent_expires_at = response
            .item
            .consent_expiration_time
            .map(|time| time.parse().map_err(|_| UnreadableTime))
            .transpose();
        let provider_reached_at = match response
            .status
            .pointer("/transactions/last_successful_update")
        {
            None | Some(serde_json::Value::Null) => Ok(None),
            Some(time) => time
                .as_str()
                .and_then(|time| time.parse().ok())
                .map(Some)
                .ok_or(UnreadableTime),
        };
        let state = match response.item.error.map(WireError::code) {
            None => ConnectionState::Healthy,
            Some(Some(code))
                if matches!(code.as_str(), "ITEM_LOGIN_REQUIRED" | "ACCESS_NOT_GRANTED") =>
            {
                ConnectionState::NeedsRepair
            }
            Some(code) => ConnectionState::Failing { code },
        };
        Ok(ItemState {
            institution_id: named(response.item.institution_id),
            state,
            consent_expires_at,
            provider_reached_at,
        })
    }

    /// Removes a connection at Plaid. Its access token stops working.
    pub(crate) async fn remove(&self, access_token: &Secret) -> Result<(), PlaidError> {
        let request = ForConnection {
            access_token: access_token.expose(),
        };
        self.post("/item/remove", &request).await.map(drop)
    }
}

#[cfg(test)]
mod tests;
