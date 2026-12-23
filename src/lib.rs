//! Bagang: a budgeting engine built for AI agents.

pub mod app;
mod bank_text;
#[cfg(test)]
mod captured_log;
mod client;
mod data_folder;
mod import;
mod key_file;
mod money;
mod ops;
mod plaid;
#[cfg(test)]
mod proptest_cases;
mod scheduler;
pub mod secret;
mod server;
mod settings;
mod sign_in;
mod storage;
mod sync;
#[cfg(test)]
mod testing;

#[cfg(test)]
mod tests {
    #[test]
    fn package_is_named_bagang() {
        assert_eq!(env!("CARGO_PKG_NAME"), "bagang");
    }
}
