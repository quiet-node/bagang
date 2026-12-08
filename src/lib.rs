//! Bagang: a budgeting engine built for AI agents.

pub mod app;
mod money;
mod settings;

#[cfg(test)]
mod tests {
    #[test]
    fn package_is_named_bagang() {
        assert_eq!(env!("CARGO_PKG_NAME"), "bagang");
    }
}
