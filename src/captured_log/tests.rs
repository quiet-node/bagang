use super::capture;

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
