//! The `bagang` program. It reads the environment, the release mark, and the command line once and calls into the engine.

use bagang::app::{Cli, Startup, refuse_switched_off, run};
use bagang::secret::Secret;
use clap::Parser;
use std::env;
use std::path::PathBuf;
use std::process::ExitCode;

fn main() -> anyhow::Result<ExitCode> {
    let args: Vec<_> = env::args_os().collect();
    if let Some(refused) = refuse_switched_off(&args) {
        return Ok(refused);
    }
    let cli = Cli::parse_from(args);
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
