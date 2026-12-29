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

    /// Whether this text contains the merchant text of `rule`, ignoring case, repeated spaces, and control and invisible characters (ADR-0004 decision 1).
    pub(crate) fn matches(&self, rule: &RuleText) -> bool {
        self.matching().matches(rule)
    }

    /// This text in its matching form, built once to test it against many rules.
    pub(crate) fn matching(&self) -> MatchingText {
        MatchingText(matching_form(&self.0))
    }
}

/// Bank text in the form in which it is matched (ADR-0004 decision 1). Testing it against each rule folds the text no further. Like [`BankText`], it has no `Display`.
pub(crate) struct MatchingText(String);

impl MatchingText {
    /// Whether this text contains the merchant text of `rule`, both in their matching form.
    pub(crate) fn matches(&self, rule: &RuleText) -> bool {
        self.0.contains(&rule.folded)
    }
}

/// The most characters of bank text an agent receives (ADR-0008 decision 4).
const SERVED_LIMIT: usize = 200;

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

/// The form in which merchant text is matched and compared (ADR-0004 decisions 1 and 3): cleaned, each run of spaces made one space, and upper and lower case folded beyond ASCII by `fold_case`.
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
    // Each character on its own: a whole-string lower case writes a final sigma at the end of a word, so a rule that ends in Σ would not match the same letters inside a longer word.
    fold_case(&spaced)
}

/// `text` with upper and lower case folded beyond ASCII, each character on its own, so a sigma folds to σ wherever it stands. Lower case, then upper case, then lower case: the upper case folds a letter such as ß with its upper-case spelling SS, and the first lower case sends a capital ẞ to ß first, so a second fold changes nothing.
pub(crate) fn fold_case(text: &str) -> String {
    text.chars()
        .flat_map(char::to_lowercase)
        .flat_map(char::to_uppercase)
        .flat_map(char::to_lowercase)
        .collect()
}

/// True for a character an agent or the owner's terminal receives: neither a control character nor an invisible one.
pub(crate) fn shown(c: char) -> bool {
    !c.is_control() && !invisible(c)
}

/// Whether `name`, the name of a bank, leaves a letter or a digit to read once its control and invisible characters are dropped. One that does not counts as no name.
pub(crate) fn readable(name: &str) -> bool {
    name.chars().any(|c| shown(c) && c.is_alphanumeric())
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
