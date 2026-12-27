//! Tests that run the built `bagang` program: one test crate, so the helpers in `common` are shared without a dead-code allowance.

mod accounts;
mod backup;
mod bank;
mod common;
#[cfg(target_os = "linux")]
mod disk_full;
mod imports;
mod keys;
mod mcp;
mod operations;
mod plaid_only;
mod restore;
mod seed;
mod server;
mod skill;
mod stand_in;
mod startup;
mod stored_database;
mod upgrades;
