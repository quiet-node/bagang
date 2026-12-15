//! Helpers shared by the tests of every module.

/// Whether an invariant test waives one of its checks for this case, until the open `money-loss` ticket `issue` is fixed.
///
/// An invariant test skips or weakens a check only through this function, with `issue` written as a number at the call, so a search for its name finds every exemption and the ticket each one waits on (issue #214). It returns `applies`; a call that names no ticket or gives no reason panics.
pub(crate) fn exempt_until_fixed(issue: u32, reason: &str, applies: bool) -> bool {
    assert!(issue > 0, "an exemption cites a ticket");
    assert!(!reason.trim().is_empty(), "an exemption says why");
    applies
}

#[cfg(test)]
mod tests;
