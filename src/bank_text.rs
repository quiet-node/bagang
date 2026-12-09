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
            .filter(|c| !c.is_control() && !invisible(*c))
            .take(SERVED_LIMIT)
            .collect();
        serializer.serialize_str(&cleaned)
    }
}

/// Whether `c` shows nothing, or breaks or reorders a line: a format character (Unicode category Cf) such as a zero-width space, a joiner, or a direction mark; a line or paragraph separator; a variation selector; the combining grapheme joiner; a Khmer inherent vowel; a Hangul filler; or a tag. Bank text and category and account names drop these and the control characters (Cc), by this one fixed rule that does not judge wording (ADR-0008 decisions 2 and 9).
pub(crate) fn invisible(c: char) -> bool {
    matches!(
        c,
        '\u{ad}'
            | '\u{34f}'
            | '\u{600}'..='\u{605}'
            | '\u{61c}'
            | '\u{6dd}'
            | '\u{70f}'
            | '\u{890}'..='\u{891}'
            | '\u{8e2}'
            | '\u{115f}'..='\u{1160}'
            | '\u{17b4}'..='\u{17b5}'
            | '\u{180b}'..='\u{180f}'
            | '\u{200b}'..='\u{200f}'
            | '\u{2028}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}'
            | '\u{3164}'
            | '\u{fe00}'..='\u{fe0f}'
            | '\u{feff}'
            | '\u{ffa0}'
            | '\u{fff0}'..='\u{fffb}'
            | '\u{110bd}'
            | '\u{110cd}'
            | '\u{13430}'..='\u{1343f}'
            | '\u{1bca0}'..='\u{1bca3}'
            | '\u{1d173}'..='\u{1d17a}'
            | '\u{e0000}'..='\u{e0fff}'
    )
}

impl fmt::Debug for BankText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[bank text]")
    }
}

#[cfg(test)]
mod tests;
