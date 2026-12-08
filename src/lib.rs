//! Bagang: a budgeting engine built for AI agents.

pub mod app;
mod client;
mod data_folder;
mod money;
mod ops;
mod scheduler;
mod secret;
mod server;
mod settings;
mod storage;

#[cfg(test)]
mod tests {
    #[test]
    fn package_is_named_bagang() {
        assert_eq!(env!("CARGO_PKG_NAME"), "bagang");
    }
}
