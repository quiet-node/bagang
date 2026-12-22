//! The address of a local stand-in for Plaid, which a development build may call in place of Plaid.

use std::net::SocketAddr;

/// A loopback IP address and a port. The engine sends the Plaid keys and access tokens to it, so the type holds no other address.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct StandIn(SocketAddr);

impl StandIn {
    /// Reads `text`, such as `127.0.0.1:9000` or `[::1]:9000`. It is `None` for a host name, which is never resolved, for an address of another computer, for port 0, and for anything around the address and the port.
    pub(crate) fn parse(text: &str) -> Option<Self> {
        let address: SocketAddr = text.parse().ok()?;
        let scoped = matches!(address, SocketAddr::V6(v6) if v6.scope_id() != 0);
        (address.ip().is_loopback() && address.port() != 0 && !scoped).then_some(Self(address))
    }

    /// The start of the address of every call to the stand-in.
    pub(super) fn base(self) -> String {
        format!("http://{}", self.0)
    }
}

#[cfg(test)]
mod tests;
