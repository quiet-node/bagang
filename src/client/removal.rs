//! The owner command `bagang bank remove`, which shows what a removal ends and asks before it (ADR-0013 decision 13).

use super::{
    ENGINE_ERROR, Question, Terminals, UNREACHABLE, ask_owner, confirmed, refusal, shown_bank,
};
use crate::ops::{CheckRemovalRequest, OpError, RemoveConnectionRequest};
use crate::settings::Settings;
use crate::storage::{ConnectionId, RemovableConnection};
use std::io::{BufRead, Write};
use std::process::ExitCode;

/// The question of `bagang bank remove`.
const REMOVAL: Question = Question {
    asked: "Remove this bank? Answer yes or no [no]: ",
    declined: "Nothing was removed.",
    no_terminal: "Standard input or standard error is not a terminal, so the command cannot ask, and nothing was removed. To remove this bank, run the command again with --yes.",
};

/// What the command says when the connection is no longer as the command read it.
const REMOVAL_CHANGED: &str = "The connection changed after this command read it, so nothing was removed. Run the command again to see what a removal ends now.";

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

/// Runs `bagang bank remove` (ADR-0013 decision 13). It asks the server what the removal ends, writes that on `prompts`, and asks as [`confirmed`] says. Without a yes to a live connection it sends no removal, writes the refusal on `answers`, standard output, and exits 1. The removal carries what the server answered, and the server refuses it when the connection is no longer that, because an account was added, a sync stored a new name of the bank, or a restore put another connection in its place. A connection that does not exist, or was removed already, is answered by the server with no question.
pub(super) async fn remove_asking(
    settings: &Settings,
    connection: ConnectionId,
    yes: bool,
    terminals: Terminals,
    input: &mut impl BufRead,
    prompts: &mut impl Write,
    answers: &mut impl Write,
) -> anyhow::Result<ExitCode> {
    let check = CheckRemovalRequest { connection };
    let Some(checked) = ask_owner(settings, "check_remove_connection", &check).await? else {
        return Ok(ExitCode::from(UNREACHABLE));
    };
    if !checked.ok {
        return Ok(checked.print());
    }
    let shown: RemovableConnection = serde_json::from_value(checked.body["data"].clone())?;
    let refused = OpError::RemovalNotConfirmed { connection };
    if !shown.removed {
        let notice = removal_notice(connection, &shown);
        if !confirmed(&REMOVAL, &notice, yes, terminals, input, prompts)? {
            writeln!(answers, "{}", refusal(&refused))?;
            return Ok(ExitCode::from(ENGINE_ERROR));
        }
    }
    let request = RemoveConnectionRequest { connection, shown };
    let Some(removed) = ask_owner(settings, "remove_connection", &request).await? else {
        return Ok(ExitCode::from(UNREACHABLE));
    };
    if removed.code() == Some(refused.code()) {
        writeln!(prompts, "{REMOVAL_CHANGED}")?;
        writeln!(answers, "{}", refusal(&refused))?;
        return Ok(ExitCode::from(ENGINE_ERROR));
    }
    Ok(removed.print())
}

/// What the command says before it removes `connection`: its bank, how many open accounts close, and what a removal cannot give back.
pub(super) fn removal_notice(connection: ConnectionId, ends: &RemovableConnection) -> String {
    let bank = shown_bank(ends.institution.as_deref());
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
