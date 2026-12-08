//! The command-line tool's side of the owner channel: it sends an owner command over the owner socket and prints the answer (ADR-0010 decision 6, ADR-0025 decision 7).

use crate::ops::{StatusRequest, VERSION};
use crate::server::{OWNER_SOCKET, VERSION_HEADER};
use crate::settings::Settings;
use std::process::ExitCode;

/// The exit code for an answer that is an engine error.
const ENGINE_ERROR: u8 = 1;

/// The exit code when the engine cannot be reached.
const UNREACHABLE: u8 = 3;

/// Runs `bagang status`: prints the engine's answer and exits 0 on ok, 1 on an engine error, and 3 when the engine cannot be reached.
pub(crate) async fn status(settings: &Settings) -> anyhow::Result<ExitCode> {
    owner_command(settings, "status", &StatusRequest {}).await
}

/// Sends one owner command with its request, prints the answer's body, and returns the exit code.
async fn owner_command(
    settings: &Settings,
    command: &str,
    request: &impl serde::Serialize,
) -> anyhow::Result<ExitCode> {
    let socket = settings.data_dir.join(OWNER_SOCKET);
    let client = reqwest::Client::builder()
        .unix_socket(socket.as_path())
        .no_proxy()
        .build()?;
    let sent = client
        .post(format!("http://127.0.0.1/owner/{command}"))
        .header(VERSION_HEADER, VERSION)
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .body(serde_json::to_vec(request)?)
        .send()
        .await;
    let response = match sent {
        Ok(response) => response,
        Err(_) => {
            eprintln!(
                "cannot reach the engine on its owner socket {}; start it with bagang serve, or with brew services start bagang",
                socket.display()
            );
            return Ok(ExitCode::from(UNREACHABLE));
        }
    };
    let ok = response.status().is_success();
    println!("{}", response.text().await?);
    Ok(if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(ENGINE_ERROR)
    })
}
