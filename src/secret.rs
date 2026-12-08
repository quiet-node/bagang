//! The one wrapper for secret values: agent keys, Plaid keys, and access tokens (ADR-0007 decision 6). Its `Debug` and `Display` print `[redacted]`, so a secret never reaches a log line or an error message by formatting.

use std::fmt;

/// A secret value. Only [`Secret::expose`] gives its text.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Secret(String);

impl Secret {
    pub(crate) fn new(text: String) -> Self {
        Self(text)
    }

    /// The secret's text. A caller uses it only where the secret must leave the engine: hashing it, or showing a new key once.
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
