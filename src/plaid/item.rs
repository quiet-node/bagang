//! A connection's accounts, its state, and its removal (ADR-0013 decisions 5, 6, and 13).

use super::{ForConnection, PlaidClient, PlaidCode, PlaidError, WireError};
use crate::secret::Secret;

/// The accounts of one connection, with its institution as Plaid reports it (ADR-0023 decision 1).
#[derive(Debug)]
#[cfg_attr(not(test), expect(dead_code, reason = "called from #31"))]
pub(crate) struct Accounts {
    pub(crate) item_id: String,
    pub(crate) institution_id: Option<String>,
    pub(crate) institution_name: Option<String>,
    pub(crate) accounts: Vec<Account>,
}

/// One account. `mask` is the last digits of the account number as Plaid reports them, when it does.
#[derive(Debug)]
#[cfg_attr(not(test), expect(dead_code, reason = "called from #31"))]
pub(crate) struct Account {
    pub(crate) account_id: String,
    pub(crate) name: String,
    pub(crate) mask: Option<String>,
}

/// The state Plaid reports for a connection.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ConnectionState {
    Healthy,
    /// The owner must sign in again: Plaid's `ITEM_LOGIN_REQUIRED` (ADR-0013 decision 6).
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
    #[serde(default)]
    institution_id: Option<String>,
    #[serde(default)]
    institution_name: Option<String>,
}

#[derive(serde::Deserialize)]
struct ItemResponse {
    item: WireItemState,
}

#[derive(serde::Deserialize)]
struct WireItemState {
    error: Option<WireError>,
}

impl PlaidClient {
    /// Reads the accounts of a connection.
    #[cfg_attr(not(test), expect(dead_code, reason = "called from #31"))]
    pub(crate) async fn accounts(&self, access_token: &Secret) -> Result<Accounts, PlaidError> {
        let request = ForConnection {
            access_token: access_token.expose(),
        };
        let response: AccountsResponse = self.call("/accounts/get", &request).await?;
        Ok(Accounts {
            item_id: response.item.item_id,
            institution_id: response.item.institution_id,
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

    /// Reads the state of a connection.
    #[cfg_attr(not(test), expect(dead_code, reason = "called from #32"))]
    pub(crate) async fn connection_state(
        &self,
        access_token: &Secret,
    ) -> Result<ConnectionState, PlaidError> {
        let request = ForConnection {
            access_token: access_token.expose(),
        };
        let response: ItemResponse = self.call("/item/get", &request).await?;
        Ok(match response.item.error.map(WireError::code) {
            None => ConnectionState::Healthy,
            Some(Some(code)) if code.as_str() == "ITEM_LOGIN_REQUIRED" => {
                ConnectionState::NeedsRepair
            }
            Some(code) => ConnectionState::Failing { code },
        })
    }

    /// Removes a connection at Plaid. Its access token stops working.
    #[cfg_attr(not(test), expect(dead_code, reason = "called from #31"))]
    pub(crate) async fn remove(&self, access_token: &Secret) -> Result<(), PlaidError> {
        let request = ForConnection {
            access_token: access_token.expose(),
        };
        self.post("/item/remove", &request).await.map(drop)
    }
}

#[cfg(test)]
mod tests;
