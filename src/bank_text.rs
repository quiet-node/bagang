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

    /// Whether this text contains the merchant text of `rule`, ignoring case, repeated spaces, and control and invisible characters (ADR-0004 decision 1).
    pub(crate) fn matches(&self, rule: &RuleText) -> bool {
        matching_form(&self.0).contains(&rule.folded)
    }

    /// The copy an agent receives: control and invisible characters removed, cut at 200 characters (ADR-0008 decisions 2 and 4).
    fn cleaned(&self) -> String {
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

/// Bank text an agent sends, such as the merchant text of a rule: read as given, and held as bank text from then on.
impl<'de> serde::Deserialize<'de> for BankText {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer).map(Self)
    }
}

impl rmcp::schemars::JsonSchema for BankText {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        String::schema_name()
    }

    fn json_schema(generator: &mut rmcp::schemars::SchemaGenerator) -> rmcp::schemars::Schema {
        String::json_schema(generator)
    }
}

impl serde::Serialize for BankText {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.cleaned())
    }
}

/// The fewest characters of merchant text in a rule, counted in its matching form (ADR-0004 decision 3).
const RULE_TEXT_MIN: usize = 3;

/// The merchant text of a rule: bank text an agent named, held cleaned of control and invisible characters, with its matching form. Like [`BankText`], its `Debug` prints `[bank text]` and it has no `Display`.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct RuleText {
    text: BankText,
    folded: String,
}

/// Merchant text whose matching form is under 3 characters.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct RuleTextTooShort;

impl RuleText {
    /// The rule text an agent named: cleaned, and at least 3 characters in its matching form, with repeated spaces counted as one (ADR-0004 decision 3).
    pub(crate) fn new(merchant: &str) -> Result<Self, RuleTextTooShort> {
        let cleaned: String = merchant.chars().filter(|c| shown(*c)).collect();
        let rule = Self::stored(cleaned);
        if rule.folded.chars().count() < RULE_TEXT_MIN {
            return Err(RuleTextTooShort);
        }
        Ok(rule)
    }

    /// A rule's text as the `storage` module wrote it, already cleaned.
    pub(crate) fn stored(text: String) -> Self {
        let folded = matching_form(&text);
        Self {
            text: BankText::new(text),
            folded,
        }
    }

    /// The cleaned text, as agents receive it in `bank_text`, and for the `storage` module to write.
    pub(crate) fn text(&self) -> &BankText {
        &self.text
    }

    /// The matching form, for the `storage` module to write and compare: two rules have the same text when these are equal.
    pub(crate) fn folded(&self) -> &str {
        &self.folded
    }
}

impl fmt::Debug for RuleText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[bank text]")
    }
}

/// The form in which merchant text is matched and compared (ADR-0004 decisions 1 and 3): cleaned, each run of spaces made one space, and upper and lower case folded beyond ASCII, upper case first so that a letter such as ß folds with its upper-case spelling.
fn matching_form(text: &str) -> String {
    let mut spaced = String::with_capacity(text.len());
    let mut after_space = false;
    for c in text.chars().filter(|c| shown(*c)) {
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
