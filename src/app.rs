//! The engine's entry point, called by `main` with what it read from the environment.

use crate::settings;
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

/// Loads the settings and reports where the engine would run.
pub fn run(startup: &Startup) -> anyhow::Result<()> {
    let settings = settings::load(
        startup.data_dir.as_deref(),
        startup.home.as_deref(),
        startup.release_build,
    )?;
    println!(
        "bagang {}: data folder {}, port {}",
        env!("CARGO_PKG_VERSION"),
        settings.data_dir.display(),
        settings.port
    );
    Ok(())
}
