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
