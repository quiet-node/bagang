//! Bagang: a budgeting engine built for AI agents.

#[cfg(test)]
mod tests {
    #[test]
    fn package_is_named_bagang() {
        assert_eq!(env!("CARGO_PKG_NAME"), "bagang");
    }
}
// Throwaway line for the proof of ticket #8.
