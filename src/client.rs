//! The command-line tool's side of both channels: it sends an owner command over the owner socket, or an agent operation over HTTP to 127.0.0.1 with the key from `BAGANG_API_KEY`, and prints the answer (ADR-0010 decisions 5 and 6, ADR-0016 decisions 7 to 12, ADR-0025 decision 7).

use crate::app::{
    self, AccountCommand, BankCommand, CategoryCommand, FindArgs, ImportCommand, KeyCommand, Kind,
    Sign,
};
use crate::bank_text;
use crate::import::csv::{AmountColumns, DateFormat, Layout, SignRule};
use crate::money::Cents;
use crate::ops::{
    AnswerSignInRequest, BackupRequest, BankAccountsRequest, CategoriesRequest, Change,
    CloseAccountRequest, ConnectBankRequest, CorrectAccountRequest, CreateAccountRequest,
    CreateKeyRequest, EditCategoriesRequest, ExcludeImportRequest, FindRequest, HistoryRequest,
    ImportCsvRequest, ImportOfxRequest, ListAccountsRequest, ListKeysRequest, OpError,
    OverviewRequest, RemoveKeyRequest, RepairConnectionRequest, RestoreRequest,
    SetPlaidKeysRequest, SignInAnswer, SignInRequest, StatusRequest, SyncStatusRequest, VERSION,
    WorkQueueRequest,
};
use crate::plaid::Environment;
use crate::secret::Secret;
use crate::server::{OWNER_SOCKET, VERSION_HEADER};
use crate::settings::Settings;
use crate::storage::{
    AccountId, CategoryId, CategoryKind, CategoryRequestId, ConnectionId, ImportId, KeyId, KeyKind,
    Place, RuleId, SignInId, TransactionId, TransactionState,
};
use anyhow::Context;
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE, HeaderValue};
use std::io::{BufRead, Write};
use std::path::Path;
use std::process::ExitCode;

mod category_requests;
mod removal;

pub(crate) use category_requests::request;

/// The exit code for an answer that is an engine error.
const ENGINE_ERROR: u8 = 1;

/// The exit code when the engine cannot be reached.
const UNREACHABLE: u8 = 3;

/// How to start the server when the tool cannot reach it: by hand, or through the service the install script registers (ADR-0015 decision 4).
const START: &str = if cfg!(target_os = "macos") {
    "start it with bagang serve, or with launchctl kickstart gui/$(id -u)/com.github.quiet-node.bagang"
} else {
    "start it with bagang serve, or with systemctl --user start bagang.service"
};

/// Runs `bagang status`: prints the engine's answer and exits 0 on ok, 1 on an engine error, and 3 when the engine cannot be reached.
pub(crate) async fn status(settings: &Settings) -> anyhow::Result<ExitCode> {
    owner_command(settings, "status", &StatusRequest {}).await
}

/// Runs `bagang backup`, an owner command, as [`status`] does.
pub(crate) async fn backup(settings: &Settings) -> anyhow::Result<ExitCode> {
    owner_command(settings, "backup", &BackupRequest {}).await
}

/// Runs `bagang restore`, an owner command, as [`status`] does, asking on the terminal as [`restore_asking`] says. With `yes`, the question is answered in advance.
pub(crate) async fn restore(
    settings: &Settings,
    file: &Path,
    yes: bool,
) -> anyhow::Result<ExitCode> {
    let stdin = std::io::stdin();
    let stderr = std::io::stderr();
    restore_asking(
        settings,
        file,
        yes,
        Terminals::of(&stdin, &stderr),
        &mut stdin.lock(),
        &mut stderr.lock(),
        &mut std::io::stdout(),
    )
    .await
}

/// Runs `bagang restore`. A relative path names a file in the folder the command runs in, so the server, which runs elsewhere, gets the full path.
///
/// Before the restore runs, the server checks the backup. A refused check is printed as the answer, and no restore runs. When the restore would lose provider connections made after the backup, the command writes them on `prompts` and asks as [`confirmed`] says; `terminals` tells whether `input` and `prompts` are terminals. Unless the owner said yes, it sends no restore, writes the refusal on `answers`, standard output, and exits 1. Otherwise the restore names the connections the owner accepts to lose, and the server refuses it if it would lose any other (ADR-0017 decision 15).
async fn restore_asking(
    settings: &Settings,
    file: &Path,
    yes: bool,
    terminals: Terminals,
    input: &mut impl BufRead,
    prompts: &mut impl Write,
    answers: &mut impl Write,
) -> anyhow::Result<ExitCode> {
    let mut request = RestoreRequest {
        file: std::path::absolute(file)?,
        lose_connections: Vec::new(),
    };
    let Some(checked) = ask_owner(settings, "check_restore", &request).await? else {
        return Ok(ExitCode::from(UNREACHABLE));
    };
    if !checked.ok {
        return Ok(checked.print());
    }
    let checked: Checked = serde_json::from_value(checked.body["data"].clone())?;
    if let Some(notice) = lost_notice(&checked) {
        let lost: Vec<ConnectionId> = checked
            .lost_connections
            .iter()
            .map(|lost| lost.id)
            .collect();
        if !confirmed(&RESTORE, &notice, yes, terminals, input, prompts)? {
            let error = OpError::RestoreLosesConnections { connections: lost };
            writeln!(answers, "{}", refusal(&error))?;
            return Ok(ExitCode::from(ENGINE_ERROR));
        }
        request.lose_connections = lost;
    }
    owner_command(settings, "restore", &request).await
}

/// Whether the input the answer is read from and the output the question is written on are terminals.
#[derive(Clone, Copy, Debug)]
struct Terminals {
    input: bool,
    prompts: bool,
}

impl Terminals {
    fn of(stdin: &std::io::Stdin, stderr: &std::io::Stderr) -> Self {
        Self {
            input: rustix::termios::isatty(stdin),
            prompts: rustix::termios::isatty(stderr),
        }
    }
}

/// What [`confirmed`] says for one command, besides its notice.
struct Question {
    /// The question asked at a terminal.
    asked: &'static str,
    /// What follows any answer but yes.
    declined: &'static str,
    /// What the command says when it cannot ask.
    no_terminal: &'static str,
}

/// The question of `bagang restore`.
const RESTORE: Question = Question {
    asked: RESTORE_QUESTION,
    declined: NOT_RESTORED,
    no_terminal: NO_TERMINAL,
};

/// The question asked before a restore that loses provider connections.
const RESTORE_QUESTION: &str =
    "Restore anyway, and lose these connections? Answer yes or no [no]: ";

/// What the command says when the owner did not answer yes.
const NOT_RESTORED: &str = "Nothing was restored; the database is as it was.";

/// What the command says when it cannot ask, because standard input or standard error is not a terminal.
const NO_TERMINAL: &str = "Standard input or standard error is not a terminal, so the command cannot ask, and nothing was restored. To restore and lose these connections, run the command again with --yes.";

/// Writes `notice` on `prompts`, then decides whether the command runs: with `yes`, it runs with no question; unless both `input` and `prompts` are terminals, it does not, and `input` is never read; at a terminal, it asks once, and runs only on the answer yes, in any letter case, with white space around it ignored. Any other answer, an empty one, or the end of the input is no.
fn confirmed(
    question: &Question,
    notice: &str,
    yes: bool,
    terminals: Terminals,
    input: &mut impl BufRead,
    prompts: &mut impl Write,
) -> anyhow::Result<bool> {
    writeln!(prompts, "{notice}")?;
    if yes {
        return Ok(true);
    }
    if !(terminals.input && terminals.prompts) {
        writeln!(prompts, "{}", question.no_terminal)?;
        return Ok(false);
    }
    write!(prompts, "{}", question.asked)?;
    prompts.flush()?;
    // Read as bytes: an answer that is not valid text is an answer other than yes, not a failure.
    let mut answer = Vec::new();
    if input.read_until(b'\n', &mut answer)? == 0 {
        writeln!(prompts)?;
    }
    let confirmed = String::from_utf8_lossy(&answer)
        .trim()
        .eq_ignore_ascii_case("yes");
    if !confirmed {
        writeln!(prompts, "{}", question.declined)?;
    }
    Ok(confirmed)
}

/// The error envelope of `error`, as the server answers it, for a refusal the tool prints without asking the server (ADR-0025 decision 7).
fn refusal(error: &OpError) -> serde_json::Value {
    serde_json::json!({
        "ok": false,
        "error": {"code": error.code(), "message": error.to_string(), "hint": error.hint()},
    })
}

/// Prints the refusal `error` as an answer of the server is printed, and returns the exit code of an engine error.
pub(crate) fn print_refusal(error: &OpError) -> ExitCode {
    println!("{}", refusal(error));
    ExitCode::from(ENGINE_ERROR)
}

/// The fields of `check_restore`'s answer the command reads.
#[derive(serde::Deserialize)]
struct Checked {
    lost_connections: Vec<Lost>,
    notice: String,
}

/// A provider connection the restore loses, as the command reads it.
#[derive(serde::Deserialize)]
struct Lost {
    id: ConnectionId,
    accounts: Vec<StoredAccount>,
}

/// An account the engine holds, as the command reads it.
#[derive(serde::Deserialize)]
struct StoredAccount {
    id: AccountId,
    name: String,
    institution: Option<String>,
    last_four: Option<String>,
}

impl StoredAccount {
    /// The account as the owner reads it, with its identifier.
    fn text(&self) -> String {
        let (last_four, institution) = (self.last_four.as_deref(), self.institution.as_deref());
        format!(
            "account {}, {}",
            self.id.0,
            account_text(&self.name, last_four, institution)
        )
    }
}

/// An account's name, its last digits, and its bank, as the owner reads them. What is missing or blank is left out, and an account with no name is said to have none.
fn account_text(name: &str, last_four: Option<&str>, institution: Option<&str>) -> String {
    let known = |text: &str| Some(shown(text).trim().to_owned()).filter(|text| !text.is_empty());
    let mut text = known(name).unwrap_or_else(|| "an account with no name".to_owned());
    if let Some(last_four) = last_four.and_then(known) {
        text.push_str(&format!(" ending in {last_four}"));
    }
    if let Some(institution) = institution.and_then(known) {
        text.push_str(&format!(" at {institution}"));
    }
    text
}

/// What the command says before a restore that loses provider connections: each one with its accounts, then the server's notice. `None` when the restore loses none.
fn lost_notice(checked: &Checked) -> Option<String> {
    if checked.lost_connections.is_empty() {
        return None;
    }
    let mut notice = String::from("This restore loses these provider connections:\n");
    for lost in &checked.lost_connections {
        let accounts: Vec<String> = lost.accounts.iter().map(StoredAccount::text).collect();
        let accounts = if accounts.is_empty() {
            "no account".to_owned()
        } else {
            accounts.join("; ")
        };
        notice.push_str(&format!("connection {}: {accounts}\n", lost.id.0));
    }
    notice.push_str(&shown(&checked.notice));
    Some(notice)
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

/// Runs `bagang account list`, `create`, or `close`, owner commands, as [`status`] does.
pub(crate) async fn account(
    settings: &Settings,
    command: AccountCommand,
) -> anyhow::Result<ExitCode> {
    match command {
        AccountCommand::List { cursor } => {
            let request = ListAccountsRequest {
                cursor: cursor.map(AccountId),
            };
            owner_command(settings, "list_accounts", &request).await
        }
        AccountCommand::Create { name } => {
            owner_command(settings, "create_account", &CreateAccountRequest { name }).await
        }
        AccountCommand::Close { id } => {
            let request = CloseAccountRequest { id: AccountId(id) };
            owner_command(settings, "close_account", &request).await
        }
    }
}

/// Runs `bagang bank keys`, `connect`, `cancel`, `repair`, `remove`, or `accounts`, owner commands, as [`status`] does.
///
/// `keys` asks for the environment and the two keys on the terminal, without showing the keys as they are typed, and sends them to the server, which checks them with Plaid and stores them only when they work (ADR-0007 decisions 1 and 3). `connect` runs as [`connect`] says, `repair` as [`repair`] says, `accounts` as [`bank_accounts`] says, and `remove` asks first, as [`removal::remove`] says.
pub(crate) async fn bank(settings: &Settings, command: BankCommand) -> anyhow::Result<ExitCode> {
    match command {
        BankCommand::Keys => {
            let request = keys_from_terminal()?;
            owner_command(settings, "set_plaid_keys", &request).await
        }
        BankCommand::Connect => connect(settings).await,
        BankCommand::Cancel { id } => {
            let request = SignInRequest { id: SignInId(id) };
            owner_command(settings, "cancel_sign_in", &request).await
        }
        BankCommand::Repair { connection } => repair(settings, connection).await,
        BankCommand::Remove { connection, yes } => {
            removal::remove(settings, ConnectionId(connection), yes).await
        }
        BankCommand::Accounts { connection } => {
            bank_accounts(
                settings,
                ConnectionId(connection),
                &mut std::io::stdin().lock(),
                &mut std::io::stderr(),
            )
            .await
        }
    }
}

/// Runs `bagang bank accounts`: writes the accounts of the bank on `prompts`, asks which one to correct as [`ask_correction`] says, and sends that one correction. An answer that names other accounts to look at is also written on `prompts` in words. When the owner corrects none, it prints the list as the answer.
async fn bank_accounts(
    settings: &Settings,
    connection: ConnectionId,
    input: &mut impl BufRead,
    prompts: &mut impl Write,
) -> anyhow::Result<ExitCode> {
    let request = BankAccountsRequest { connection };
    let Some(answered) = ask_owner(settings, "bank_accounts", &request).await? else {
        return Ok(ExitCode::from(UNREACHABLE));
    };
    if !answered.ok {
        return Ok(answered.print());
    }
    let listed: Vec<ListedAccount> =
        serde_json::from_value(answered.body["data"]["accounts"].clone())?;
    let Some(request) = ask_correction(&listed, input, prompts)? else {
        return Ok(answered.print());
    };
    let Some(answered) = ask_owner(settings, "correct_account", &request).await? else {
        return Ok(ExitCode::from(UNREACHABLE));
    };
    if answered.ok {
        let unsure = serde_json::from_value(answered.body["data"]["unsure"].clone())?;
        write_unsure(unsure, prompts)?;
    }
    Ok(answered.print())
}

/// Writes the accounts of `unsure` on `prompts` after [`UNSURE`], or nothing when there is none.
fn write_unsure(unsure: Vec<StoredAccount>, prompts: &mut impl Write) -> std::io::Result<()> {
    if unsure.is_empty() {
        return Ok(());
    }
    let unsure: Vec<String> = unsure.iter().map(StoredAccount::text).collect();
    writeln!(prompts, "{UNSURE}: {}", unsure.join("; "))
}

/// What `bagang bank accounts` says before the other accounts that may have reported a purchase of the corrected one.
const UNSURE: &str = "These accounts may have reported some of the same purchases. If the bank's account of one of them is wrong too, the total can be too high until you correct it with this command";

/// One account of a bank, as `bagang bank accounts` reads it.
#[derive(serde::Deserialize)]
struct ListedAccount {
    connection: ConnectionId,
    provider_account: String,
    ended: bool,
    name: String,
    last_four: Option<String>,
    account: StoredAccount,
    choices: Vec<StoredAccount>,
}

/// What `bagang bank accounts` says when the list is empty.
const NO_ACCOUNT: &str = "The engine holds no account of this bank.";

/// The error of an answer that is not one of the numbers a question lists.
const NOT_LISTED: &str = "the answer is not one of the listed numbers; nothing was corrected";

/// Writes the accounts of `listed` on `prompts` with the stored account each belongs to, asks which one to correct, then which account it belongs to instead, and reads both answers from `input`, a line each. `None` when the list is empty, or when the first answer is empty or the input ends there. Any other answer that is not a listed number is an error, and so is the end of the input at the second question.
fn ask_correction(
    listed: &[ListedAccount],
    input: &mut impl BufRead,
    prompts: &mut impl Write,
) -> anyhow::Result<Option<CorrectAccountRequest>> {
    if listed.is_empty() {
        writeln!(prompts, "{NO_ACCOUNT}")?;
        return Ok(None);
    }
    writeln!(
        prompts,
        "The bank's accounts, and the stored account each belongs to:"
    )?;
    for (index, bank) in listed.iter().enumerate() {
        writeln!(
            prompts,
            "{}. {}{}: belongs to {}",
            index + 1,
            account_text(&bank.name, bank.last_four.as_deref(), None),
            if bank.ended {
                " (no longer reported)"
            } else {
                ""
            },
            bank.account.text()
        )?;
    }
    write!(
        prompts,
        "Answer the number of the account to correct, or press Enter to change nothing: "
    )?;
    prompts.flush()?;
    let mut answer = String::new();
    if input.read_line(&mut answer)? == 0 {
        writeln!(prompts)?;
    }
    if answer.trim().is_empty() {
        return Ok(None);
    }
    let bank = listed_index(&answer)
        .and_then(|index| listed.get(index))
        .context(NOT_LISTED)?;
    writeln!(prompts, "It can belong to one of these instead:")?;
    for (index, choice) in bank.choices.iter().enumerate() {
        writeln!(prompts, "{}. {}", index + 1, choice.text())?;
    }
    writeln!(prompts, "{}. a new account", bank.choices.len() + 1)?;
    write!(prompts, "Answer the number of the right one: ")?;
    prompts.flush()?;
    let index = listed_index(&read_line(input)?).context(NOT_LISTED)?;
    let to = if index == bank.choices.len() {
        None
    } else {
        Some(bank.choices.get(index).context(NOT_LISTED)?.id)
    };
    Ok(Some(CorrectAccountRequest {
        connection: bank.connection,
        provider_account: bank.provider_account.clone(),
        from: bank.account.id,
        to,
    }))
}

/// The position in a list numbered from 1 that `answer` names.
fn listed_index(answer: &str) -> Option<usize> {
    answer.trim().parse::<usize>().ok()?.checked_sub(1)
}

/// Reads the Plaid keys through the guided prompt on the terminal.
fn keys_from_terminal() -> anyhow::Result<SetPlaidKeysRequest> {
    let stdin = std::io::stdin();
    let hidden = rustix::termios::isatty(&stdin);
    ask_keys(&mut stdin.lock(), &mut std::io::stderr(), hidden)
}

/// The answer of one owner command: whether it is ok, and its body.
struct Answered {
    ok: bool,
    body: serde_json::Value,
}

impl Answered {
    /// The error code of an answer that is an engine error.
    fn code(&self) -> Option<&str> {
        self.body["error"]["code"].as_str()
    }

    /// Prints the body on standard output, as [`escaped`] writes it.
    fn print_body(&self) {
        println!("{}", escaped(&self.body.to_string()));
    }

    /// Prints the body and returns the exit code for it.
    fn print(&self) -> ExitCode {
        self.print_body();
        if self.ok {
            ExitCode::SUCCESS
        } else {
            ExitCode::from(ENGINE_ERROR)
        }
    }
}

/// Sends one owner command and reads its answer, or `None` when the engine cannot be reached, which it reports on standard error.
async fn ask_owner(
    settings: &Settings,
    command: &str,
    request: &impl serde::Serialize,
) -> anyhow::Result<Option<Answered>> {
    let socket = settings.data_dir.join(OWNER_SOCKET);
    let client = reqwest::Client::builder()
        .unix_socket(socket.as_path())
        .no_proxy()
        .build()?;
    let sent = client
        .post(format!("http://127.0.0.1/owner/{command}"))
        .header(VERSION_HEADER, VERSION)
        .header(CONTENT_TYPE, "application/json")
        .body(serde_json::to_vec(request)?)
        .send()
        .await;
    let Ok(response) = sent else {
        eprintln!(
            "cannot reach the engine on its owner socket {}; {START}",
            socket.display()
        );
        return Ok(None);
    };
    let ok = response.status().is_success();
    let body = serde_json::from_slice(&response.bytes().await?)?;
    Ok(Some(Answered { ok, body }))
}

/// One page of `accounts_and_sync_status`, as the list of connected banks reads it.
#[derive(serde::Deserialize)]
struct SyncStatusPage {
    accounts: Vec<SuppliedAccount>,
    cursor: Option<AccountId>,
}

#[derive(serde::Deserialize)]
struct SuppliedAccount {
    institution: Option<String>,
    connection: Option<SupplyingConnection>,
}

#[derive(serde::Deserialize)]
struct SupplyingConnection {
    id: ConnectionId,
    removed_at: Option<String>,
}

/// How a bank is named whose accounts hold no name of it.
const NO_BANK_NAME: &str = "a bank with no name";

/// What `bagang bank connect` says before it opens a sign-in: each live connection of `accounts` with its bank, and what a second sign-in there can do. `None` when no bank is connected.
fn connected_notice(accounts: &[SuppliedAccount]) -> Option<String> {
    let banks: std::collections::BTreeMap<ConnectionId, String> = accounts
        .iter()
        .filter_map(|account| {
            let connection = account.connection.as_ref()?;
            let bank = shown_bank(account.institution.as_deref());
            connection
                .removed_at
                .is_none()
                .then_some((connection.id, bank))
        })
        .collect();
    if banks.is_empty() {
        return None;
    }
    let mut notice = String::from("These banks are already connected:\n");
    for (connection, bank) in banks {
        notice.push_str(&format!("connection {}: {}\n", connection.0, bank));
    }
    notice.push_str("A second sign-in at one of them can break its connection, and is refused when Plaid says it is the same bank. To sign in again there, run bagang bank repair <connection> instead. If the repair does not help, leave the bank connected: its posted purchases stay counted, and bagang sync-status --owner shows its state. One more account of that bank cannot be shared in this version.");
    Some(notice)
}

/// Runs `bagang bank connect` (ADR-0013 decision 5). It first lists the banks already connected. It then asks the server to start a sign-in, or to resume the open one, running the guided prompt for the Plaid keys first when none are stored. It prints the address on standard error, then asks the server every 5 seconds where the sign-in stands. Once it is answering, it asks on the terminal whether each new account with a closed match is that account, and sends the answers. The final answer is printed on standard output. The server holds the sign-in, so a command that is closed is resumed by running it again.
async fn connect(settings: &Settings) -> anyhow::Result<ExitCode> {
    let mut accounts = Vec::new();
    let mut request = SyncStatusRequest { cursor: None };
    loop {
        let Some(answered) = ask_owner(settings, "accounts_and_sync_status", &request).await?
        else {
            return Ok(ExitCode::from(UNREACHABLE));
        };
        if !answered.ok {
            return Ok(answered.print());
        }
        let page: SyncStatusPage = serde_json::from_value(answered.body["data"].clone())?;
        accounts.extend(page.accounts);
        if page.cursor.is_none() {
            break;
        }
        request.cursor = page.cursor;
    }
    if let Some(notice) = connected_notice(&accounts) {
        eprintln!("{notice}");
    }
    let Some(mut started) = ask_owner(settings, "connect_bank", &ConnectBankRequest {}).await?
    else {
        return Ok(ExitCode::from(UNREACHABLE));
    };
    if started.code() == Some("plaid_keys_missing") {
        let request = keys_from_terminal()?;
        let Some(stored) = ask_owner(settings, "set_plaid_keys", &request).await? else {
            return Ok(ExitCode::from(UNREACHABLE));
        };
        if !stored.ok {
            return Ok(stored.print());
        }
        let Some(again) = ask_owner(settings, "connect_bank", &ConnectBankRequest {}).await? else {
            return Ok(ExitCode::from(UNREACHABLE));
        };
        started = again;
    }
    if !started.ok {
        return Ok(started.print());
    }
    follow(settings, &started, "bagang bank connect", true).await
}

/// Runs `bagang bank repair` (ADR-0013 decision 6). It asks the server to start a sign-in in Plaid's update mode for the connection, or to resume the open one, prints the address on standard error, and waits as [`connect`] does. The server holds the sign-in, so a command that is closed is resumed by running it again.
async fn repair(settings: &Settings, connection: i64) -> anyhow::Result<ExitCode> {
    let request = RepairConnectionRequest {
        connection: ConnectionId(connection),
    };
    let Some(started) = ask_owner(settings, "repair_connection", &request).await? else {
        return Ok(ExitCode::from(UNREACHABLE));
    };
    if !started.ok {
        return Ok(started.print());
    }
    follow(
        settings,
        &started,
        &format!("bagang bank repair {connection}"),
        false,
    )
    .await
}

/// Follows the sign-in a command started: prints its address, naming `resume` as the command that resumes it, then asks the server every 5 seconds where it stands, answering a connect's questions on the terminal. The final answer is printed on standard output. `connects` is true for a connect, false for a repair.
async fn follow(
    settings: &Settings,
    started: &Answered,
    resume: &str,
    connects: bool,
) -> anyhow::Result<ExitCode> {
    let started: Started = serde_json::from_value(started.body["data"].clone())?;
    eprintln!("{}", address_notice(&started, resume));
    let request = SignInRequest { id: started.id };
    loop {
        let Some(answered) = ask_owner(settings, "sign_in", &request).await? else {
            return Ok(ExitCode::from(UNREACHABLE));
        };
        if !answered.ok {
            return Ok(answered.print());
        }
        let view: View = serde_json::from_value(answered.body["data"].clone())?;
        match view.state.as_str() {
            "waiting" => tokio::time::sleep(crate::sign_in::EVERY).await,
            "answering" => {
                let answers = {
                    let stdin = std::io::stdin();
                    ask_answers(&view.questions, &mut stdin.lock(), &mut std::io::stderr())?
                };
                let request = AnswerSignInRequest {
                    id: started.id,
                    answers,
                };
                let Some(finished) = ask_owner(settings, "answer_sign_in", &request).await? else {
                    return Ok(ExitCode::from(UNREACHABLE));
                };
                // The server finished it first, with no answer needed: show where it stands.
                if finished.code() == Some("sign_in_not_waiting") {
                    continue;
                }
                return Ok(finished.print());
            }
            "finished" => return Ok(answered.print()),
            "expired" => {
                eprintln!("{}", expired_notice(resume, connects));
                answered.print_body();
                return Ok(ExitCode::from(ENGINE_ERROR));
            }
            _ => {
                eprintln!(
                    "{}",
                    cancelled_notice(view.error_code.as_deref(), resume, connects)
                );
                answered.print_body();
                return Ok(ExitCode::from(ENGINE_ERROR));
            }
        }
    }
}

/// The fields of `connect_bank`'s answer the command reads.
#[derive(serde::Deserialize)]
struct Started {
    id: SignInId,
    url: String,
    expires_at: String,
}

/// The fields of `sign_in`'s answer the command reads.
#[derive(serde::Deserialize)]
struct View {
    state: String,
    questions: Vec<AskedAccount>,
    error_code: Option<String>,
}

/// One question of a sign-in, as the command reads it.
#[derive(Debug, serde::Deserialize)]
struct AskedAccount {
    provider_account: String,
    name: String,
    institution: Option<String>,
    last_four: Option<String>,
    matches: Vec<ClosedMatch>,
}

#[derive(Debug, serde::Deserialize)]
struct ClosedMatch {
    id: AccountId,
    name: String,
}

/// What the command says before it waits: the address to open, until when it is valid, and how to resume, by running `resume` again, or cancel.
fn address_notice(started: &Started, resume: &str) -> String {
    format!(
        "Open this address in a browser, on any device, and sign in to your bank:\n{}\nIt is valid until {}. This command waits for the result. If it is closed, run {resume} again to resume; bagang bank cancel {} cancels the sign-in.",
        started.url, started.expires_at, started.id.0
    )
}

/// What the command says when the sign-in it follows expired: it ended with no connection, for one of the causes its kind can have, and running `resume` again starts a new one. A connect ends so when its address expires, when Plaid refuses its result, or when Plaid no longer knows the connection it made, and adds that the engine cannot remove a connection Plaid may have made. A repair ends so when its address expires, or when its connection was removed meanwhile.
fn expired_notice(resume: &str, connects: bool) -> String {
    let causes = if connects {
        "its address expired, Plaid refused its result, or Plaid no longer knows the connection it made"
    } else {
        "its address expired, or the connection was removed while it was repaired"
    };
    let mut notice = format!(
        "The sign-in ended with no connection: {causes}. To try again, run {resume} again."
    );
    if connects {
        notice.push_str(" If you finished signing in to your bank, Plaid may have made a connection that the engine does not hold, so the engine cannot remove it, and Plaid may still count it as one of your connections.");
    }
    notice
}

/// What the command says when the sign-in it follows was cancelled: because Plaid's Trial plan has no connection left, which is final, because it failed at Plaid, with Plaid's error `code` when the engine kept one, because Plaid reported a connect finished with no public token, or by the owner, a restore, or, for a repair, the removal of its connection. A repair of a removed connection is refused, so the notice then says what happens to its purchases. Plaid offers no way to close its page, so the notice warns against the old address.
fn cancelled_notice(code: Option<&str>, resume: &str, connects: bool) -> String {
    let ended = match code {
        // No other try can work, so this notice names no command and no address.
        Some(crate::sign_in::TRIAL_CONNECTION_LIMIT) => {
            return format!(
                "The sign-in ended: {}; {}.",
                crate::ops::TRIAL_LIMIT_REACHED,
                crate::ops::TRIAL_LIMIT_WAY_ON
            );
        }
        Some(crate::sign_in::NO_PUBLIC_TOKEN) => format!(
            "The sign-in ended: Plaid reported it finished, but sent no result the engine can use. No connection was stored, and Plaid may still count one. To try again, run {resume} again"
        ),
        Some(code) => {
            let code = shown(code);
            format!(
                "The sign-in ended because it failed at Plaid with the error code {code}. To try again, run {resume} again"
            )
        }
        None if connects => format!(
            "The sign-in ended: it was cancelled, or it failed at Plaid. To try again, run {resume} again"
        ),
        None => format!(
            "The sign-in ended: it was cancelled, it failed at Plaid, or its connection was removed. If the connection was removed, its posted purchases stay counted, and in this version totals can be wrong after the same bank is connected again. Otherwise run {resume} again"
        ),
    };
    format!(
        "{ended} and open the new address. Do not use the old address: the engine does not keep a sign-in finished there."
    )
}

/// Text from the engine shown on the terminal, without control and invisible characters, so a name cannot move the cursor, change the terminal, or read as another one.
fn shown(text: &str) -> String {
    text.chars().filter(|c| bank_text::shown(*c)).collect()
}

/// `json`, the text of an answer, with each control and invisible character as its JSON escape. The value stays the same, and text from a bank cannot move the cursor, change the terminal, or read as other text.
fn escaped(json: &str) -> String {
    let mut line = String::with_capacity(json.len());
    for c in json.chars() {
        if bank_text::shown(c) {
            line.push(c);
            continue;
        }
        for unit in c.encode_utf16(&mut [0; 2]) {
            line.push_str(&format!("\\u{unit:04x}"));
        }
    }
    line
}

/// The bank `institution` as [`shown`] on the terminal, or [`NO_BANK_NAME`] when that leaves no name to read.
fn shown_bank(institution: Option<&str>) -> String {
    let name = shown(institution.unwrap_or_default());
    if name.contains(char::is_alphanumeric) {
        name
    } else {
        NO_BANK_NAME.to_owned()
    }
}

/// Asks on `prompts`, for each new account with closed matches, whether it is one of them, and reads the answers from `input`, a line each. One match is answered y or n; several are answered by number, or n for a new account. A question is asked again until its answer is one of those.
fn ask_answers(
    questions: &[AskedAccount],
    input: &mut impl BufRead,
    prompts: &mut impl Write,
) -> anyhow::Result<Vec<SignInAnswer>> {
    let mut answers = Vec::new();
    for question in questions
        .iter()
        .filter(|question| !question.matches.is_empty())
    {
        writeln!(
            prompts,
            "Plaid reports the account {} ending in {} at {}.",
            shown(&question.name),
            shown(question.last_four.as_deref().unwrap_or("")),
            shown(question.institution.as_deref().unwrap_or("")),
        )?;
        let same_as = if let [only] = question.matches.as_slice() {
            loop {
                write!(
                    prompts,
                    "Is it the closed account {} ({})? Answer y or n: ",
                    shown(&only.name),
                    only.id.0
                )?;
                prompts.flush()?;
                match read_line(input)?.trim().to_lowercase().as_str() {
                    "y" | "yes" => break Some(only.id),
                    "n" | "no" => break None,
                    _ => writeln!(prompts, "Answer y or n.")?,
                }
            }
        } else {
            writeln!(prompts, "It may be one of these closed accounts:")?;
            for (number, closed) in question.matches.iter().enumerate() {
                writeln!(
                    prompts,
                    "{}. {} ({})",
                    number + 1,
                    shown(&closed.name),
                    closed.id.0
                )?;
            }
            loop {
                write!(prompts, "Answer its number, or n if it is a new account: ")?;
                prompts.flush()?;
                let answer = read_line(input)?.trim().to_lowercase();
                if answer == "n" || answer == "no" {
                    break None;
                }
                let chosen = answer
                    .parse::<usize>()
                    .ok()
                    .and_then(|number| number.checked_sub(1))
                    .and_then(|index| question.matches.get(index));
                match chosen {
                    Some(closed) => break Some(closed.id),
                    None => writeln!(prompts, "Answer one of the numbers, or n.")?,
                }
            }
        };
        answers.push(SignInAnswer {
            provider_account: question.provider_account.clone(),
            same_as,
        });
    }
    Ok(answers)
}

/// Runs `bagang import ofx`, `csv`, or `exclude`, owner commands, as [`status`] does.
pub(crate) async fn import(
    settings: &Settings,
    command: ImportCommand,
) -> anyhow::Result<ExitCode> {
    let (operation, request) = import_request(command)?;
    owner_command(settings, operation, &request).await
}

/// The owner command that `command` runs, and its request. A relative path names a file in the folder the command runs in, so the server, which runs elsewhere, gets the full path.
fn import_request(command: ImportCommand) -> anyhow::Result<(&'static str, serde_json::Value)> {
    Ok(match command {
        ImportCommand::Ofx { file, account } => {
            let request = ImportOfxRequest {
                file: std::path::absolute(file)?,
                account: AccountId(account),
            };
            ("import_ofx", serde_json::to_value(request)?)
        }
        ImportCommand::Csv {
            file,
            account,
            currency,
            date_column,
            date_format,
            description_column,
            amount_column,
            sign,
            debit_column,
            credit_column,
        } => {
            let amount = match (amount_column, sign, debit_column, credit_column) {
                (Some(column), Some(sign), None, None) => AmountColumns::Signed {
                    column,
                    sign: match sign {
                        Sign::PositiveLeft => SignRule::PositiveLeft,
                        Sign::PositiveEntered => SignRule::PositiveEntered,
                    },
                },
                (None, None, Some(debit), Some(credit)) => {
                    AmountColumns::DebitCredit { debit, credit }
                }
                _ => anyhow::bail!(
                    "state the amount as --amount-column with --sign, or as --debit-column with --credit-column"
                ),
            };
            let date_format = match date_format {
                app::DateFormat::YearMonthDay => DateFormat::YearMonthDay,
                app::DateFormat::MonthDayYear => DateFormat::MonthDayYear,
                app::DateFormat::DayMonthYear => DateFormat::DayMonthYear,
            };
            let request = ImportCsvRequest {
                file: std::path::absolute(file)?,
                account: AccountId(account),
                layout: Layout {
                    currency,
                    date_column,
                    date_format,
                    description_column,
                    amount,
                },
            };
            ("import_csv", serde_json::to_value(request)?)
        }
        ImportCommand::Exclude { id } => {
            let request = ExcludeImportRequest {
                import: ImportId(id),
            };
            ("exclude_import", serde_json::to_value(request)?)
        }
    })
}

/// What the prompt says before it asks for the keys.
const KEYS_INTRODUCTION: &str = "Enter the two Plaid keys from the Keys page of the Plaid dashboard. The engine checks them with Plaid and stores them in its key file in the data folder, readable by your account only. They are not shown as you type them, and never shown again.";

/// Asks on `prompts` for the environment and the two keys, and reads the answers from `input`, a line each. The environment is asked again until it is `sandbox` or `production`. With `hidden`, `input` is the terminal, and its echo is switched off while a key is typed.
fn ask_keys(
    input: &mut impl BufRead,
    prompts: &mut impl Write,
    hidden: bool,
) -> anyhow::Result<SetPlaidKeysRequest> {
    writeln!(prompts, "{KEYS_INTRODUCTION}")?;
    let environment = loop {
        write!(prompts, "Environment, sandbox or production: ")?;
        prompts.flush()?;
        let answer = read_line(input)?;
        match Environment::parse(answer.trim().to_lowercase().as_str()) {
            Some(environment) => break environment,
            None => writeln!(prompts, "Answer sandbox or production.")?,
        }
    };
    let client_id = ask_key(input, prompts, hidden, "client_id")?;
    let secret = ask_key(input, prompts, hidden, "secret")?;
    Ok(SetPlaidKeysRequest {
        environment,
        client_id,
        secret,
    })
}

/// Asks for one key and reads it without echo when `hidden`. An empty answer is refused.
fn ask_key(
    input: &mut impl BufRead,
    prompts: &mut impl Write,
    hidden: bool,
    name: &str,
) -> anyhow::Result<Secret> {
    write!(prompts, "{name}: ")?;
    prompts.flush()?;
    let answer = if hidden {
        let echo = NoEcho::start()?;
        let answer = read_line(input);
        drop(echo);
        writeln!(prompts)?;
        answer?
    } else {
        read_line(input)?
    };
    let key = answer.trim();
    anyhow::ensure!(!key.is_empty(), "no {name} was entered; nothing was stored");
    Ok(Secret::new(key.to_owned()))
}

/// Reads one line. The end of the input before an answer is an error.
fn read_line(input: &mut impl BufRead) -> anyhow::Result<String> {
    let mut line = String::new();
    anyhow::ensure!(
        input.read_line(&mut line)? > 0,
        "the input ended before every answer was given; nothing was stored"
    );
    Ok(line)
}

/// The terminal's echo switched off until this is dropped.
struct NoEcho(rustix::termios::Termios);

impl NoEcho {
    fn start() -> std::io::Result<Self> {
        let stdin = std::io::stdin();
        let before = rustix::termios::tcgetattr(&stdin).map_err(std::io::Error::from)?;
        let mut quiet = before.clone();
        quiet.local_modes.remove(rustix::termios::LocalModes::ECHO);
        rustix::termios::tcsetattr(&stdin, rustix::termios::OptionalActions::Now, &quiet)
            .map_err(std::io::Error::from)?;
        Ok(Self(before))
    }
}

impl Drop for NoEcho {
    fn drop(&mut self) {
        // The terminal is put back as it was; if that fails, nothing else can be done here.
        let _ = rustix::termios::tcsetattr(
            std::io::stdin(),
            rustix::termios::OptionalActions::Now,
            &self.0,
        );
    }
}

/// The kind a command names, as a request names it.
fn kind_of(kind: app::CategoryKind) -> CategoryKind {
    match kind {
        app::CategoryKind::Spending => CategoryKind::Spending,
        app::CategoryKind::Income => CategoryKind::Income,
        app::CategoryKind::Transfer => CategoryKind::Transfer,
    }
}

/// Runs `bagang category create`, `rename`, `merge`, and `change-kind`, the agent operation `edit_categories`, and `bagang category list` and `bagang category explain`, the agent operation `categories_and_rules`, as [`agent_operation`] does.
pub(crate) async fn category(
    settings: &Settings,
    key: Option<&Secret>,
    command: CategoryCommand,
) -> anyhow::Result<ExitCode> {
    let request = match command {
        CategoryCommand::Create {
            name,
            kind,
            preview,
        } => EditCategoriesRequest {
            change: Change::Create,
            category: None,
            into: None,
            name: Some(name),
            kind: Some(kind_of(kind)),
            preview,
        },
        CategoryCommand::Rename {
            category,
            name,
            preview,
        } => EditCategoriesRequest {
            change: Change::Rename,
            category: Some(CategoryId(category)),
            into: None,
            name: Some(name),
            kind: None,
            preview,
        },
        CategoryCommand::Merge {
            category,
            into,
            preview,
        } => EditCategoriesRequest {
            change: Change::Merge,
            category: Some(CategoryId(category)),
            into: Some(CategoryId(into)),
            name: None,
            kind: None,
            preview,
        },
        CategoryCommand::ChangeKind {
            category,
            kind,
            preview,
        } => EditCategoriesRequest {
            change: Change::Kind,
            category: Some(CategoryId(category)),
            into: None,
            name: None,
            kind: Some(kind_of(kind)),
            preview,
        },
        CategoryCommand::List {
            cursor,
            rules_cursor,
            requests_cursor,
        } => {
            let request = CategoriesRequest {
                cursor: cursor.map(CategoryId),
                rules_cursor: rules_cursor.map(RuleId),
                requests_cursor: requests_cursor.map(CategoryRequestId),
                explain: None,
            };
            return agent_operation(settings, key, "categories_and_rules", &request).await;
        }
        CategoryCommand::Explain { transaction } => {
            let request = CategoriesRequest {
                explain: Some(TransactionId(transaction)),
                ..CategoriesRequest::default()
            };
            return agent_operation(settings, key, "categories_and_rules", &request).await;
        }
    };
    agent_operation(settings, key, "edit_categories", &request).await
}

/// Runs `bagang queue`, the agent operation `work_queue`, as [`agent_operation`] does.
pub(crate) async fn queue(
    settings: &Settings,
    key: Option<&Secret>,
    cursor: Option<i64>,
) -> anyhow::Result<ExitCode> {
    let request = WorkQueueRequest {
        cursor: cursor.map(TransactionId),
    };
    agent_operation(settings, key, "work_queue", &request).await
}

/// What `bagang classify` asks: one category for each transaction, with a rule of `merchant` when it is given, and for these transactions only otherwise.
pub(crate) struct Classify {
    pub(crate) transactions: Vec<i64>,
    pub(crate) category: i64,
    pub(crate) merchant: Option<String>,
    pub(crate) preview: bool,
}

/// Runs `bagang classify`, the agent operation `classify`, as [`agent_operation`] does.
pub(crate) async fn classify(
    settings: &Settings,
    key: Option<&Secret>,
    command: Classify,
) -> anyhow::Result<ExitCode> {
    // The request is written as JSON here, not through `ClassifyRequest`: `BankText` serializes only the cleaned copy that agents receive, cut at 200 characters, and the merchant text the owner typed goes to the engine whole.
    let transactions: Vec<serde_json::Value> = command
        .transactions
        .into_iter()
        .map(|transaction| match &command.merchant {
            Some(text) => serde_json::json!({
                "scope": "merchant",
                "transaction": transaction,
                "category": command.category,
                "merchant_text": text,
            }),
            None => serde_json::json!({
                "scope": "transaction",
                "transaction": transaction,
                "category": command.category,
            }),
        })
        .collect();
    let request = serde_json::json!({
        "transactions": transactions,
        "preview": command.preview,
    });
    agent_operation(settings, key, "classify", &request).await
}

/// Runs `bagang history`, the agent operation `history`, as [`agent_operation`] does.
pub(crate) async fn history(
    settings: &Settings,
    key: Option<&Secret>,
    agent: Option<String>,
    from: Option<jiff::Timestamp>,
    to: Option<jiff::Timestamp>,
    cursor: Option<Place>,
) -> anyhow::Result<ExitCode> {
    let request = HistoryRequest {
        agent,
        from,
        to,
        cursor,
    };
    agent_operation(settings, key, "history", &request).await
}

/// Runs `bagang undo`: the agent operation `undo`, as [`agent_operation`] does, or with `owner` the owner command `owner_undo`, as [`status`] does.
pub(crate) async fn undo(
    settings: &Settings,
    key: Option<&Secret>,
    batch: i64,
    preview: bool,
    owner: bool,
) -> anyhow::Result<ExitCode> {
    if owner {
        let request = crate::ops::OwnerUndoRequest {
            batch: crate::storage::BatchId(batch),
        };
        return owner_command(settings, "owner_undo", &request).await;
    }
    let request = crate::ops::UndoRequest {
        batch: crate::storage::BatchId(batch),
        preview,
    };
    agent_operation(settings, key, "undo", &request).await
}

/// What `bagang correct` asks: the transaction or the rule, the category it expects to replace, and the new category.
pub(crate) struct Correct {
    pub(crate) transaction: Option<i64>,
    pub(crate) rule: Option<i64>,
    pub(crate) expected: i64,
    pub(crate) category: i64,
    pub(crate) preview: bool,
}

/// Runs `bagang correct`, the agent operation `correct`, as [`agent_operation`] does. The argument parser gives exactly one of the transaction and the rule.
pub(crate) async fn correct(
    settings: &Settings,
    key: Option<&Secret>,
    command: Correct,
) -> anyhow::Result<ExitCode> {
    let expected = crate::storage::CategoryId(command.expected);
    let category = crate::storage::CategoryId(command.category);
    let correction = match command.transaction {
        Some(transaction) => crate::ops::Correction::Transaction {
            transaction: crate::storage::TransactionId(transaction),
            expected,
            category,
        },
        None => crate::ops::Correction::Rule {
            rule: crate::storage::RuleId(
                command
                    .rule
                    .ok_or_else(|| anyhow::anyhow!("name --transaction or --rule"))?,
            ),
            expected,
            category,
        },
    };
    let request = crate::ops::CorrectRequest {
        correction,
        preview: command.preview,
    };
    agent_operation(settings, key, "correct", &request).await
}

/// Runs `bagang find`, the agent operation `find_transactions`, as [`agent_operation`] does.
pub(crate) async fn find(
    settings: &Settings,
    key: Option<&Secret>,
    args: FindArgs,
) -> anyhow::Result<ExitCode> {
    let request = FindRequest {
        account: args.account.map(AccountId),
        category: args.category.map(CategoryId),
        state: args.state.map(|state| match state {
            app::State::Pending => TransactionState::Pending,
            app::State::Posted => TransactionState::Posted,
        }),
        from: args.from,
        to: args.to,
        min_amount: args.min_amount.map(Cents::new),
        max_amount: args.max_amount.map(Cents::new),
        text: args.text,
        counted: args.counted,
        cursor: args.cursor.map(TransactionId),
    };
    agent_operation(settings, key, "find_transactions", &request).await
}

/// Runs `bagang overview`, the agent operation `overview`, as [`agent_operation`] does.
pub(crate) async fn overview(
    settings: &Settings,
    key: Option<&Secret>,
    from: jiff::civil::Date,
    to: jiff::civil::Date,
    cursor: Option<i64>,
) -> anyhow::Result<ExitCode> {
    let request = OverviewRequest {
        from,
        to,
        cursor: cursor.map(CategoryId),
    };
    agent_operation(settings, key, "overview", &request).await
}

/// Runs `bagang sync-status`, the agent operation `accounts_and_sync_status`, as [`agent_operation`] does. With `owner`, it runs the same read as an owner command, as [`status`] does, and sends no key.
pub(crate) async fn sync_status(
    settings: &Settings,
    key: Option<&Secret>,
    cursor: Option<i64>,
    owner: bool,
) -> anyhow::Result<ExitCode> {
    let request = SyncStatusRequest {
        cursor: cursor.map(AccountId),
    };
    if owner {
        return owner_command(settings, "accounts_and_sync_status", &request).await;
    }
    agent_operation(settings, key, "accounts_and_sync_status", &request).await
}

/// Sends one agent operation to `POST /op/<operation>` on 127.0.0.1 at the port in `settings.json`, directly and never through a proxy, with `key` as its bearer key. Without a key the request goes without one and the engine refuses it; the tool never falls back to the owner channel (ADR-0016 decisions 10 and 12).
async fn agent_operation(
    settings: &Settings,
    key: Option<&Secret>,
    operation: &str,
    request: &impl serde::Serialize,
) -> anyhow::Result<ExitCode> {
    let client = reqwest::Client::builder().no_proxy().build()?;
    let address = format!("127.0.0.1:{}", settings.port);
    let mut sending = client
        .post(format!("http://{address}/op/{operation}"))
        .header(VERSION_HEADER, VERSION)
        .header(CONTENT_TYPE, "application/json")
        .body(serde_json::to_vec(request)?);
    if let Some(key) = key {
        let mut value = HeaderValue::from_str(&format!("Bearer {}", key.expose())).map_err(|_| {
            anyhow::anyhow!(
                "BAGANG_API_KEY holds a character no key has; set it to the key that bagang key create printed"
            )
        })?;
        value.set_sensitive(true);
        sending = sending.header(AUTHORIZATION, value);
    }
    let Ok(response) = sending.send().await else {
        eprintln!("cannot reach the engine at {address}; {START}");
        return Ok(ExitCode::from(UNREACHABLE));
    };
    print_answer(response).await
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
        .header(CONTENT_TYPE, "application/json")
        .body(serde_json::to_vec(request)?)
        .send()
        .await;
    let Ok(response) = sent else {
        eprintln!(
            "cannot reach the engine on its owner socket {}; {START}",
            socket.display()
        );
        return Ok(ExitCode::from(UNREACHABLE));
    };
    print_answer(response).await
}

/// Prints the answer's body and returns 0 on ok and 1 on an engine error.
async fn print_answer(response: reqwest::Response) -> anyhow::Result<ExitCode> {
    let ok = response.status().is_success();
    println!("{}", escaped(&response.text().await?));
    Ok(if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(ENGINE_ERROR)
    })
}

#[cfg(test)]
mod tests;
