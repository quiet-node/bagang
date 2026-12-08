//! The `bagang` program. It reads the environment and the release mark once and calls into the engine.

use bagang::app::{Startup, run};
use std::env;
use std::path::PathBuf;

fn main() -> anyhow::Result<()> {
    run(&Startup {
        data_dir: env::var_os("BAGANG_DATA_DIR").map(PathBuf::from),
        home: env::var_os("HOME").map(PathBuf::from),
        release_build: option_env!("BAGANG_RELEASE_BUILD") == Some("1"),
    })
}
