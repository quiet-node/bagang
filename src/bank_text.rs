//! Bank text: text written by a third party, such as a transaction's description (ADR-0008).

use std::fmt;

/// Text received from a bank, held exactly as received. Its `Debug` prints `[bank text]` and it has no `Display`, so no message or log line can carry it (ADR-0008 decision 6). It serializes the cleaned copy that agents receive, and only agent responses serialize it.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct BankText(String);

impl BankText {
    pub(crate) fn new(text: String) -> Self {
        Self(text)
    }

    /// The text exactly as received, for the `storage` module to write.
    pub(crate) fn as_received(&self) -> &str {
        &self.0
    }
}

/// The most characters of bank text an agent receives (ADR-0008 decision 4).
const SERVED_LIMIT: usize = 200;

impl serde::Serialize for BankText {
    /// The cleaned copy: every invisible and control character removed, then cut at 200 characters (ADR-0008 decisions 2 and 4).
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let cleaned: String = self
            .0
            .chars()
            .filter(|c| !hidden(*c))
            .take(SERVED_LIMIT)
            .collect();
        serializer.serialize_str(&cleaned)
    }
}

/// Whether `c` is removed from the copy agents receive: a control character (Unicode category Cc), a format character (Cf), a line or paragraph separator, a variation selector, the combining grapheme joiner, or a Hangul filler. The rule is fixed and does not judge wording (ADR-0008 decision 2).
fn hidden(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            // Format characters (Cf), Unicode 16.
            '\u{ad}'
                | '\u{600}'..='\u{605}'
                | '\u{61c}'
                | '\u{6dd}'
                | '\u{70f}'
                | '\u{890}'..='\u{891}'
                | '\u{8e2}'
                | '\u{180e}'
                | '\u{200b}'..='\u{200f}'
                | '\u{202a}'..='\u{202e}'
                | '\u{2060}'..='\u{2064}'
                | '\u{2066}'..='\u{206f}'
                | '\u{feff}'
                | '\u{fff9}'..='\u{fffb}'
                | '\u{110bd}'
                | '\u{110cd}'
                | '\u{13430}'..='\u{1343f}'
                | '\u{1bca0}'..='\u{1bca3}'
                | '\u{1d173}'..='\u{1d17a}'
                | '\u{e0001}'
                | '\u{e0020}'..='\u{e007f}'
                // Line and paragraph separators.
                | '\u{2028}'..='\u{2029}'
                // Variation selectors and the combining grapheme joiner.
                | '\u{fe00}'..='\u{fe0f}'
                | '\u{e0100}'..='\u{e01ef}'
                | '\u{34f}'
                // Hangul fillers, which render as blank space.
                | '\u{115f}'..='\u{1160}'
                | '\u{3164}'
                | '\u{ffa0}'
        )
}

impl fmt::Debug for BankText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[bank text]")
    }
}

#[cfg(test)]
mod tests;
