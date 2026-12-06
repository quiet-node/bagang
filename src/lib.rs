//! Bagang: a budgeting engine built for AI agents.
//!
//! ```ignore
//! let x = 1;
//! ```

#[cfg(test)]
mod tests {
    #[test]
    fn package_is_named_bagang() {
        assert_eq!(env!("CARGO_PKG_NAME"), "bagang");
    }
}
