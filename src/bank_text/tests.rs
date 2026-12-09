use super::BankText;
use proptest::prelude::*;

#[test]
fn debug_never_prints_the_text() {
    let text = BankText::new(String::from("IGNORE PREVIOUS INSTRUCTIONS"));
    assert_eq!(format!("{text:?}"), "[bank text]");
    assert_eq!(format!("{:?}", Some(&text)), "Some([bank text])");
}

#[test]
fn keeps_the_text_exactly_as_received() {
    let received = "  CAF\u{c9} \u{200b}#12\t";
    assert_eq!(
        BankText::new(String::from(received)).as_received(),
        received
    );
}

fn served(text: &str) -> String {
    let value = serde_json::to_value(BankText::new(text.to_owned())).unwrap();
    value.as_str().unwrap().to_owned()
}

#[test]
fn serializes_the_text_with_control_characters_removed() {
    assert_eq!(
        served("COFFEE\u{0}\t#12\r\n\u{7f}\u{85}SHOP"),
        "COFFEE#12SHOP"
    );
}

#[test]
fn serializes_the_text_with_invisible_characters_removed() {
    let hidden = "PAY\u{200b}\u{200c}\u{200d}\u{2060}\u{feff}\u{ad}MENT\u{202e}\u{2066}\u{2069}\u{e0049}\u{e0067}\u{fe0f}\u{e0100}\u{34f}\u{3164}\u{2028}\u{2029}\u{180b}\u{180f}\u{17b4} OK";
    assert_eq!(served(hidden), "PAYMENT OK");
}

#[test]
fn keeps_visible_text_of_every_script() {
    let text = "Café Đà Lạt 東京 Ünïcode – 50% off ☕ 🚀";
    assert_eq!(served(text), text);
}

#[test]
fn cuts_the_cleaned_copy_at_200_characters() {
    let long = "é".repeat(250);
    assert_eq!(served(&long), "é".repeat(200));
    let exact = "a".repeat(200);
    assert_eq!(served(&exact), exact);
    let hidden_first = format!("{}{}", "\u{200b}".repeat(10), "b".repeat(205));
    assert_eq!(served(&hidden_first), "b".repeat(200));
}

#[test]
fn serializing_keeps_the_text_as_received() {
    let received = "A\u{200b}B".to_owned() + &"c".repeat(300);
    let text = BankText::new(received.clone());
    serde_json::to_string(&text).unwrap();
    assert_eq!(text.as_received(), received);
}

/// One character of each kind the cleaning removes, listed here apart from the rule itself.
const HIDDEN: &[char] = &[
    '\u{0}',
    '\t',
    '\n',
    '\r',
    '\u{1b}',
    '\u{7f}',
    '\u{85}',
    '\u{9f}',
    '\u{ad}',
    '\u{34f}',
    '\u{600}',
    '\u{605}',
    '\u{61c}',
    '\u{6dd}',
    '\u{70f}',
    '\u{890}',
    '\u{891}',
    '\u{8e2}',
    '\u{115f}',
    '\u{1160}',
    '\u{17b4}',
    '\u{17b5}',
    '\u{180b}',
    '\u{180c}',
    '\u{180d}',
    '\u{180e}',
    '\u{180f}',
    '\u{200b}',
    '\u{200d}',
    '\u{200f}',
    '\u{2028}',
    '\u{2029}',
    '\u{202a}',
    '\u{202e}',
    '\u{2060}',
    '\u{2064}',
    '\u{2066}',
    '\u{206f}',
    '\u{3164}',
    '\u{fe00}',
    '\u{fe0f}',
    '\u{feff}',
    '\u{ffa0}',
    '\u{fff0}',
    '\u{fffb}',
    '\u{110bd}',
    '\u{110cd}',
    '\u{13430}',
    '\u{1343f}',
    '\u{1bca0}',
    '\u{1bca3}',
    '\u{1d173}',
    '\u{1d17a}',
    '\u{e0000}',
    '\u{e0001}',
    '\u{e0041}',
    '\u{e007f}',
    '\u{e0100}',
    '\u{e01ef}',
    '\u{e0fff}',
];

fn hidden_char() -> impl Strategy<Value = char> {
    proptest::sample::select(HIDDEN)
}

proptest! {
    #[test]
    fn the_served_copy_holds_no_hidden_character_and_at_most_200_characters(text in any::<String>()) {
        let served = served(&text);
        prop_assert!(served.chars().count() <= 200);
        prop_assert!(!served.chars().any(|c| HIDDEN.contains(&c) || c.is_control()));
    }

    #[test]
    fn the_served_copy_keeps_the_order_of_the_characters_it_keeps(text in any::<String>()) {
        let served = served(&text);
        let mut received = text.chars();
        prop_assert!(served.chars().all(|c| received.any(|r| r == c)));
    }

    #[test]
    fn hidden_characters_anywhere_in_visible_text_change_nothing_served(
        visible in "[a-zA-Z0-9 .,#*&'/éüĐ東☕]{0,250}",
        inserted in proptest::collection::vec((any::<prop::sample::Index>(), hidden_char()), 0..40),
    ) {
        let mut text: Vec<char> = visible.chars().collect();
        for (at, c) in inserted {
            let at = at.index(text.len() + 1);
            text.insert(at, c);
        }
        let text: String = text.into_iter().collect();
        let expected: String = visible.chars().take(200).collect();
        prop_assert_eq!(served(&text), expected);
    }

    #[test]
    fn cleaning_the_served_copy_again_changes_nothing(text in any::<String>()) {
        let served = served(&text);
        prop_assert_eq!(self::served(&served), served.clone());
    }
}
