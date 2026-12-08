//! The one wrapper for a secret value: a Plaid key, an access token, or an agent key (ADR-0007 decision 6, issue #7).

use std::fmt;

/// A secret value. `Debug` and `Display` print `[redacted]`, and it derives nothing that could print or copy the value.
///
/// It can be read from JSON, so a token in a response never sits in a plain `String`.
#[derive(serde::Deserialize)]
#[serde(transparent)]
pub(crate) struct Secret(String);

impl Secret {
    #[cfg_attr(not(test), expect(dead_code, reason = "called from #31"))]
    pub(crate) fn new(value: String) -> Self {
        Self(value)
    }

    /// Reads the value. Call it only where the value is sent or stored, never to log or format it.
    pub(crate) fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[redacted]")
    }
}

impl fmt::Display for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[redacted]")
    }
}

#[cfg(test)]
mod tests;
