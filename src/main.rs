//! The `bagang` program. It reads the environment, the release mark, and the command line once and calls into the engine.

use bagang::app::{Cli, Startup, run};
use bagang::secret::Secret;
use clap::Parser;
use std::env;
use std::path::PathBuf;
use std::process::ExitCode;

fn main() -> anyhow::Result<ExitCode> {
    let cli = Cli::parse();
    run(
        &Startup {
            data_dir: env::var_os("BAGANG_DATA_DIR").map(PathBuf::from),
            home: env::var_os("HOME").map(PathBuf::from),
            release_build: option_env!("BAGANG_RELEASE_BUILD") == Some("1"),
            api_key: env::var_os("BAGANG_API_KEY")
                .map(|key| Secret::new(key.to_string_lossy().into_owned())),
        },
        cli.command,
    )
}

// Throwaway line: proves that product code runs the macOS tests.
