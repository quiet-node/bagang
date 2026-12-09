//! The command-line tool's side of both channels: it sends an owner command over the owner socket, or an agent operation over HTTP to 127.0.0.1 with the key from `BAGANG_API_KEY`, and prints the answer (ADR-0010 decisions 5 and 6, ADR-0016 decisions 7 to 12, ADR-0025 decision 7).

use crate::app::{
    self, AccountCommand, BankCommand, CategoryCommand, FindArgs, ImportCommand, KeyCommand, Kind,
    Sign,
};
use crate::import::csv::{AmountColumns, DateFormat, Layout, SignRule};
use crate::money::Cents;
use crate::ops::{
    BackupRequest, CategoriesRequest, Change, CloseAccountRequest, CreateAccountRequest,
    CreateKeyRequest, EditCategoriesRequest, ExcludeImportRequest, FindRequest, HistoryRequest,
    ImportCsvRequest, ImportOfxRequest, ListAccountsRequest, ListKeysRequest, RemoveKeyRequest,
    RestoreRequest, SetPlaidKeysRequest, StatusRequest, SyncStatusRequest, VERSION,
    WorkQueueRequest,
};
use crate::plaid::Environment;
use crate::secret::Secret;
use crate::server::{OWNER_SOCKET, VERSION_HEADER};
use crate::settings::Settings;
use crate::storage::{
    AccountId, CategoryId, CategoryKind, EntryId, ImportId, KeyId, KeyKind, RuleId, TransactionId,
    TransactionState,
};
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE, HeaderValue};
use std::io::{BufRead, Write};
use std::path::Path;
use std::process::ExitCode;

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

/// Runs `bagang bank keys`, an owner command, as [`status`] does: asks for the environment and the two keys on the terminal, without showing the keys as they are typed, and sends them to the server, which checks them with Plaid and stores them only when they work (ADR-0007 decisions 1 and 3).
pub(crate) async fn bank(settings: &Settings, command: BankCommand) -> anyhow::Result<ExitCode> {
    match command {
        BankCommand::Keys => {
            let stdin = std::io::stdin();
            let hidden = rustix::termios::isatty(&stdin);
            let request = ask_keys(&mut stdin.lock(), &mut std::io::stderr(), hidden)?;
            owner_command(settings, "set_plaid_keys", &request).await
        }
    }
}

/// Runs `bagang import ofx`, `csv`, or `exclude`, owner commands, as [`status`] does. A relative path names a file in the folder the command runs in, so the server, which runs elsewhere, gets the full path.
pub(crate) async fn import(
    settings: &Settings,
    command: ImportCommand,
) -> anyhow::Result<ExitCode> {
    match command {
        ImportCommand::Ofx { file, account } => {
            let request = ImportOfxRequest {
                file: std::path::absolute(file)?,
                account: AccountId(account),
            };
            owner_command(settings, "import_ofx", &request).await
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
            owner_command(settings, "import_csv", &request).await
        }
        ImportCommand::Exclude { id } => {
            let request = ExcludeImportRequest {
                import: ImportId(id),
            };
            owner_command(settings, "exclude_import", &request).await
        }
    }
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

/// Runs `bagang category create`, the agent operation `edit_categories`, and `bagang category list` and `bagang category explain`, the agent operation `categories_and_rules`, as [`agent_operation`] does.
pub(crate) async fn category(
    settings: &Settings,
    key: Option<&Secret>,
    command: CategoryCommand,
) -> anyhow::Result<ExitCode> {
    match command {
        CategoryCommand::Create {
            name,
            kind,
            preview,
        } => {
            let kind = match kind {
                app::CategoryKind::Spending => CategoryKind::Spending,
                app::CategoryKind::Income => CategoryKind::Income,
                app::CategoryKind::Transfer => CategoryKind::Transfer,
            };
            let request = EditCategoriesRequest {
                change: Change::Create,
                name,
                kind,
                preview,
            };
            agent_operation(settings, key, "edit_categories", &request).await
        }
        CategoryCommand::List {
            cursor,
            rules_cursor,
        } => {
            let request = CategoriesRequest {
                cursor: cursor.map(CategoryId),
                rules_cursor: rules_cursor.map(RuleId),
                explain: None,
            };
            agent_operation(settings, key, "categories_and_rules", &request).await
        }
        CategoryCommand::Explain { transaction } => {
            let request = CategoriesRequest {
                explain: Some(TransactionId(transaction)),
                ..CategoriesRequest::default()
            };
            agent_operation(settings, key, "categories_and_rules", &request).await
        }
    }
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
    cursor: Option<i64>,
) -> anyhow::Result<ExitCode> {
    let request = HistoryRequest {
        agent,
        cursor: cursor.map(EntryId),
    };
    agent_operation(settings, key, "history", &request).await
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

/// Runs `bagang sync-status`, the agent operation `accounts_and_sync_status`, as [`agent_operation`] does.
pub(crate) async fn sync_status(
    settings: &Settings,
    key: Option<&Secret>,
    cursor: Option<i64>,
) -> anyhow::Result<ExitCode> {
    let request = SyncStatusRequest {
        cursor: cursor.map(AccountId),
    };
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
    println!("{}", response.text().await?);
    Ok(if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(ENGINE_ERROR)
    })
}

#[cfg(test)]
mod tests;
