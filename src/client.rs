//! The command-line tool's side of the owner channel: it sends an owner command over the owner socket and prints the answer (ADR-0010 decision 6, ADR-0025 decision 7).

use crate::app::{KeyCommand, Kind};
use crate::ops::{
    BackupRequest, CreateKeyRequest, ListKeysRequest, RemoveKeyRequest, RestoreRequest,
    StatusRequest, VERSION,
};
use crate::server::{OWNER_SOCKET, VERSION_HEADER};
use crate::settings::Settings;
use crate::storage::{KeyId, KeyKind};
use std::path::Path;
use std::process::ExitCode;

/// The exit code for an answer that is an engine error.
const ENGINE_ERROR: u8 = 1;

/// The exit code when the engine cannot be reached.
const UNREACHABLE: u8 = 3;

/// Runs `bagang status`: prints the engine's answer and exits 0 on ok, 1 on an engine error, and 3 when the engine cannot be reached.
pub(crate) async fn status(settings: &Settings) -> anyhow::Result<ExitCode> {
    owner_command(settings, "status", &StatusRequest {}).await
}

/// Runs `bagang backup`, an owner command, as [`status`] does.
pub(crate) async fn backup(settings: &Settings) -> anyhow::Result<ExitCode> {
    owner_command(settings, "backup", &BackupRequest {}).await
}

/// Runs `bagang restore`, an owner command, as [`status`] does. A relative path names a file in the folder the command runs in, so the server, which runs elsewhere, gets the full path.
pub(crate) async fn restore(settings: &Settings, file: &Path) -> anyhow::Result<ExitCode> {
    let file = std::path::absolute(file)?;
    owner_command(settings, "restore", &RestoreRequest { file }).await
}

/// Runs `bagang key create`, `list`, or `remove`, owner commands, as [`status`] does.
pub(crate) async fn key(settings: &Settings, command: KeyCommand) -> anyhow::Result<ExitCode> {
    match command {
        KeyCommand::Create { name, kind } => {
            let kind = match kind {
                Kind::ReadOnly => KeyKind::ReadOnly,
                Kind::Sorter => KeyKind::Sorter,
                Kind::Full => KeyKind::Full,
            };
            owner_command(settings, "create_key", &CreateKeyRequest { name, kind }).await
        }
        KeyCommand::List { cursor } => {
            let request = ListKeysRequest {
                cursor: cursor.map(KeyId),
            };
            owner_command(settings, "list_keys", &request).await
        }
        KeyCommand::Remove { id } => {
            owner_command(settings, "remove_key", &RemoveKeyRequest { id: KeyId(id) }).await
        }
    }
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
