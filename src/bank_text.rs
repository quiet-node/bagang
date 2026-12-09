//! Bank text: text written by a third party, such as a transaction's description (ADR-0008).

use std::fmt;

/// The most characters of bank text an agent receives (ADR-0008 decision 4).
pub(crate) const AGENT_LIMIT: usize = 200;

/// Text received from a bank, held exactly as received. Its `Debug` prints `[bank text]` and it has no `Display`, so no message or log line can carry it (ADR-0008 decision 6). It serializes the cleaned copy cut at 200 characters, for agent responses only; storage writes the text as received.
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

    /// The copy an agent receives: control and invisible characters removed, cut at 200 characters (ADR-0008 decisions 2 and 4).
    pub(crate) fn cleaned(&self) -> String {
        self.0
            .chars()
            .filter(|c| shown(*c))
            .take(AGENT_LIMIT)
            .collect()
    }
}

impl fmt::Debug for BankText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[bank text]")
    }
}

impl serde::Serialize for BankText {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.cleaned())
    }
}

/// `text` with control and invisible characters removed, not cut.
pub(crate) fn clean(text: &str) -> String {
    text.chars().filter(|c| shown(*c)).collect()
}

/// The form in which merchant text is matched and compared (ADR-0004 decisions 1 and 3): cleaned, each run of spaces made one space, and upper and lower case folded beyond ASCII, upper case first so that a letter such as ß folds with its upper-case spelling.
pub(crate) fn matching_form(text: &str) -> String {
    let mut spaced = String::with_capacity(text.len());
    let mut after_space = false;
    for c in clean(text).chars() {
        if c.is_whitespace() {
            if !after_space {
                spaced.push(' ');
            }
            after_space = true;
        } else {
            spaced.push(c);
            after_space = false;
        }
    }
    spaced.to_uppercase().to_lowercase()
}

/// True for a character an agent receives: neither a control character nor an invisible one.
fn shown(c: char) -> bool {
    !c.is_control() && !invisible(c)
}

/// Characters that show nothing, or that break or reorder a line: format characters such as zero-width spaces, joiners, and direction marks; line and paragraph separators; variation selectors; fillers; and tags.
pub(crate) fn invisible(c: char) -> bool {
    matches!(
        c,
        '\u{00AD}'
            | '\u{034F}'
            | '\u{061C}'
            | '\u{115F}'
            | '\u{1160}'
            | '\u{17B4}'
            | '\u{17B5}'
            | '\u{180B}'..='\u{180F}'
            | '\u{200B}'..='\u{200F}'
            | '\u{2028}'..='\u{202E}'
            | '\u{2060}'..='\u{206F}'
            | '\u{3164}'
            | '\u{FE00}'..='\u{FE0F}'
            | '\u{FEFF}'
            | '\u{FFA0}'
            | '\u{FFF0}'..='\u{FFFB}'
            | '\u{1D173}'..='\u{1D17A}'
            | '\u{E0000}'..='\u{E0FFF}'
    )
}

#[cfg(test)]
mod tests;
