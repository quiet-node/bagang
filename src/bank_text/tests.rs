use super::BankText;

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
    let hidden = "PAY\u{200b}\u{200c}\u{200d}\u{2060}\u{feff}\u{ad}MENT\u{202e}\u{2066}\u{2069}\u{e0049}\u{e0067}\u{fe0f}\u{e0100}\u{34f}\u{3164}\u{2028}\u{2029} OK";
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
