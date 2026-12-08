//! The engine's entry point, called by `main` with what it read from the environment.

use crate::settings;
use crate::storage::{self, Opened};
use std::path::PathBuf;

/// What `main` reads once at startup: the environment and the release mark (ADR-0017 decision 16, ADR-0022 decision 5).
pub struct Startup {
    /// The value of `BAGANG_DATA_DIR`, if set.
    pub data_dir: Option<PathBuf>,
    /// The owner's home folder, from `HOME`.
    pub home: Option<PathBuf>,
    /// True only when the release workflow marked this build.
    pub release_build: bool,
}

/// Loads the settings, opens the database in the data folder, upgrading it if it needs it, and reports where the engine would run.
pub fn run(startup: &Startup) -> anyhow::Result<()> {
    let settings = settings::load(
        startup.data_dir.as_deref(),
        startup.home.as_deref(),
        startup.release_build,
    )?;
    let database = settings.data_dir.join(storage::DATABASE_FILE);
    match storage::open(&database)? {
        Opened::Ready(_) => {}
        Opened::Newer(newer) => return Err(newer.into()),
    }
    println!(
        "bagang {}: data folder {}, port {}, database {} at schema version {}",
        env!("CARGO_PKG_VERSION"),
        settings.data_dir.display(),
        settings.port,
        database.display(),
        storage::SCHEMA_VERSION
    );
    Ok(())
}
