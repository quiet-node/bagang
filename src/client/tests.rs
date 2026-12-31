use super::ask_keys;
use crate::plaid::Environment;

/// Runs the prompt on `answers` and returns its result and everything it wrote.
fn ask(answers: &str) -> (anyhow::Result<crate::ops::SetPlaidKeysRequest>, String) {
    let mut prompts = Vec::new();
    let result = ask_keys(&mut answers.as_bytes(), &mut prompts, false);
    (result, String::from_utf8(prompts).unwrap())
}

#[test]
fn the_prompt_reads_the_environment_and_the_two_keys_and_never_writes_a_key() {
    let (request, prompts) = ask("production\nsentinel-client-id\nsentinel-plaid-secret\n");
    let request = request.unwrap();
    assert_eq!(request.environment, Environment::Production);
    assert_eq!(request.client_id.expose(), "sentinel-client-id");
    assert_eq!(request.secret.expose(), "sentinel-plaid-secret");
    assert!(
        prompts.contains("Environment, sandbox or production"),
        "{prompts}"
    );
    assert!(prompts.contains("client_id: "), "{prompts}");
    assert!(prompts.contains("secret: "), "{prompts}");
    assert!(!prompts.contains("sentinel"), "{prompts}");
}

#[test]
fn an_environment_that_is_neither_is_asked_again() {
    let (request, prompts) =
        ask("development\n Sandbox \nsentinel-client-id\nsentinel-plaid-secret\n");
    assert_eq!(request.unwrap().environment, Environment::Sandbox);
    assert!(
        prompts.contains("Answer sandbox or production."),
        "{prompts}"
    );
}

#[test]
fn an_empty_key_or_an_input_that_ends_early_stores_nothing() {
    for answers in [
        "sandbox\n\nsentinel-plaid-secret\n",
        "sandbox\nsentinel-client-id\n",
        "",
    ] {
        let (request, _) = ask(answers);
        let error = request.unwrap_err().to_string();
        assert!(error.contains("nothing was stored"), "{error}");
        assert!(!error.contains("sentinel"), "{error}");
    }
}

fn asked(text: &str) -> Vec<super::AskedAccount> {
    serde_json::from_str(text).unwrap()
}

fn run_answers(
    questions: &[super::AskedAccount],
    answers: &str,
) -> (anyhow::Result<Vec<crate::ops::SignInAnswer>>, String) {
    let mut prompts = Vec::new();
    let result = super::ask_answers(questions, &mut answers.as_bytes(), &mut prompts);
    (result, String::from_utf8(prompts).unwrap())
}

const QUESTIONS: &str = r#"[
    {"provider_account": "account-checking-1", "name": "Checking", "institution": "Placeholder\u001b[2J Bank", "last_four": "0000",
     "matches": [{"id": 4, "name": "Old checking", "institution": "Placeholder Bank", "last_four": "0000", "closed": true}]},
    {"provider_account": "account-card-1", "name": "Credit Card", "institution": "Placeholder Bank", "last_four": null, "matches": []},
    {"provider_account": "account-savings-1", "name": "Savings", "institution": "Placeholder Bank", "last_four": "1111",
     "matches": [{"id": 5, "name": "Savings A", "institution": "Placeholder Bank", "last_four": "1111", "closed": true},
                 {"id": 6, "name": "Savings B", "institution": "Placeholder Bank", "last_four": "1111", "closed": true}]}
]"#;

#[test]
fn each_new_account_with_closed_matches_is_asked_about_and_the_others_are_not() {
    let questions = asked(QUESTIONS);
    let (answers, prompts) = run_answers(&questions, "maybe\ny\n3\nx\n2\n");
    let answers = answers.unwrap();
    let given: Vec<(&str, Option<i64>)> = answers
        .iter()
        .map(|answer| {
            (
                answer.provider_account.as_str(),
                answer.same_as.map(|id| id.0),
            )
        })
        .collect();
    assert_eq!(
        given,
        [
            ("account-checking-1", Some(4)),
            ("account-savings-1", Some(6))
        ]
    );
    assert!(
        prompts.contains("Is it the closed account Old checking (4)? Answer y or n: "),
        "{prompts}"
    );
    assert!(prompts.contains("Answer y or n."), "{prompts}");
    assert!(prompts.contains("1. Savings A (5)"), "{prompts}");
    assert!(prompts.contains("2. Savings B (6)"), "{prompts}");
    assert!(
        prompts.contains("Answer one of the numbers, or n."),
        "{prompts}"
    );
    assert!(!prompts.contains("Credit Card"), "{prompts}");
    assert!(
        !prompts.contains('\u{1b}'),
        "a name cannot change the terminal: {prompts}"
    );
}

#[test]
fn a_question_about_an_account_of_a_bank_without_a_readable_name_says_so() {
    for name in ["null", r#""""#, r#""...""#] {
        let mut questions = asked(QUESTIONS);
        questions[0].institution = serde_json::from_str(name).unwrap();
        let (_, prompts) = run_answers(&questions, "n\nn\n");
        assert!(
            prompts.contains("the account Checking ending in 0000 at a bank with no name."),
            "{prompts}"
        );
    }
}

#[test]
fn no_makes_a_new_account() {
    let questions = asked(QUESTIONS);
    let (answers, _) = run_answers(&questions, "n\nno\n");
    let answers = answers.unwrap();
    assert!(answers.iter().all(|answer| answer.same_as.is_none()));
    assert_eq!(answers.len(), 2);
}

#[test]
fn answers_that_end_early_send_nothing() {
    let questions = asked(QUESTIONS);
    let (answers, _) = run_answers(&questions, "y\n");
    let error = answers.unwrap_err().to_string();
    assert!(error.contains("nothing was stored"), "{error}");
}

#[test]
fn the_address_notice_names_the_address_and_how_to_resume_or_cancel() {
    let started = super::Started {
        id: crate::storage::SignInId(7),
        url: "https://hosted.plaid.example/link/1".to_owned(),
        expires_at: "2026-12-08T10:30:00Z".to_owned(),
    };
    let notice = super::address_notice(&started, "bagang bank connect");
    assert!(
        notice.contains("https://hosted.plaid.example/link/1"),
        "{notice}"
    );
    assert!(notice.contains("2026-12-08T10:30:00Z"), "{notice}");
    assert!(notice.contains("bagang bank connect again"), "{notice}");
    assert!(notice.contains("bagang bank cancel 7"), "{notice}");
    let notice = super::address_notice(&started, "bagang bank repair 3");
    assert!(
        notice.contains("run bagang bank repair 3 again"),
        "{notice}"
    );
}

#[test]
fn the_expired_notice_says_the_sign_in_ended_and_what_to_run_again() {
    let notice = super::expired_notice("bagang bank connect", true);
    assert!(notice.contains("ended with no connection"), "{notice}");
    assert!(notice.contains("run bagang bank connect again"), "{notice}");
    let notice = super::expired_notice("bagang bank repair 3", false);
    assert!(
        notice.contains("run bagang bank repair 3 again"),
        "{notice}"
    );
}

#[test]
fn a_connect_expired_notice_says_the_engine_cannot_remove_a_connection_plaid_may_have_made() {
    // A connect may leave a connection at Plaid whose access token the engine never received.
    let notice = super::expired_notice("bagang bank connect", true);
    assert!(notice.contains("refused"), "{notice}");
    assert!(notice.contains("cannot remove"), "{notice}");
    assert!(notice.contains("may still count it"), "{notice}");
    // A repair keeps its connection, so it has nothing to remove.
    let notice = super::expired_notice("bagang bank repair 3", false);
    assert!(!notice.contains("cannot remove"), "{notice}");
}

#[test]
fn the_expired_notice_names_every_cause_of_its_kind_and_no_other() {
    // A connect ends as expired when its address expires, when Plaid refuses its result, or when Plaid no longer knows the connection it made.
    let notice = super::expired_notice("bagang bank connect", true);
    assert!(notice.contains("its address expired"), "{notice}");
    assert!(notice.contains("Plaid refused its result"), "{notice}");
    assert!(
        notice.contains("Plaid no longer knows the connection it made"),
        "{notice}"
    );
    assert!(!notice.contains("too late"), "{notice}");
    assert!(!notice.contains("never received"), "{notice}");
    // A repair ends as expired when its address expires, or when its connection was removed meanwhile; it never exchanges a result.
    let notice = super::expired_notice("bagang bank repair 3", false);
    assert!(notice.contains("its address expired"), "{notice}");
    assert!(
        notice.contains("the connection was removed while it was repaired"),
        "{notice}"
    );
    assert!(!notice.contains("refused"), "{notice}");
}

/// The notice of the `check_restore` answers below.
const SENT_NOTICE: &str = "Each one is lost with its Plaid Trial slot.";

/// The data of a `check_restore` answer naming `lost`, as the server sends it.
fn checked(lost: Vec<crate::storage::LostConnection>) -> serde_json::Value {
    serde_json::json!({"lost_connections": lost, "notice": SENT_NOTICE})
}

#[test]
fn the_lost_notice_names_each_connection_made_after_the_backup_and_its_trial_slot() {
    let account = |id, name: &str, last_four: Option<&str>| crate::storage::Account {
        id: crate::storage::AccountId(id),
        name: name.to_owned(),
        institution: Some("First Platypus Bank".to_owned()),
        last_four: last_four.map(str::to_owned),
        closed: false,
    };
    let data = checked(vec![
        crate::storage::LostConnection {
            id: crate::storage::ConnectionId(2),
            accounts: vec![
                account(3, "Savings", Some("1234")),
                account(4, "Card\u{1b}[2J", None),
            ],
        },
        crate::storage::LostConnection {
            id: crate::storage::ConnectionId(5),
            accounts: vec![],
        },
    ]);
    let notice = super::lost_notice(&serde_json::from_value(data).unwrap()).unwrap();
    assert!(
        notice.contains(
            "connection 2: account 3, Savings ending in 1234 at First Platypus Bank; account 4, Card[2J at First Platypus Bank"
        ),
        "{notice}"
    );
    assert!(notice.contains("connection 5: no account"), "{notice}");
    assert!(notice.contains(SENT_NOTICE), "{notice}");
    assert!(!notice.contains('\u{1b}'), "{notice}");
}

#[test]
fn text_shown_on_the_terminal_holds_no_control_and_no_invisible_character() {
    assert_eq!(
        super::shown("\u{202e}Tar\u{200b}tan\u{1b}[2J\u{2028} Bank\u{feff}"),
        "Tartan[2J Bank"
    );
}

#[test]
fn no_lost_connection_means_no_notice() {
    assert_eq!(
        super::lost_notice(&serde_json::from_value(checked(vec![])).unwrap()),
        None
    );
}

/// A reader that fails the test when it is read: standard input that must not be read.
struct Unread;

impl std::io::Read for Unread {
    fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
        panic!("standard input was read")
    }
}

impl std::io::BufRead for Unread {
    fn fill_buf(&mut self) -> std::io::Result<&[u8]> {
        panic!("standard input was read")
    }

    fn consume(&mut self, _: usize) {
        panic!("standard input was read")
    }
}

/// The notice the questions below are asked after.
const LOST: &str = "This restore loses these provider connections:\nconnection 2: no account";

/// Standard input and standard error both terminals: the command can ask.
const TERMINALS: super::Terminals = super::Terminals {
    input: true,
    prompts: true,
};

/// Standard input, standard error, or both, not a terminal: the command cannot ask, or nobody would see the question.
const NOT_TERMINALS: [super::Terminals; 3] = [
    super::Terminals {
        input: false,
        prompts: false,
    },
    super::Terminals {
        input: false,
        prompts: true,
    },
    super::Terminals {
        input: true,
        prompts: false,
    },
];

/// Asks at a terminal, reading `answer`, and returns whether the restore runs and everything written.
fn confirmed_on(answer: &str) -> (bool, String) {
    let mut prompts = Vec::new();
    let confirmed = super::confirmed(
        &super::RESTORE,
        LOST,
        false,
        TERMINALS,
        &mut answer.as_bytes(),
        &mut prompts,
    )
    .unwrap();
    (confirmed, String::from_utf8(prompts).unwrap())
}

#[test]
fn yes_at_the_terminal_runs_the_restore_after_the_list_and_one_question() {
    for answer in ["yes\n", " YES \n", "Yes\n", "yes"] {
        let (confirmed, prompts) = confirmed_on(answer);
        assert!(confirmed, "{answer:?}");
        assert!(prompts.starts_with(LOST), "{prompts}");
        assert_eq!(
            prompts.matches(super::RESTORE_QUESTION).count(),
            1,
            "{prompts}"
        );
        assert!(!prompts.contains(super::NOT_RESTORED), "{prompts}");
    }
}

#[test]
fn anything_but_yes_at_the_terminal_and_the_end_of_input_restore_nothing() {
    for answer in [
        "no\n",
        "n\n",
        "y\n",
        "Y\n",
        "\n",
        "",
        "yes please\n",
        "maybe\n",
    ] {
        let (confirmed, prompts) = confirmed_on(answer);
        assert!(!confirmed, "{answer:?}");
        assert!(prompts.starts_with(LOST), "{prompts}");
        assert!(prompts.contains(super::RESTORE_QUESTION), "{prompts}");
        assert!(
            prompts.ends_with(&format!("{}\n", super::NOT_RESTORED)),
            "{prompts}"
        );
    }
}

#[test]
fn with_no_terminal_nothing_is_asked_or_read_and_the_refusal_names_the_flag() {
    for terminals in NOT_TERMINALS {
        let mut prompts = Vec::new();
        let confirmed = super::confirmed(
            &super::RESTORE,
            LOST,
            false,
            terminals,
            &mut Unread,
            &mut prompts,
        )
        .unwrap();
        assert!(!confirmed, "{terminals:?}");
        let prompts = String::from_utf8(prompts).unwrap();
        assert!(prompts.starts_with(LOST), "{prompts}");
        assert!(!prompts.contains(super::RESTORE_QUESTION), "{prompts}");
        assert!(prompts.contains(super::NO_TERMINAL), "{prompts}");
    }
    assert!(
        super::NO_TERMINAL.contains("--yes"),
        "{}",
        super::NO_TERMINAL
    );
}

#[test]
fn the_yes_flag_answers_in_advance_and_reads_nothing() {
    for terminals in NOT_TERMINALS.into_iter().chain([TERMINALS]) {
        let mut prompts = Vec::new();
        let confirmed = super::confirmed(
            &super::RESTORE,
            LOST,
            true,
            terminals,
            &mut Unread,
            &mut prompts,
        )
        .unwrap();
        assert!(confirmed);
        let prompts = String::from_utf8(prompts).unwrap();
        assert_eq!(prompts, format!("{LOST}\n"));
    }
}

#[test]
fn the_refusal_is_an_error_envelope_with_its_stable_code_and_no_provider_identifier() {
    let refusal = super::refusal(&crate::ops::OpError::RestoreLosesConnections {
        connections: vec![crate::storage::ConnectionId(2)],
    });
    assert_eq!(refusal["ok"], false);
    assert_eq!(refusal["error"]["code"], "restore_loses_connections");
    let message = refusal["error"]["message"].as_str().unwrap();
    assert!(message.contains("connection 2"), "{message}");
    assert!(
        refusal["error"]["hint"].as_str().unwrap().contains("--yes"),
        "{refusal}"
    );
}

/// A server running on a data folder of its own, with a backup made by the engine.
struct Served {
    data: tempfile::TempDir,
    settings: crate::settings::Settings,
    backup: std::path::PathBuf,
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    running: Option<tokio::task::JoinHandle<Result<(), crate::server::ServerError>>>,
}

impl Served {
    /// Starts the server and backs the database up.
    async fn start() -> Self {
        Self::start_at(None).await
    }

    /// [`Served::start`] with `plaid_stand_in` in the place of Plaid.
    async fn start_at(plaid_stand_in: Option<crate::plaid::StandIn>) -> Self {
        let data = tempfile::tempdir().unwrap();
        let settings = crate::settings::Settings {
            data_dir: data.path().to_path_buf(),
            port: 0,
            backups_dir: data.path().join("backups"),
            plaid_stand_in,
        };
        let server = crate::server::Server::bind(&settings).await.unwrap();
        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        let running = tokio::spawn(server.run(async move {
            let _ = stopped.await;
        }));
        let made = super::ask_owner(&settings, "backup", &crate::ops::BackupRequest {})
            .await
            .unwrap()
            .unwrap();
        assert!(made.ok, "{}", made.body);
        let backup = std::path::PathBuf::from(made.body["data"]["file"].as_str().unwrap());
        // The scheduler runs the daily backup and the optimize job once at the start; until both are recorded, the database changes on its own.
        let database = data.path().join(crate::storage::DATABASE_FILE);
        for _ in 0..200 {
            if crate::storage::testing::jobs_run(&database) == 2 {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        assert_eq!(
            crate::storage::testing::jobs_run(&database),
            2,
            "the scheduler's first jobs finished"
        );
        Self {
            data,
            settings,
            backup,
            stop: Some(stop),
            running: Some(running),
        }
    }

    fn database(&self) -> std::path::PathBuf {
        self.data.path().join(crate::storage::DATABASE_FILE)
    }

    /// Adds a provider connection, made after the backup.
    fn connect_after_the_backup(&self) {
        crate::storage::testing::add_connection(&self.database(), "item-b", "sentinel-token-b");
    }

    /// Removes the provider connection made after the backup, as `bagang bank remove` does.
    fn remove_the_connection(&self) {
        crate::storage::testing::remove_connection(&self.database(), "item-b");
    }

    /// The database file and its write-ahead file, byte for byte.
    fn bytes(&self) -> (Vec<u8>, Option<Vec<u8>>) {
        let mut wal = self.database().into_os_string();
        wal.push("-wal");
        (
            std::fs::read(self.database()).unwrap(),
            std::fs::read(wal).ok(),
        )
    }

    /// How many provider connections the backup lacks.
    async fn lost(&self) -> usize {
        let request = crate::ops::RestoreRequest {
            file: self.backup.clone(),
            lose_connections: Vec::new(),
        };
        let checked = super::ask_owner(&self.settings, "check_restore", &request)
            .await
            .unwrap()
            .unwrap();
        checked.body["data"]["lost_connections"]
            .as_array()
            .unwrap()
            .len()
    }

    /// Runs the restore command, with `yes`, with standard input and standard error terminals as `terminals` says, reading `input`; returns its exit code and what it wrote on standard error. A refusal written on standard output is checked here: one line, the error envelope of `restore_loses_connections`.
    async fn restore(
        &self,
        yes: bool,
        terminals: super::Terminals,
        input: &mut impl std::io::BufRead,
    ) -> (std::process::ExitCode, String) {
        let mut prompts = Vec::new();
        let mut answers = Vec::new();
        let code = super::restore_asking(
            &self.settings,
            &self.backup,
            yes,
            terminals,
            input,
            &mut prompts,
            &mut answers,
        )
        .await
        .unwrap();
        let prompts = String::from_utf8(prompts).unwrap();
        let answers = String::from_utf8(answers).unwrap();
        if code == std::process::ExitCode::SUCCESS {
            assert_eq!(answers, "", "a restore that runs prints its answer itself");
        } else {
            let lines: Vec<&str> = answers.lines().collect();
            assert_eq!(lines.len(), 1, "{answers}");
            let refusal: serde_json::Value = serde_json::from_str(lines[0]).unwrap();
            assert_eq!(refusal["ok"], false, "{answers}");
            assert_eq!(
                refusal["error"]["code"], "restore_loses_connections",
                "{answers}"
            );
            assert!(!answers.contains("sentinel"), "{answers}");
            assert!(!answers.contains("item-"), "{answers}");
            assert!(!prompts.contains("restore_loses_connections"), "{prompts}");
        }
        (code, prompts)
    }

    async fn stop(mut self) {
        if let Some(stop) = self.stop.take() {
            stop.send(()).unwrap();
        }
        if let Some(running) = self.running.take() {
            running.await.unwrap().unwrap();
        }
    }
}

#[tokio::test]
async fn a_restore_that_would_lose_a_connection_runs_on_yes_at_the_terminal() {
    let served = Served::start().await;
    served.connect_after_the_backup();
    let (code, prompts) = served
        .restore(false, TERMINALS, &mut "yes\n".as_bytes())
        .await;
    assert_eq!(code, std::process::ExitCode::SUCCESS, "{prompts}");
    assert!(prompts.contains("connection 1"), "{prompts}");
    assert!(prompts.contains(super::RESTORE_QUESTION), "{prompts}");
    assert!(!prompts.contains("sentinel"), "{prompts}");
    assert!(!prompts.contains("item-"), "{prompts}");
    assert_eq!(served.lost().await, 0);
    served.stop().await;
}

#[tokio::test]
async fn a_restore_that_would_lose_a_connection_leaves_the_database_byte_for_byte_on_no_an_empty_answer_or_the_end_of_input()
 {
    let served = Served::start().await;
    served.connect_after_the_backup();
    let backups = std::fs::read_dir(&served.settings.backups_dir)
        .unwrap()
        .count();
    for answer in ["no\n", "\n", ""] {
        let before = served.bytes();
        let (code, prompts) = served
            .restore(false, TERMINALS, &mut answer.as_bytes())
            .await;
        assert_eq!(
            code,
            std::process::ExitCode::from(1),
            "{answer:?}: {prompts}"
        );
        assert!(prompts.contains(super::NOT_RESTORED), "{prompts}");
        assert!(served.bytes() == before, "{answer:?}: the database changed");
        assert_eq!(served.lost().await, 1);
    }
    assert_eq!(
        std::fs::read_dir(&served.settings.backups_dir)
            .unwrap()
            .count(),
        backups,
        "no backup was made before a restore"
    );
    served.stop().await;
}

#[tokio::test]
async fn with_no_terminal_and_no_yes_flag_a_restore_that_would_lose_a_connection_reads_nothing_and_changes_nothing()
 {
    let served = Served::start().await;
    served.connect_after_the_backup();
    for terminals in NOT_TERMINALS {
        let before = served.bytes();
        let (code, prompts) = served.restore(false, terminals, &mut Unread).await;
        assert_eq!(
            code,
            std::process::ExitCode::from(1),
            "{terminals:?}: {prompts}"
        );
        assert!(prompts.contains(super::NO_TERMINAL), "{prompts}");
        assert!(
            served.bytes() == before,
            "{terminals:?}: the database changed"
        );
        assert_eq!(served.lost().await, 1);
    }
    served.stop().await;
}

#[tokio::test]
async fn the_yes_flag_restores_a_backup_that_loses_a_connection_with_no_question() {
    let served = Served::start().await;
    served.connect_after_the_backup();
    let (code, prompts) = served.restore(true, NOT_TERMINALS[0], &mut Unread).await;
    assert_eq!(code, std::process::ExitCode::SUCCESS, "{prompts}");
    assert!(prompts.contains("connection 1"), "{prompts}");
    assert!(!prompts.contains(super::RESTORE_QUESTION), "{prompts}");
    assert_eq!(served.lost().await, 0);
    served.stop().await;
}

#[tokio::test]
async fn a_restore_that_loses_no_connection_asks_nothing_with_or_without_the_yes_flag() {
    let served = Served::start().await;
    for yes in [false, true] {
        let (code, prompts) = served.restore(yes, TERMINALS, &mut Unread).await;
        assert_eq!(code, std::process::ExitCode::SUCCESS, "{prompts}");
        assert_eq!(prompts, "", "{yes}");
    }
    served.stop().await;
}

#[tokio::test]
async fn a_restore_whose_only_lost_connection_was_already_removed_asks_nothing_with_or_without_the_yes_flag()
 {
    for yes in [false, true] {
        let served = Served::start().await;
        served.connect_after_the_backup();
        served.remove_the_connection();
        assert_eq!(served.lost().await, 0);
        let (code, prompts) = served.restore(yes, NOT_TERMINALS[0], &mut Unread).await;
        assert_eq!(code, std::process::ExitCode::SUCCESS, "{yes}: {prompts}");
        assert_eq!(prompts, "", "{yes}");
        served.stop().await;
    }
}

/// The bank the removals below end.
const BANK: &str = "First Platypus Bank";

/// The answers of a Plaid stand-in that takes the keys, reads a bank with no transactions, and removes a connection.
async fn plaid() -> crate::plaid::tests::Fake {
    let ok = |name| crate::plaid::tests::Reply::ok(crate::plaid::tests::fixture(name));
    crate::plaid::tests::serve_by_path(vec![
        ("/link/token/create", ok("link_token_create.json")),
        ("/item/get", ok("item_get_healthy.json")),
        ("/accounts/get", ok("accounts_get.json")),
        ("/transactions/sync", ok("transactions_sync_empty.json")),
        ("/item/remove", ok("item_remove.json")),
    ])
    .await
}

/// How many removals `fake` was asked for.
fn removals(fake: crate::plaid::tests::Fake) -> usize {
    fake.requests()
        .iter()
        .filter(|request| request.path == "/item/remove")
        .count()
}

impl Served {
    /// Adds a live connection of `institution` with two open accounts, made at `connected_at`.
    fn connect_bank(&self, institution: &str, connected_at: i64) -> crate::storage::ConnectionId {
        crate::storage::testing::add_bank(
            &self.database(),
            "item-bank",
            Some(institution),
            2,
            connected_at,
        )
    }

    /// Stores made-up Plaid keys, which the stand-in takes.
    async fn store_keys(&self) {
        let request = crate::ops::SetPlaidKeysRequest {
            environment: Environment::Sandbox,
            client_id: crate::secret::Secret::new("sentinel-client-id".to_owned()),
            secret: crate::secret::Secret::new("sentinel-plaid-secret".to_owned()),
        };
        let stored = super::ask_owner(&self.settings, "set_plaid_keys", &request)
            .await
            .unwrap()
            .unwrap();
        assert!(stored.ok, "{}", stored.body);
    }

    /// Runs the removal of `connection`, with `yes`, with standard input and standard error terminals as `terminals` says, reading `input`; returns its exit code, what it wrote on standard error, and the code of the refusal it wrote on standard output, if any.
    async fn remove(
        &self,
        connection: crate::storage::ConnectionId,
        yes: bool,
        terminals: super::Terminals,
        input: &mut impl std::io::BufRead,
    ) -> (std::process::ExitCode, String, Option<String>) {
        let mut prompts = Vec::new();
        let mut answers = Vec::new();
        let code = super::removal::remove_asking(
            &self.settings,
            connection,
            yes,
            terminals,
            input,
            &mut prompts,
            &mut answers,
        )
        .await
        .unwrap();
        let prompts = String::from_utf8(prompts).unwrap();
        let answers = String::from_utf8(answers).unwrap();
        for text in [&prompts, &answers] {
            assert!(!text.contains("sentinel"), "{text}");
            assert!(!text.contains("item-"), "{text}");
        }
        let refusal = (!answers.is_empty()).then(|| {
            assert_eq!(answers.lines().count(), 1, "{answers}");
            let refusal: serde_json::Value = serde_json::from_str(&answers).unwrap();
            assert_eq!(refusal["ok"], false, "{answers}");
            assert!(
                refusal["error"]["hint"].as_str().unwrap().contains("--yes"),
                "{answers}"
            );
            refusal["error"]["code"].as_str().unwrap().to_owned()
        });
        (code, prompts, refusal)
    }

    /// Whether the engine still holds `connection` live.
    async fn is_live(&self, connection: crate::storage::ConnectionId) -> bool {
        let request = crate::ops::CheckRemovalRequest { connection };
        let checked = super::ask_owner(&self.settings, "check_remove_connection", &request)
            .await
            .unwrap()
            .unwrap();
        assert!(checked.ok, "{}", checked.body);
        !checked.body["data"]["removed"].as_bool().unwrap()
    }
}

/// An answer at the terminal that comes after `meanwhile` happened: what changes while the question waits.
struct After<F: FnOnce()> {
    meanwhile: Option<F>,
    answer: &'static [u8],
}

impl<F: FnOnce()> std::io::Read for After<F> {
    fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
        panic!("the answer is read as a line")
    }
}

impl<F: FnOnce()> std::io::BufRead for After<F> {
    fn fill_buf(&mut self) -> std::io::Result<&[u8]> {
        if let Some(meanwhile) = self.meanwhile.take() {
            meanwhile();
        }
        Ok(self.answer)
    }

    fn consume(&mut self, read: usize) {
        self.answer = &self.answer[read..];
    }
}

/// The answer yes, after `meanwhile` happened.
fn yes_after<F: FnOnce()>(meanwhile: F) -> After<F> {
    After {
        meanwhile: Some(meanwhile),
        answer: b"yes\n",
    }
}

#[test]
fn the_removal_notice_names_the_connection_its_bank_and_how_many_open_accounts_close() {
    let notice = |institution: Option<&str>, open_accounts| {
        super::removal::removal_notice(
            crate::storage::ConnectionId(4),
            &crate::storage::RemovableConnection {
                institution: institution.map(str::to_owned),
                open_accounts,
                connected_at: "2026-12-01T00:00:00Z".parse().unwrap(),
                removed: false,
            },
        )
    };
    for (institution, open_accounts, said) in [
        (
            Some(BANK),
            2,
            "This ends connection 4: First Platypus Bank, and closes its 2 open accounts.",
        ),
        (
            Some("Tartan\u{1b}[2J Bank"),
            1,
            "This ends connection 4: Tartan[2J Bank, and closes its 1 open account.",
        ),
        (
            None,
            0,
            "This ends connection 4: a bank with no name, which has no open account.",
        ),
        (
            Some("\u{202e}First\u{200b} Platypus\u{2066} Bank"),
            2,
            "This ends connection 4: First Platypus Bank, and closes its 2 open accounts.",
        ),
        (
            Some(" \u{200b}\u{202e} "),
            2,
            "This ends connection 4: a bank with no name, and closes its 2 open accounts.",
        ),
        (
            Some("\u{2800}\u{301} -"),
            2,
            "This ends connection 4: a bank with no name, and closes its 2 open accounts.",
        ),
        (
            Some("\u{9280}\u{884c}"),
            2,
            "This ends connection 4: \u{9280}\u{884c}, and closes its 2 open accounts.",
        ),
    ] {
        let notice = notice(institution, open_accounts);
        assert!(notice.starts_with(said), "{notice}");
        for told in [
            "cannot be undone",
            "Posted purchases stay counted",
            "pending ones no longer count",
            "On Plaid's Trial plan the connection is not given back",
        ] {
            assert!(notice.contains(told), "{told}: {notice}");
        }
    }
}

#[tokio::test]
async fn yes_at_the_terminal_removes_the_bank_after_the_notice_and_one_question() {
    for answer in ["yes\n", " YES \n", "Yes"] {
        let fake = plaid().await;
        let served = Served::start_at(Some(fake.stand_in())).await;
        served.store_keys().await;
        let bank = served.connect_bank(BANK, crate::storage::testing::CONNECTED_AT);
        let (code, prompts, refusal) = served
            .remove(bank, false, TERMINALS, &mut answer.as_bytes())
            .await;
        assert_eq!(
            code,
            std::process::ExitCode::SUCCESS,
            "{answer:?}: {prompts}"
        );
        assert_eq!(refusal, None);
        assert!(
            prompts.starts_with("This ends connection 1: First Platypus Bank"),
            "{prompts}"
        );
        assert!(
            prompts.ends_with("Remove this bank? Answer yes or no [no]: "),
            "{prompts}"
        );
        assert_eq!(prompts.matches("Remove this bank?").count(), 1, "{prompts}");
        assert!(!served.is_live(bank).await, "{answer:?}");
        served.stop().await;
        assert_eq!(removals(fake), 1, "{answer:?}");
    }
}

#[tokio::test]
async fn anything_but_yes_removes_nothing_and_never_asks_plaid() {
    let fake = plaid().await;
    let served = Served::start_at(Some(fake.stand_in())).await;
    served.store_keys().await;
    let bank = served.connect_bank(BANK, crate::storage::testing::CONNECTED_AT);
    for answer in ["no\n", "n\n", "y\n", "\n", "", "yes please\n", "1\n"] {
        let (code, prompts, refusal) = served
            .remove(bank, false, TERMINALS, &mut answer.as_bytes())
            .await;
        assert_eq!(
            code,
            std::process::ExitCode::from(1),
            "{answer:?}: {prompts}"
        );
        assert_eq!(refusal.as_deref(), Some("removal_not_confirmed"));
        assert!(prompts.ends_with("Nothing was removed.\n"), "{prompts}");
        assert!(served.is_live(bank).await, "{answer:?}");
    }
    for terminals in NOT_TERMINALS {
        let (code, prompts, refusal) = served.remove(bank, false, terminals, &mut Unread).await;
        assert_eq!(code, std::process::ExitCode::from(1), "{terminals:?}");
        assert_eq!(refusal.as_deref(), Some("removal_not_confirmed"));
        assert!(!prompts.contains("Remove this bank?"), "{prompts}");
        assert!(prompts.contains("nothing was removed"), "{prompts}");
        assert!(prompts.contains("--yes"), "{prompts}");
        assert!(served.is_live(bank).await, "{terminals:?}");
    }
    served.stop().await;
    assert_eq!(removals(fake), 0);
}

#[tokio::test]
async fn a_removal_that_is_not_confirmed_leaves_the_database_byte_for_byte() {
    // With no keys stored the server never reads the bank, so nothing but the command could change the database. A removal it sent would be refused for the missing keys, so the code tells that it sent none.
    let served = Served::start().await;
    let bank = served.connect_bank(BANK, crate::storage::testing::CONNECTED_AT);
    let before = served.bytes();
    for answer in ["no\n", "\n", ""] {
        let (code, prompts, refusal) = served
            .remove(bank, false, TERMINALS, &mut answer.as_bytes())
            .await;
        assert_eq!(refusal.as_deref(), Some("removal_not_confirmed"));
        assert_eq!(
            code,
            std::process::ExitCode::from(1),
            "{answer:?}: {prompts}"
        );
        assert!(served.bytes() == before, "{answer:?}: the database changed");
    }
    for terminals in NOT_TERMINALS {
        let (code, prompts, refusal) = served.remove(bank, false, terminals, &mut Unread).await;
        assert_eq!(refusal.as_deref(), Some("removal_not_confirmed"));
        assert_eq!(code, std::process::ExitCode::from(1), "{prompts}");
        assert!(
            served.bytes() == before,
            "{terminals:?}: the database changed"
        );
    }
    served.stop().await;
}

#[tokio::test]
async fn the_yes_flag_removes_the_bank_after_the_notice_with_no_question() {
    let fake = plaid().await;
    let served = Served::start_at(Some(fake.stand_in())).await;
    served.store_keys().await;
    let bank = served.connect_bank(BANK, crate::storage::testing::CONNECTED_AT);
    let (code, prompts, refusal) = served
        .remove(bank, true, NOT_TERMINALS[0], &mut Unread)
        .await;
    assert_eq!(code, std::process::ExitCode::SUCCESS, "{prompts}");
    assert_eq!(refusal, None);
    assert!(
        prompts.starts_with("This ends connection 1: First Platypus Bank"),
        "{prompts}"
    );
    assert!(!prompts.contains("Remove this bank?"), "{prompts}");
    assert!(!served.is_live(bank).await);
    served.stop().await;
    assert_eq!(removals(fake), 1);
}

#[tokio::test]
async fn a_connection_that_does_not_exist_or_was_removed_is_answered_with_no_question() {
    let served = Served::start().await;
    let bank = served.connect_bank(BANK, crate::storage::testing::CONNECTED_AT);
    crate::storage::testing::remove_connection(&served.database(), "item-bank");
    for yes in [false, true] {
        let (code, prompts, _) = served.remove(bank, yes, TERMINALS, &mut Unread).await;
        assert_eq!(code, std::process::ExitCode::SUCCESS, "{yes}: {prompts}");
        assert_eq!(prompts, "", "{yes}");
        let missing = crate::storage::ConnectionId(99);
        let (code, prompts, _) = served.remove(missing, yes, TERMINALS, &mut Unread).await;
        assert_eq!(code, std::process::ExitCode::from(1), "{yes}: {prompts}");
        assert_eq!(prompts, "", "{yes}");
    }
    served.stop().await;
}

/// Standard error of a command, where `meanwhile` happens once the command wrote there.
struct ThenChanges<F: FnOnce()> {
    meanwhile: Option<F>,
    written: Vec<u8>,
}

impl<F: FnOnce()> std::io::Write for ThenChanges<F> {
    fn write(&mut self, text: &[u8]) -> std::io::Result<usize> {
        if let Some(meanwhile) = self.meanwhile.take() {
            meanwhile();
        }
        self.written.write(text)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[tokio::test]
async fn the_yes_flag_removes_nothing_when_the_bank_changed_and_speaks_of_no_question() {
    let served = Served::start().await;
    let bank = served.connect_bank(BANK, crate::storage::testing::CONNECTED_AT);
    let database = served.database();
    let mut prompts = ThenChanges {
        meanwhile: Some(|| {
            crate::storage::testing::add_account(&database, bank, "account-new");
        }),
        written: Vec::new(),
    };
    let mut answers = Vec::new();
    let code = super::removal::remove_asking(
        &served.settings,
        bank,
        true,
        NOT_TERMINALS[0],
        &mut Unread,
        &mut prompts,
        &mut answers,
    )
    .await
    .unwrap();
    assert_eq!(code, std::process::ExitCode::from(1));
    let answers = String::from_utf8(answers).unwrap();
    assert!(answers.contains("removal_not_confirmed"), "{answers}");
    let prompts = String::from_utf8(prompts.written).unwrap();
    assert!(
        prompts.contains("The connection changed after this command read it"),
        "{prompts}"
    );
    assert!(!prompts.contains("question"), "{prompts}");
    assert!(served.is_live(bank).await);
    served.stop().await;
}

#[tokio::test]
async fn an_answer_that_is_not_text_is_no_for_a_removal_and_for_a_restore() {
    let served = Served::start().await;
    let bank = served.connect_bank(BANK, crate::storage::testing::CONNECTED_AT);
    for answer in [&b"\xff\n"[..], b"yes\xff\n", b"\xffyes"] {
        let (code, prompts, refusal) = served.remove(bank, false, TERMINALS, &mut &*answer).await;
        assert_eq!(code, std::process::ExitCode::from(1), "{answer:?}");
        assert_eq!(refusal.as_deref(), Some("removal_not_confirmed"));
        assert!(prompts.ends_with("Nothing was removed.\n"), "{prompts}");
        // The restore checks its refusal on standard output itself.
        let (code, prompts) = served.restore(false, TERMINALS, &mut &*answer).await;
        assert_eq!(code, std::process::ExitCode::from(1), "{answer:?}");
        assert!(prompts.contains(super::NOT_RESTORED), "{prompts}");
        assert!(served.is_live(bank).await, "{answer:?}");
    }
    served.stop().await;
}

#[test]
fn a_yes_to_a_bank_removed_while_the_question_waited_prints_that_nothing_was_removed() {
    // The command prints the server's answer on its own standard output, so this runs the test of that removal in a child process and reads what it printed.
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "client::tests::a_yes_to_a_bank_removed_while_the_question_waited_is_answered_as_already_removed",
            "--exact",
            "--nocapture",
        ])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let printed = String::from_utf8(output.stdout).unwrap();
    assert!(printed.contains("1 passed"), "{printed}");
    assert!(printed.contains(r#""removed":false"#), "{printed}");
}

#[tokio::test]
async fn a_yes_to_a_bank_that_changed_while_the_question_waited_removes_nothing() {
    let fake = plaid().await;
    let served = Served::start_at(Some(fake.stand_in())).await;
    served.store_keys().await;
    let bank = served.connect_bank(BANK, crate::storage::testing::CONNECTED_AT);
    let database = served.database();
    let mut answer = yes_after(|| {
        crate::storage::testing::add_account(&database, bank, "account-new");
    });
    let (code, prompts, refusal) = served.remove(bank, false, TERMINALS, &mut answer).await;
    assert_eq!(code, std::process::ExitCode::from(1), "{prompts}");
    assert_eq!(refusal.as_deref(), Some("removal_not_confirmed"));
    assert!(
        prompts.contains("The connection changed after this command read it"),
        "{prompts}"
    );
    assert!(served.is_live(bank).await);
    served.stop().await;
    assert_eq!(removals(fake), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_yes_never_removes_the_connection_a_restore_put_in_the_place_of_the_one_shown() {
    let fake = plaid().await;
    let served = Served::start_at(Some(fake.stand_in())).await;
    served.store_keys().await;
    let connected_at = crate::storage::testing::CONNECTED_AT;
    let shown = served.connect_bank(BANK, connected_at);
    // The backup holds no connection, so the next one gets the identifier again. It has the same bank and as many accounts: only when it was made differs.
    let mut answer = yes_after(|| {
        tokio::task::block_in_place(|| {
            tokio::runtime::Handle::current().block_on(async {
                let restored = served.restore(true, NOT_TERMINALS[0], &mut Unread).await;
                assert_eq!(restored.0, std::process::ExitCode::SUCCESS, "{restored:?}");
            });
        });
        assert_eq!(served.connect_bank(BANK, connected_at + 1), shown);
    });
    let (code, prompts, refusal) = served.remove(shown, false, TERMINALS, &mut answer).await;
    assert_eq!(code, std::process::ExitCode::from(1), "{prompts}");
    assert_eq!(refusal.as_deref(), Some("removal_not_confirmed"));
    assert!(served.is_live(shown).await);
    served.stop().await;
    assert_eq!(removals(fake), 0);
}

#[tokio::test]
async fn a_yes_to_a_bank_removed_while_the_question_waited_is_answered_as_already_removed() {
    let fake = plaid().await;
    let served = Served::start_at(Some(fake.stand_in())).await;
    served.store_keys().await;
    let bank = served.connect_bank(BANK, crate::storage::testing::CONNECTED_AT);
    let database = served.database();
    let mut answer = yes_after(|| {
        crate::storage::testing::remove_connection(&database, "item-bank");
    });
    let (code, prompts, refusal) = served.remove(bank, false, TERMINALS, &mut answer).await;
    assert_eq!(code, std::process::ExitCode::SUCCESS, "{prompts}");
    assert_eq!(refusal, None);
    served.stop().await;
    assert_eq!(removals(fake), 0);
}

/// Stores a waiting sign-in of `kind` in the served database; returns the database, the sign-in, and the answer of the command that started it.
async fn started(
    served: &Served,
    kind: crate::storage::SignInKind,
) -> (
    crate::storage::Database,
    crate::storage::SignIn,
    super::Answered,
) {
    let crate::storage::Opened::Ready(database) = crate::storage::open(&served.database()).unwrap()
    else {
        panic!("the served database is never newer");
    };
    // Plaid gives every sign-in its own link token.
    let earlier = crate::storage::testing::sign_ins(&served.database()).len();
    let new = crate::storage::NewSignIn {
        kind,
        link_token: crate::secret::Secret::new(format!("sentinel-link-token-{earlier}")),
        url: crate::secret::Secret::new(
            "https://hosted.plaid.example/link/placeholder-1".to_owned(),
        ),
        expires_at: "2099-01-01T00:00:00Z".parse().unwrap(),
        now: jiff::Timestamp::now(),
    };
    let stored = database.start_sign_in(new).await.unwrap().unwrap().0;
    let answered = super::Answered {
        ok: true,
        body: serde_json::json!({"data": {
            "id": stored.id,
            "url": "https://hosted.plaid.example/link/placeholder-1",
            "expires_at": "2099-01-01T00:00:00Z",
        }}),
    };
    (database, stored, answered)
}

/// Stores a sign-in of `kind` in the served database and ends it as expired; returns the answer of the command that started it.
async fn expired(served: &Served, kind: crate::storage::SignInKind) -> super::Answered {
    let (database, stored, answered) = started(served, kind).await;
    database
        .end_sign_in(
            stored.id,
            crate::storage::Ending::Expired,
            jiff::Timestamp::now(),
        )
        .await
        .unwrap()
        .unwrap();
    answered
}

#[tokio::test]
async fn following_an_expired_connect_or_repair_ends_at_once_as_an_engine_error() {
    let served = Served::start().await;
    let connection =
        crate::storage::testing::add_connection(&served.database(), "item-r", "sentinel-token-r");
    for (kind, resume, connects) in [
        (
            crate::storage::SignInKind::Connect,
            "bagang bank connect",
            true,
        ),
        (
            crate::storage::SignInKind::Repair(connection),
            "bagang bank repair 1",
            false,
        ),
    ] {
        let started = expired(&served, kind).await;
        // A sign-in still waiting would be asked about again after 5 seconds.
        let code = tokio::time::timeout(
            std::time::Duration::from_secs(4),
            super::follow(&served.settings, &started, resume, connects),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(
            code,
            std::process::ExitCode::from(super::ENGINE_ERROR),
            "{resume}"
        );
    }
    served.stop().await;
}

#[test]
fn following_an_expired_connect_or_repair_prints_its_expired_notice() {
    // The command writes the notice to its own standard error, so this runs the test above in a child process of this test binary and reads what it wrote.
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "client::tests::following_an_expired_connect_or_repair_ends_at_once_as_an_engine_error",
            "--exact",
            "--nocapture",
        ])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let printed = String::from_utf8(output.stderr).unwrap();
    for notice in [
        super::expired_notice("bagang bank connect", true),
        super::expired_notice("bagang bank repair 1", false),
    ] {
        assert_eq!(printed.matches(&notice).count(), 1, "{printed}");
    }
}

/// Starts a sign-in of `kind` in the served database, lets `answer` of Plaid end it, and returns the exit code of the command that follows it.
async fn follow_ended_at_plaid(
    served: &Served,
    kind: crate::storage::SignInKind,
    resume: &str,
    connects: bool,
    answer: String,
) -> std::process::ExitCode {
    let (database, _, started) = started(served, kind).await;
    // A connect that ended before is still asked about while the next sign-in is followed.
    let fake = crate::plaid::tests::serve_by_path(vec![(
        "/link/token/get",
        crate::plaid::tests::Reply::ok(answer),
    )])
    .await;
    let watcher = crate::sign_in::SignIns::new(
        std::sync::Arc::new(database),
        std::sync::Arc::new(crate::plaid::Bank::new(Some(fake.client()))),
        std::time::Duration::from_millis(10),
    );
    watcher.resume().await;
    // The command asks at once and then every 5 seconds, so the sign-in must have ended before its first question.
    for _ in 0..1000 {
        let states = crate::storage::testing::sign_ins(&served.database());
        if states.iter().all(|(state, _)| state != "waiting") {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    let code = tokio::time::timeout(
        std::time::Duration::from_secs(4),
        super::follow(&served.settings, &started, resume, connects),
    )
    .await
    .unwrap()
    .unwrap();
    watcher.stop().await;
    code
}

#[tokio::test]
async fn following_a_sign_in_that_fails_at_plaid_ends_as_an_engine_error() {
    let served = Served::start().await;
    let connection =
        crate::storage::testing::add_connection(&served.database(), "item-r", "sentinel-token-r");
    for (kind, resume, connects) in [
        (
            crate::storage::SignInKind::Connect,
            "bagang bank connect",
            true,
        ),
        (
            crate::storage::SignInKind::Repair(connection),
            "bagang bank repair 1",
            false,
        ),
    ] {
        let failed = crate::plaid::tests::fixture("link_token_get_failed.json");
        let code = follow_ended_at_plaid(&served, kind, resume, connects, failed).await;
        assert_eq!(
            code,
            std::process::ExitCode::from(super::ENGINE_ERROR),
            "{resume}"
        );
    }
    served.stop().await;
}

#[test]
fn following_a_sign_in_that_fails_at_plaid_prints_the_error_code_and_the_command_to_run_again() {
    // The command writes to its own standard error, so this runs the test above in a child process and reads what it wrote.
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "client::tests::following_a_sign_in_that_fails_at_plaid_ends_as_an_engine_error",
            "--exact",
            "--nocapture",
        ])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let printed = String::from_utf8(output.stderr).unwrap();
    for resume in ["bagang bank connect", "bagang bank repair 1"] {
        let notice = printed
            .lines()
            .find(|line| line.contains("ended") && line.contains(&format!("run {resume} again")))
            .unwrap();
        assert!(notice.contains("INSTITUTION_DOWN"), "{notice}");
        assert!(notice.contains("Do not use the old address"), "{notice}");
    }
    let answered = String::from_utf8(output.stdout).unwrap();
    assert!(answered.contains("INSTITUTION_DOWN"), "{answered}");
    assert!(!answered.contains("hosted.plaid.example"), "{answered}");
    assert!(!printed.contains("-message"), "{printed}");
    assert!(!printed.contains("sentinel"), "{printed}");
}

#[test]
fn a_sign_in_that_ended_at_the_trial_limit_says_so_and_advises_no_other_try() {
    for (resume, connects) in [
        ("bagang bank connect", true),
        ("bagang bank repair 1", false),
    ] {
        let notice = super::cancelled_notice(Some("TRIAL_CONNECTION_LIMIT"), resume, connects);
        for part in [
            "The sign-in ended",
            "connection limit of Plaid's Trial plan is reached",
            "removed bank gives no connection back",
            "paid plan",
        ] {
            assert!(notice.contains(part), "{notice}");
        }
        for advice in ["again", "new address", "TRIAL_CONNECTION_LIMIT"] {
            assert!(!notice.contains(advice), "{notice}");
        }
    }
}

#[tokio::test]
async fn following_a_connect_finished_with_no_public_token_ends_as_an_engine_error() {
    let served = Served::start().await;
    let (_, answer) = crate::plaid::tests::successes_without_a_token().remove(0);
    let connect = crate::storage::SignInKind::Connect;
    let code = follow_ended_at_plaid(&served, connect, "bagang bank connect", true, answer).await;
    assert_eq!(code, std::process::ExitCode::from(super::ENGINE_ERROR));
    served.stop().await;
}

#[test]
fn following_a_connect_finished_with_no_public_token_says_that_no_connection_was_stored() {
    // The command writes to its own standard error, so this runs the test above in a child process and reads what it wrote.
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "client::tests::following_a_connect_finished_with_no_public_token_ends_as_an_engine_error",
            "--exact",
            "--nocapture",
        ])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let printed = String::from_utf8(output.stderr).unwrap();
    let notices: Vec<&str> = printed
        .lines()
        .filter(|line| line.contains("The sign-in ended"))
        .collect();
    let [notice] = notices[..] else {
        panic!("the sign-in has one notice: {printed}");
    };
    for said in [
        "Plaid reported it finished",
        "No connection was stored",
        "Plaid may still count one",
        "run bagang bank connect again",
        "Do not use the old address",
    ] {
        assert!(notice.contains(said), "{said}: {notice}");
    }
    let answered = String::from_utf8(output.stdout).unwrap();
    assert!(answered.contains("NO_PUBLIC_TOKEN"), "{answered}");
    assert!(!answered.contains("hosted.plaid.example"), "{answered}");
    for text in [&printed, &answered] {
        assert!(!text.contains("connected"), "{text}");
        assert!(!text.contains("sentinel"), "{text}");
        assert!(!text.contains("Placeholder Bank"), "{text}");
    }
}

#[tokio::test]
async fn following_a_cancelled_sign_in_ends_as_an_engine_error() {
    let served = Served::start().await;
    let connection =
        crate::storage::testing::add_connection(&served.database(), "item-r", "sentinel-token-r");
    for (kind, resume, connects) in [
        (
            crate::storage::SignInKind::Connect,
            "bagang bank connect",
            true,
        ),
        (
            crate::storage::SignInKind::Repair(connection),
            "bagang bank repair 1",
            false,
        ),
    ] {
        let (database, stored, started) = started(&served, kind).await;
        let now = jiff::Timestamp::now();
        if connects {
            let cancelled = crate::storage::Ending::Cancelled;
            let ended = database.end_sign_in(stored.id, cancelled, now).await;
            ended.unwrap().unwrap();
        } else {
            let removed = database.remove_connection(connection, now).await;
            assert!(removed.unwrap().unwrap());
        }
        let code = tokio::time::timeout(
            std::time::Duration::from_secs(4),
            super::follow(&served.settings, &started, resume, connects),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(
            code,
            std::process::ExitCode::from(super::ENGINE_ERROR),
            "{resume}"
        );
    }
    served.stop().await;
}

#[test]
fn following_a_cancelled_sign_in_prints_why_it_may_have_ended_and_what_to_run() {
    // The command writes to its own standard error, so this runs the test above in a child process and reads what it wrote.
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "client::tests::following_a_cancelled_sign_in_ends_as_an_engine_error",
            "--exact",
            "--nocapture",
        ])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let printed = String::from_utf8(output.stderr).unwrap();
    let notices: Vec<&str> = printed
        .lines()
        .filter(|line| line.contains("The sign-in ended"))
        .collect();
    let [connect, repair] = notices[..] else {
        panic!("each sign-in has one notice: {printed}");
    };
    for notice in [connect, repair] {
        assert!(notice.contains("it was cancelled"), "{notice}");
        assert!(notice.contains("failed at Plaid"), "{notice}");
        assert!(notice.contains("Do not use the old address"), "{notice}");
    }
    assert!(
        connect.contains("run bagang bank connect again"),
        "{connect}"
    );
    assert!(!connect.contains("removed"), "{connect}");
    // The connection of this repair was removed, and a repair of it is refused.
    assert!(
        repair.contains("If the connection was removed, its posted purchases stay counted, and in this version totals can be wrong after the same bank is connected again."),
        "{repair}"
    );
    assert!(
        repair.contains("Otherwise run bagang bank repair 1 again"),
        "{repair}"
    );
    assert!(!repair.contains("bagang bank connect"), "{repair}");
}

/// The arguments of `bagang import csv` with the whole layout of a file, its amount in a debit and a credit column.
const CSV_ARGS: [&str; 17] = [
    "import",
    "csv",
    "april.csv",
    "--account",
    "7",
    "--currency",
    "USD",
    "--date-column",
    "Date",
    "--date-format",
    "MM/DD/YYYY",
    "--description-column",
    "Description",
    "--debit-column",
    "Debit",
    "--credit-column",
    "Credit",
];

/// `CSV_ARGS` without `flags` and their values.
fn csv_without(flags: &[&str]) -> Vec<&'static str> {
    let mut args = CSV_ARGS.to_vec();
    for flag in flags {
        let at = args.iter().position(|arg| arg == flag).unwrap();
        args.drain(at..at + 2);
    }
    args
}

/// The owner command and the request that `bagang` with `args`, an import command, sends.
fn import_sent(args: &[&str]) -> (&'static str, serde_json::Value) {
    let args = std::iter::once("bagang").chain(args.iter().copied());
    let cli = <crate::app::Cli as clap::Parser>::try_parse_from(args).unwrap();
    let crate::app::Command::Import(command) = cli.command else {
        panic!("not an import command: {cli:?}");
    };
    super::import_request(command).unwrap()
}

#[test]
fn an_ofx_import_sends_the_full_path_and_the_account() {
    let (operation, request) = import_sent(&["import", "ofx", "march.qfx", "--account", "7"]);
    assert_eq!(operation, "import_ofx");
    let file = std::env::current_dir().unwrap().join("march.qfx");
    assert_eq!(request, serde_json::json!({"file": file, "account": 7}));
}

#[test]
fn a_csv_import_sends_the_full_path_the_account_and_the_layout_as_stated() {
    let (operation, request) = import_sent(&CSV_ARGS);
    assert_eq!(operation, "import_csv");
    let file = std::env::current_dir().unwrap().join("april.csv");
    let stated = serde_json::json!({
        "file": file,
        "account": 7,
        "layout": {
            "currency": "USD",
            "date_column": "Date",
            "date_format": "MM/DD/YYYY",
            "description_column": "Description",
            "amount": {"debit_credit": {"debit": "Debit", "credit": "Credit"}},
        },
    });
    assert_eq!(request, stated);
}

#[test]
fn a_csv_import_sends_the_sign_rule_and_the_date_format_it_was_given() {
    for (sign, rule) in [
        ("positive-left", "positive_left"),
        ("positive-entered", "positive_entered"),
    ] {
        let mut args = csv_without(&["--debit-column", "--credit-column"]);
        args.extend(["--amount-column", "Amount", "--sign", sign]);
        let (_, request) = import_sent(&args);
        assert_eq!(
            request["layout"]["amount"],
            serde_json::json!({"signed": {"column": "Amount", "sign": rule}})
        );
    }
    for format in ["YYYY-MM-DD", "MM/DD/YYYY", "DD/MM/YYYY"] {
        let mut args = csv_without(&["--date-format"]);
        args.extend(["--date-format", format]);
        assert_eq!(import_sent(&args).1["layout"]["date_format"], format);
    }
}

/// Checks that `bagang` with `args` is a usage error.
fn usage_error(args: &[&str]) {
    let args = std::iter::once("bagang").chain(args.iter().copied());
    let error = <crate::app::Cli as clap::Parser>::try_parse_from(args).unwrap_err();
    assert_eq!(error.exit_code(), 2, "{error}");
}

#[test]
fn an_ofx_import_without_an_account_is_a_usage_error() {
    usage_error(&["import", "ofx", "march.ofx"]);
}

#[test]
fn a_csv_import_that_leaves_out_part_of_the_layout_is_a_usage_error() {
    for flag in [
        "--currency",
        "--date-column",
        "--date-format",
        "--description-column",
        "--debit-column",
        "--credit-column",
    ] {
        usage_error(&csv_without(&[flag]));
    }
    let mut both = CSV_ARGS.to_vec();
    both.extend(["--amount-column", "Amount", "--sign", "positive-left"]);
    usage_error(&both);
    let mut no_sign = csv_without(&["--debit-column", "--credit-column"]);
    no_sign.extend(["--amount-column", "Amount"]);
    usage_error(&no_sign);
    let mut two_digit_year = csv_without(&["--date-format"]);
    two_digit_year.extend(["--date-format", "MM/DD/YY"]);
    usage_error(&two_digit_year);
}

/// The accounts of a bank as the server lists them: a card with one other account to choose, and a card the bank no longer reports, which has no name, no digits, and nothing to choose.
const LISTED: &str = r#"[
    {"connection": 2, "provider_account": "account-card-2", "ended": false, "name": "Credit\u001b[2J Card", "last_four": "1111",
     "account": {"id": 4, "name": "Travel card", "institution": "Placeholder\u0007 Bank", "last_four": "2222", "closed": false},
     "choices": [{"id": 3, "name": "Old\u001b card", "institution": "Placeholder Bank", "last_four": "3333", "closed": true}]},
    {"connection": 1, "provider_account": "account-card-1", "ended": true, "name": "", "last_four": null,
     "account": {"id": 3, "name": "Old card", "institution": null, "last_four": " ", "closed": true},
     "choices": []}
]"#;

/// Asks which account of `listed` to correct, reading `answers`, and returns the correction as it is sent and everything written.
fn correction(listed: &str, answers: &str) -> (anyhow::Result<Option<serde_json::Value>>, String) {
    let listed: Vec<super::ListedAccount> = serde_json::from_str(listed).unwrap();
    let mut prompts = Vec::new();
    let result = super::ask_correction(&listed, &mut answers.as_bytes(), &mut prompts)
        .map(|request| request.map(|request| serde_json::to_value(request).unwrap()));
    (result, String::from_utf8(prompts).unwrap())
}

#[test]
fn the_accounts_of_a_bank_are_listed_with_the_stored_account_of_each() {
    for answers in ["", "\n", "  \n"] {
        let (request, prompts) = correction(LISTED, answers);
        assert_eq!(request.unwrap(), None, "{answers:?}");
        let lines: Vec<&str> = prompts.lines().collect();
        assert_eq!(
            lines[1..3],
            [
                "1. Credit[2J Card ending in 1111: belongs to account 4, Travel card ending in 2222 at Placeholder Bank",
                "2. an account with no name (no longer reported): belongs to account 3, Old card",
            ]
        );
        assert_eq!(lines.len(), 4, "one question: {prompts}");
    }
}

#[test]
fn the_chosen_account_or_a_new_one_makes_one_correction() {
    let (request, prompts) = correction(LISTED, "1\n1\n");
    assert_eq!(
        request.unwrap().unwrap(),
        serde_json::json!({"connection": 2, "provider_account": "account-card-2", "from": 4, "to": 3})
    );
    assert!(
        prompts.contains(
            "\n1. account 3, Old card ending in 3333 at Placeholder Bank\n2. a new account\n"
        ),
        "{prompts}"
    );
    assert!(
        !prompts.chars().any(|c| c.is_control() && c != '\n'),
        "{prompts:?}"
    );
    let (request, _) = correction(LISTED, " 1 \n2\n");
    assert_eq!(
        request.unwrap().unwrap(),
        serde_json::json!({"connection": 2, "provider_account": "account-card-2", "from": 4, "to": null})
    );
    let (request, prompts) = correction(LISTED, "2\n1");
    assert_eq!(
        request.unwrap().unwrap(),
        serde_json::json!({"connection": 1, "provider_account": "account-card-1", "from": 3, "to": null}),
        "the correction names the removed connection that reported the account"
    );
    assert!(prompts.contains("\n1. a new account\n"), "{prompts}");
}

/// Input to the questions of [`LISTED`] that ends early, or that is not a listed number.
const UNFIT: [&str; 8] = [
    "0\n", "3\n", "-1\n", "card\n", "1\n", "1\n0\n", "1\n3\n", "1\n\n",
];

#[test]
fn an_answer_that_is_no_listed_number_or_an_early_end_of_input_makes_no_correction() {
    for answers in UNFIT {
        let (request, _) = correction(LISTED, answers);
        let error = request.unwrap_err().to_string();
        assert!(error.contains("nothing was"), "{answers:?}: {error}");
    }
}

#[test]
fn the_other_accounts_that_may_be_wrong_are_named_without_control_characters() {
    let written = |unsure: serde_json::Value| {
        let mut prompts = Vec::new();
        super::write_unsure(serde_json::from_value(unsure).unwrap(), &mut prompts).unwrap();
        String::from_utf8(prompts).unwrap()
    };
    assert_eq!(written(serde_json::json!([])), "");
    let unsure = serde_json::json!([
        {"id": 3, "name": "Old\u{1b} card", "institution": "Placeholder Bank", "last_four": "3333", "closed": true},
        {"id": 4, "name": "Travel card", "institution": null, "last_four": null, "closed": false},
    ]);
    let expected = "account 3, Old card ending in 3333 at Placeholder Bank; account 4, Travel card";
    assert_eq!(written(unsure), format!("{}: {expected}\n", super::UNSURE));
}

#[test]
fn an_answer_is_printed_with_control_and_invisible_characters_as_json_escapes() {
    for (text, printed) in [
        ("\u{9b}2J", r#""\u009b2J""#),
        ("Travel\u{202e} card", r#""Travel\u202e card""#),
        ("\u{7f}", r#""\u007f""#),
        ("\u{e0049}", r#""\udb40\udc49""#),
        ("\\\u{9b}", r#""\\\u009b""#),
        ("\u{1b}[2J\n", r#""\u001b[2J\n""#),
        ("Café 日本 \"🏦\"", r#""Café 日本 \"🏦\"""#),
    ] {
        let body = serde_json::json!(text).to_string();
        assert_eq!(super::escaped(&body), printed, "{text:?}");
    }
}

proptest::proptest! {
    #![proptest_config(crate::proptest_cases::config(256))]

    #[test]
    fn an_answer_printed_keeps_its_value_and_holds_only_shown_characters(
        name in proptest::prelude::any::<String>(),
        hidden in "[\\x7f-\\x9f\u{200b}-\u{202e}\u{2066}-\u{2069}\u{feff}\u{e0020}-\u{e007f}\\\\\"]{0,8}",
    ) {
        let body = serde_json::json!({name.clone(): hidden.clone(), "data": [name, hidden]});
        let printed = super::escaped(&body.to_string());
        proptest::prop_assert!(printed.chars().all(crate::bank_text::shown), "{:?}", printed);
        proptest::prop_assert_eq!(serde_json::from_str::<serde_json::Value>(&printed).unwrap(), body);
    }
}

#[test]
fn names_are_shown_without_characters_that_hide_or_reorder_text() {
    let listed = LISTED
        .replace("Travel card", "Travel\u{202e} card")
        .replace("Credit", "Cre\u{200b}dit")
        .replace("3333", "33\u{2066}33")
        .replace("Placeholder", "Place\u{202e}holder");
    assert_ne!(listed, LISTED);
    let (request, prompts) = correction(&listed, "1\n1\n");
    assert!(request.unwrap().is_some());
    assert!(
        !prompts.chars().any(crate::bank_text::invisible),
        "{prompts:?}"
    );
    assert!(prompts.contains("Travel card ending in 2222"), "{prompts}");
    assert!(prompts.contains("Old card ending in 3333"), "{prompts}");
    assert!(prompts.contains("at Placeholder Bank"), "{prompts}");

    let hidden = QUESTIONS
        .replace("Checking", "Check\u{202e}ing")
        .replace("Old checking", "Old\u{200b} checking")
        .replace("Placeholder", "Place\u{2066}holder")
        .replace("0000", "00\u{202e}00");
    assert_ne!(hidden, QUESTIONS);
    let (answers, prompts) = run_answers(&asked(&hidden), "y\n1\n");
    assert!(answers.is_ok());
    assert!(
        !prompts.chars().any(crate::bank_text::invisible),
        "{prompts:?}"
    );
    assert!(prompts.contains("Placeholder"), "{prompts}");
}

#[tokio::test]
async fn bank_accounts_names_the_accounts_that_may_be_wrong_after_the_correction() {
    let data = tempfile::tempdir().unwrap();
    let settings = crate::settings::Settings {
        data_dir: data.path().to_path_buf(),
        port: 0,
        backups_dir: data.path().join("backups"),
        plaid_stand_in: None,
    };
    let answers = |data: &str| {
        let body = format!(r#"{{"data": {data}}}"#);
        axum::routing::post(move || std::future::ready(body))
    };
    let corrected = r#"{"account": 3, "unsure": [
        {"id": 5, "name": "Third card", "institution": "Placeholder Bank", "last_four": "5555", "closed": true}
    ]}"#;
    let engine = axum::Router::new()
        .route(
            "/owner/bank_accounts",
            answers(&format!(r#"{{"accounts": {LISTED}}}"#)),
        )
        .route("/owner/correct_account", answers(corrected));
    let socket = data.path().join(crate::server::OWNER_SOCKET);
    let listener = tokio::net::UnixListener::bind(socket).unwrap();
    let engine = tokio::spawn(async move { axum::serve(listener, engine).await });

    let mut prompts = Vec::new();
    let code = super::bank_accounts(
        &settings,
        crate::storage::ConnectionId(2),
        &mut "1\n1\n".as_bytes(),
        &mut prompts,
    )
    .await
    .unwrap();
    engine.abort();

    let prompts = String::from_utf8(prompts).unwrap();
    assert_eq!(code, std::process::ExitCode::SUCCESS, "{prompts}");
    assert!(super::UNSURE.starts_with("These accounts may have reported "));
    let expected = "account 5, Third card ending in 5555 at Placeholder Bank";
    assert!(
        prompts.ends_with(&format!("{}: {expected}\n", super::UNSURE)),
        "{prompts}"
    );
}

#[test]
fn a_bank_with_no_account_says_so_and_asks_nothing() {
    let mut prompts = Vec::new();
    let request = super::ask_correction(&[], &mut Unread, &mut prompts).unwrap();
    assert!(request.is_none());
    let prompts = String::from_utf8(prompts).unwrap();
    assert_eq!(prompts, format!("{}\n", super::NO_ACCOUNT));
}

#[tokio::test]
async fn bank_accounts_sends_the_one_correction_the_owner_chose_and_nothing_on_any_other_input() {
    let served = Served::start().await;
    let database = served.database();
    let connection = crate::storage::testing::add_connection(&database, "item-b", "token-b");
    let live = crate::storage::testing::add_account(&database, connection, "account-1");
    let request = crate::ops::CreateAccountRequest {
        name: "Old checking".to_owned(),
    };
    let made = super::ask_owner(&served.settings, "create_account", &request)
        .await
        .unwrap()
        .unwrap();
    assert!(made.ok, "{}", made.body);
    crate::storage::testing::journal_feed(&database, live, connection, "account-1");
    let old = serde_json::from_value(made.body["data"]["id"].clone()).unwrap();
    rusqlite::Connection::open(&database)
        .unwrap()
        .execute_batch("UPDATE provider_connections SET provider_institution = 'bank-1'")
        .unwrap();
    let earlier = crate::storage::testing::earlier_connection(&database, old, "account-old");
    crate::storage::testing::remove_connection(&database, "item-of-account-old");
    crate::storage::testing::name_as(&database, earlier, connection);
    rusqlite::Connection::open(&database)
        .unwrap()
        .execute_batch(
            "UPDATE accounts SET closed = 1, provider_connection_id = NULL, provider_account = NULL WHERE name = 'Old checking'",
        )
        .unwrap();
    let state = || {
        (
            crate::storage::testing::batches(&database),
            crate::storage::testing::account_rows(&database),
        )
    };
    let before = state();
    let run = async |connection, answers: &str| {
        super::bank_accounts(
            &served.settings,
            connection,
            &mut answers.as_bytes(),
            &mut Vec::new(),
        )
        .await
    };
    for answers in ["", "\n"] {
        let code = run(connection, answers).await.unwrap();
        assert_eq!(code, std::process::ExitCode::SUCCESS, "{answers:?}");
        assert_eq!(state(), before, "{answers:?}");
    }
    for answers in UNFIT {
        assert!(run(connection, answers).await.is_err(), "{answers:?}");
        assert_eq!(state(), before, "{answers:?}");
    }
    let unknown = run(crate::storage::ConnectionId(99), "1\n1\n")
        .await
        .unwrap();
    assert_eq!(unknown, std::process::ExitCode::from(1));
    assert_eq!(state(), before);

    let code = run(connection, "1\n1\n").await.unwrap();
    assert_eq!(code, std::process::ExitCode::SUCCESS);
    let (batches, rows) = state();
    assert_eq!(batches.len(), before.0.len() + 1);
    assert_eq!(batches[before.0.len()].operation, "correct_account");
    assert!(rows[0].3, "the account the bank's account left is closed");
    assert_eq!(
        (rows[1].3, rows[1].4, rows[1].5.as_deref()),
        (false, Some(connection.0), Some("account-1"))
    );
    served.stop().await;
}

#[tokio::test]
async fn bank_accounts_asks_nothing_when_the_engine_cannot_be_reached() {
    let data = tempfile::tempdir().unwrap();
    let settings = crate::settings::Settings {
        data_dir: data.path().to_path_buf(),
        port: 0,
        backups_dir: data.path().join("backups"),
        plaid_stand_in: None,
    };
    let connection = crate::storage::ConnectionId(1);
    let mut prompts = Vec::new();
    let code = super::bank_accounts(&settings, connection, &mut Unread, &mut prompts)
        .await
        .unwrap();
    assert_eq!(code, std::process::ExitCode::from(3));
    assert!(prompts.is_empty());
}

/// The engine answers as when its own watch finishes the sign-in while the command's answers are checked.
#[tokio::test]
async fn a_connect_that_the_server_finished_first_ends_well() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let data = tempfile::tempdir().unwrap();
    let settings = crate::settings::Settings {
        data_dir: data.path().to_path_buf(),
        port: 0,
        backups_dir: data.path().join("backups"),
        plaid_stand_in: None,
    };
    let looks = std::sync::Arc::new(AtomicUsize::new(0));
    let looked = std::sync::Arc::clone(&looks);
    let look = move || {
        let state = match looked.fetch_add(1, Ordering::SeqCst) {
            0 => "answering",
            _ => "finished",
        };
        let data = serde_json::json!({"state": state, "questions": [], "error_code": null});
        std::future::ready(serde_json::json!({ "data": data }).to_string())
    };
    let refused = || {
        let body = serde_json::json!({"error": {"code": "sign_in_not_waiting"}});
        std::future::ready((axum::http::StatusCode::CONFLICT, body.to_string()))
    };
    let engine = axum::Router::new()
        .route("/owner/sign_in", axum::routing::post(look))
        .route("/owner/answer_sign_in", axum::routing::post(refused));
    let socket = data.path().join(crate::server::OWNER_SOCKET);
    let listener = tokio::net::UnixListener::bind(socket).unwrap();
    let engine = tokio::spawn(async move { axum::serve(listener, engine).await });

    let started = super::Answered {
        ok: true,
        body: serde_json::json!({"data": {"id": 1, "url": "", "expires_at": ""}}),
    };
    let code = super::follow(&settings, &started, "bagang bank connect", true)
        .await
        .unwrap();
    engine.abort();

    assert_eq!(code, std::process::ExitCode::SUCCESS);
    assert_eq!(looks.load(Ordering::SeqCst), 2);
}
