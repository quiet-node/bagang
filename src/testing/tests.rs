use super::{capture, exempt_until_fixed};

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

#[test]
fn a_captured_log_holds_a_line_that_a_thread_which_captures_nothing_logged_first() {
    fn log() {
        tracing::warn!("a line two tests log");
    }
    let (captured, _guard) = capture();
    std::thread::spawn(log).join().unwrap();
    assert_eq!(captured.text(), "", "another thread's line is not captured");
    log();
    let logged = captured.text();
    assert!(logged.contains("a line two tests log"), "{logged}");
}
