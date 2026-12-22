//! The address of a local stand-in for Plaid, which a development build may call in place of Plaid.

use crate::settings::DEFAULT_PORT;
use std::net::SocketAddr;

/// A loopback IP address and a port. The engine sends the Plaid keys and access tokens to it, so the type holds no other address.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct StandIn(SocketAddr);

impl StandIn {
    /// Reads `text`, such as `127.0.0.1:9000` or `[::1]:9000`. It is `None` for a host name, which is never resolved, for an address of another computer, for port 0, for the port of a release build, which may be running on this computer, and for anything around the address and the port.
    pub(crate) fn parse(text: &str) -> Option<Self> {
        let address: SocketAddr = text.parse().ok()?;
        let scoped = matches!(address, SocketAddr::V6(v6) if v6.scope_id() != 0);
        let port_allowed = ![0, DEFAULT_PORT].contains(&address.port());
        (address.ip().is_loopback() && port_allowed && !scoped).then_some(Self(address))
    }

    /// The start of the address of every call to the stand-in.
    pub(super) fn base(self) -> String {
        format!("http://{}", self.0)
    }
}

#[cfg(test)]
mod tests;
