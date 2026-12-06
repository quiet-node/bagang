//! Bagang: a budgeting engine built for AI agents.

#[allow(dead_code)]
fn x() {}

#[cfg(test)]
mod tests {
    #[test]
    fn package_is_named_bagang() {
        assert_eq!(env!("CARGO_PKG_NAME"), "bagang");
    }
}
