//! Bank text: text written by a third party, such as a transaction's description (ADR-0008).

use std::fmt;

/// Text received from a bank, held exactly as received. Its `Debug` prints `[bank text]` and it has no `Display`, so no message or log line can carry it (ADR-0008 decision 6).
///
/// The cleaned 200-character copy that agents receive is added with its first reader (#17).
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct BankText(String);

impl BankText {
    pub(crate) fn new(text: String) -> Self {
        Self(text)
    }

    /// The text exactly as received, for the `storage` module to write.
    #[cfg_attr(not(test), expect(dead_code, reason = "called from #32"))]
    pub(crate) fn as_received(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for BankText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[bank text]")
    }
}

#[cfg(test)]
mod tests;
