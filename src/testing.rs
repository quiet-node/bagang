//! Helpers shared by the tests of every module.

use std::io::Write;
use std::sync::{Arc, LazyLock, Mutex};
use tracing::Dispatch;
use tracing::subscriber::{DefaultGuard, NoSubscriber};

/// Whether an invariant test waives one of its checks for this case, until the open `money-loss` ticket `issue` is fixed.
///
/// An invariant test skips or weakens a check only through this function, with `issue` written as a number at the call, so a search for its name finds every exemption and the ticket each one waits on (issue #214). It returns `applies`; a call that names no ticket or gives no reason panics.
pub(crate) fn exempt_until_fixed(issue: u32, reason: &str, applies: bool) -> bool {
    assert!(issue > 0, "an exemption cites a ticket");
    assert!(!reason.trim().is_empty(), "an exemption says why");
    applies
}

/// The lines captured by [`capture`]: a log writer that keeps every line in memory.
#[derive(Clone, Default)]
pub(crate) struct Captured(Arc<Mutex<Vec<u8>>>);

impl Write for Captured {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Captured {
    /// Every line captured so far.
    pub(crate) fn text(&self) -> String {
        String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
    }
}

/// A second subscriber beside the one of a capture, which wants no line and stays registered until the process ends.
///
/// While only one is registered, tracing asks just the default subscriber of the thread that runs a log statement first whether it wants the lines, and keeps the answer for every thread. A thread that captures nothing then turns the statement off for the test that captures. With two registered, tracing asks both (issue #369).
static SECOND_SUBSCRIBER: LazyLock<Dispatch> =
    LazyLock::new(|| Dispatch::new(NoSubscriber::default()));

/// Keeps every log line of this thread until the guard is dropped. A test that captures its log always uses this function.
pub(crate) fn capture() -> (Captured, DefaultGuard) {
    LazyLock::force(&SECOND_SUBSCRIBER);
    let captured = Captured::default();
    let writer = captured.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(move || writer.clone())
        .with_max_level(tracing::Level::TRACE)
        .finish();
    (captured, tracing::subscriber::set_default(subscriber))
}

#[cfg(test)]
mod tests;
