//! The one wrapper for secret values: agent keys, Plaid keys, and access tokens (ADR-0007 decision 6). Its `Debug` and `Display` print `[redacted]`, so a secret never reaches a log line or an error message by formatting.

use std::fmt;

/// A secret value. Only [`Secret::expose`] gives its text.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(String);

impl Secret {
    pub fn new(text: String) -> Self {
        Self(text)
    }

    /// The secret's text. A caller uses it only where the secret must leave the engine or reach Plaid: hashing it, showing a new key once, sending it in a header or a request, or writing it to the key file or the database.
    pub(crate) fn expose(&self) -> &str {
        &self.0
    }
}

impl<'de> serde::Deserialize<'de> for Secret {
    /// Reads a secret from a JSON string, so a key in a request never sits in a plain `String` past its parsing.
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer).map(Self)
    }
}

/// Writes the secret's text into a request the command-line tool sends to the engine. Only a request field that carries a secret to the engine names it, with `serialize_with`; a secret has no `Serialize` of its own, so no answer can hold one by mistake.
pub(crate) fn send<S: serde::Serializer>(
    secret: &Secret,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(secret.expose())
}

/// [`send`] for a field that can be empty: `None` is written as null.
pub(crate) fn send_optional<S: serde::Serializer>(
    secret: &Option<Secret>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    match secret {
        Some(secret) => send(secret, serializer),
        None => serializer.serialize_none(),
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
