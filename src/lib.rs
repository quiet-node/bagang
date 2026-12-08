//! Bagang: a budgeting engine built for AI agents.

pub mod app;
mod data_folder;
mod money;
mod ops;
mod settings;
mod storage;

#[cfg(test)]
mod tests {
    #[test]
    fn package_is_named_bagang() {
        assert_eq!(env!("CARGO_PKG_NAME"), "bagang");
    }
}
