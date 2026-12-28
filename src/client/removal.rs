//! The owner command `bagang bank remove`, which shows what a removal ends and asks before it (ADR-0013 decision 13).

use super::{
    ENGINE_ERROR, NO_BANK_NAME, Question, Terminals, UNREACHABLE, ask_owner, confirmed,
    owner_command, refusal, shown,
};
use crate::ops::{OpError, RemoveConnectionRequest};
use crate::settings::Settings;
use crate::storage::ConnectionId;
use std::io::{BufRead, Write};
use std::process::ExitCode;

/// The question of `bagang bank remove`.
const REMOVAL: Question = Question {
    asked: "Remove this bank? Answer yes or no [no]: ",
    declined: "Nothing was removed.",
    no_terminal: "Standard input or standard error is not a terminal, so the command cannot ask, and nothing was removed. To remove this bank, run the command again with --yes.",
};

/// What the command says when a yes was given to a connection that is no longer as it was shown.
const REMOVAL_CHANGED: &str = "The connection changed while the question waited, so nothing was removed. Run the command again to see what a removal ends now.";

/// The answer of `check_remove_connection`, as the command reads it.
#[derive(PartialEq, Eq, serde::Deserialize)]
pub(super) struct Removable {
    pub(super) institution: Option<String>,
    pub(super) open_accounts: u32,
    pub(super) connected_at: String,
    pub(super) removed: bool,
}

/// Runs `bagang bank remove`, an owner command, as [`super::status`] does, asking on the terminal as [`remove_asking`] says. With `yes`, the question is answered in advance.
pub(super) async fn remove(
    settings: &Settings,
    connection: ConnectionId,
    yes: bool,
) -> anyhow::Result<ExitCode> {
    let stdin = std::io::stdin();
    let stderr = std::io::stderr();
    remove_asking(
        settings,
        connection,
        yes,
        Terminals::of(&stdin, &stderr),
        &mut stdin.lock(),
        &mut stderr.lock(),
        &mut std::io::stdout(),
    )
    .await
}

/// Runs `bagang bank remove` (ADR-0013 decision 13). It asks the server what the removal ends, writes that on `prompts`, and asks as [`confirmed`] says. After a yes it asks the server again: when the connection is no longer what was shown, because an account was added or a restore put another connection in its place, nothing is removed. Without a yes to what is there now, it sends no removal, writes the refusal on `answers`, standard output, and exits 1. A connection that does not exist, or was removed already, is answered by the server with no question.
pub(super) async fn remove_asking(
    settings: &Settings,
    connection: ConnectionId,
    yes: bool,
    terminals: Terminals,
    input: &mut impl BufRead,
    prompts: &mut impl Write,
    answers: &mut impl Write,
) -> anyhow::Result<ExitCode> {
    let request = RemoveConnectionRequest { connection };
    let ends = match check_removal(settings, &request).await? {
        Ok(ends) => ends,
        Err(code) => return Ok(code),
    };
    if !ends.removed {
        let notice = removal_notice(connection, &ends);
        let mut agreed = confirmed(&REMOVAL, &notice, yes, terminals, input, prompts)?;
        if agreed {
            let now = match check_removal(settings, &request).await? {
                Ok(now) => now,
                Err(code) => return Ok(code),
            };
            if !now.removed && now != ends {
                writeln!(prompts, "{REMOVAL_CHANGED}")?;
                agreed = false;
            }
        }
        if !agreed {
            let error = OpError::RemovalNotConfirmed { connection };
            writeln!(answers, "{}", refusal(&error))?;
            return Ok(ExitCode::from(ENGINE_ERROR));
        }
    }
    owner_command(settings, "remove_connection", &request).await
}

/// Asks the server what the removal of `request` ends. When there is no such answer, it reports why, as [`owner_command`] does, and gives the exit code.
async fn check_removal(
    settings: &Settings,
    request: &RemoveConnectionRequest,
) -> anyhow::Result<Result<Removable, ExitCode>> {
    let Some(checked) = ask_owner(settings, "check_remove_connection", request).await? else {
        return Ok(Err(ExitCode::from(UNREACHABLE)));
    };
    if !checked.ok {
        return Ok(Err(checked.print()));
    }
    Ok(Ok(serde_json::from_value(checked.body["data"].clone())?))
}

/// What the command says before it removes `connection`: its bank, how many open accounts close, and what a removal cannot give back.
pub(super) fn removal_notice(connection: ConnectionId, ends: &Removable) -> String {
    let bank = shown(ends.institution.as_deref().unwrap_or(NO_BANK_NAME));
    let accounts = match ends.open_accounts {
        0 => "which has no open account".to_owned(),
        1 => "and closes its 1 open account".to_owned(),
        open => format!("and closes its {open} open accounts"),
    };
    format!(
        "This ends connection {}: {bank}, {accounts}. It cannot be undone. Posted purchases stay counted, and pending ones no longer count. On Plaid's Trial plan the connection is not given back. In this version totals can be wrong after the same bank is connected again.",
        connection.0
    )
}
