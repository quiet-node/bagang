use super::exempt_until_fixed;

#[test]
fn an_exemption_applies_exactly_where_its_condition_holds() {
    assert!(exempt_until_fixed(1, "a known money bug", true));
    assert!(!exempt_until_fixed(1, "a known money bug", false));
}

#[test]
#[should_panic(expected = "an exemption cites a ticket")]
fn an_exemption_with_no_ticket_is_refused() {
    exempt_until_fixed(0, "a known money bug", true);
}

#[test]
#[should_panic(expected = "an exemption says why")]
fn an_exemption_with_no_reason_is_refused() {
    exempt_until_fixed(1, "", true);
}

#[test]
#[should_panic(expected = "an exemption says why")]
fn an_exemption_whose_reason_is_only_spaces_is_refused() {
    exempt_until_fixed(1, "  ", false);
}
