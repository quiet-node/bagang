//! The address of a local stand-in for Plaid, which a development build may call in place of Plaid.

use std::net::SocketAddr;

/// A loopback IP address and a port. The engine sends the Plaid keys and access tokens to it, so the type holds no other address.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct StandIn(SocketAddr);

impl StandIn {
    /// Reads `text`, such as `127.0.0.1:9000` or `[::1]:9000`.
    pub(crate) fn parse(text: &str) -> Option<Self> {
        text.parse().ok().map(Self)
    }

    /// The start of the address of every call to the stand-in.
    pub(super) fn base(self) -> String {
        format!("http://{}", self.0)
    }
}

#[cfg(test)]
mod tests;
