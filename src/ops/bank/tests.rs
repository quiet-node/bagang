use super::{
    AnswerSignInRequest, BankAccounts, BankAccountsRequest, CheckRemovalRequest,
    ConnectBankRequest, CorrectAccountRequest, CorrectedAccount, RemoveConnectionRequest,
    RepairConnectionRequest, Settled, SignInAnswer, SignInRequest, account_name, answer_sign_in,
    bank_accounts, cancel_sign_in, check_remove_connection, connect_bank, correct_account,
    remove_connection, repair_connection, settle, sign_in,
};
use crate::bank_text::BankText;
use crate::money::Cents;
use crate::ops::{Caller, OpError};
use crate::plaid::tests::{Fake, Reply, fixture, serve};
use crate::plaid::{Bank, Changes, History, Skipped, Transaction};
use crate::secret::Secret;
use crate::sign_in::SignIns;
use crate::storage::testing::{
    StoredBatch, account_rows, add_account, add_closed_account, add_connection, batches,
    connection as stored_connection, earlier_connection, entries, links, name_as, sign_ins,
    stored_token, transactions,
};
use crate::storage::{
    self, AccountId, ConnectionId, DATABASE_FILE, Database, Ending, HeldConnection, NewSignIn,
    Opened, RemovableConnection, SignInId, SignInKind, SignInState,
};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

/// The link token and the access token of these tests: every scan for a secret looks for `sentinel`.
const LINK_TOKEN: &str = "sentinel-link-token";
const ACCESS_TOKEN: &str = "sentinel-access-token";
/// The address of the session the stand-in creates; it is shown to the owner, so it is no sentinel.
const URL: &str = "https://hosted.plaid.example/link/placeholder-1";

/// What the owner was shown of a connection, where a test does not look at it.
fn shown() -> RemovableConnection {
    RemovableConnection {
        institution: None,
        open_accounts: 0,
        connected_at: now(),
        removed: false,
    }
}

struct Setup {
    _dir: tempfile::TempDir,
    path: PathBuf,
    database: Arc<Database>,
    /// Watches sign-ins with no Plaid client, so no task calls the stand-in.
    sign_ins: SignIns,
}

fn setup() -> Setup {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(DATABASE_FILE);
    let Opened::Ready(database) = storage::open(&path).unwrap() else {
        panic!("a new database is never newer");
    };
    let database = Arc::new(database);
    let sign_ins = SignIns::new(
        Arc::clone(&database),
        Arc::new(Bank::default()),
        Duration::from_secs(60),
    );
    Setup {
        _dir: dir,
        path,
        database,
        sign_ins,
    }
}

fn now() -> jiff::Timestamp {
    jiff::Timestamp::from_millisecond(1_765_000_000_000).unwrap()
}

fn agent() -> Caller {
    Caller::Agent(crate::ops::Agent {
        id: storage::KeyId(1),
        name: "agent".to_owned(),
        kind: storage::KeyKind::Full,
    })
}

/// The session Plaid creates, with the link token of these tests.
fn created() -> Reply {
    Reply::ok(fixture("link_token_create.json").replace("link-token-placeholder-1", LINK_TOKEN))
}

/// The accounts of the held connection, as Plaid reports them.
fn accounts() -> Reply {
    Reply::ok(fixture("accounts_get.json"))
}

fn bank_of(fake: &Fake) -> Bank {
    Bank::new(Some(fake.client()))
}

impl Setup {
    async fn connect(&self, bank: &Bank) -> Result<super::SignInStarted, OpError> {
        connect_bank(
            &self.database,
            Caller::Owner,
            ConnectBankRequest {},
            bank,
            &self.sign_ins,
            now(),
        )
        .await
    }

    /// A connect sign-in that finished at Plaid, holding the connection of `accounts_get.json`.
    async fn answering(&self) -> SignInId {
        let new = NewSignIn {
            kind: SignInKind::Connect,
            link_token: Secret::new(LINK_TOKEN.to_owned()),
            url: Secret::new(URL.to_owned()),
            expires_at: now(),
            now: now(),
        };
        let (session, _) = self.database.start_sign_in(new).await.unwrap().unwrap();
        let held = HeldConnection {
            access_token: Secret::new(ACCESS_TOKEN.to_owned()),
            provider_item: "item-placeholder-1".to_owned(),
        };
        assert!(
            self.database
                .sign_in_answered(session.id, held)
                .await
                .unwrap()
                .unwrap()
        );
        session.id
    }

    async fn view(&self, bank: &Bank, id: SignInId) -> Result<super::SignInView, OpError> {
        sign_in(
            &self.database,
            Caller::Owner,
            SignInRequest { id },
            bank,
            now(),
        )
        .await
    }

    async fn answer(
        &self,
        bank: &Bank,
        id: SignInId,
        answers: Vec<SignInAnswer>,
    ) -> Result<storage::Connected, OpError> {
        let request = AnswerSignInRequest { id, answers };
        answer_sign_in(&self.database, Caller::Owner, request, bank, now()).await
    }

    async fn cancel(&self, id: SignInId) -> Result<super::SignInCancelled, OpError> {
        cancel_sign_in(&self.database, Caller::Owner, SignInRequest { id }, now()).await
    }

    /// Everything the database holds that could carry a secret by mistake: every journal entry.
    fn journal_text(&self) -> String {
        format!("{:?}", entries(&self.path))
    }
}

fn answer(provider_account: &str, same_as: Option<AccountId>) -> SignInAnswer {
    SignInAnswer {
        provider_account: provider_account.to_owned(),
        same_as,
    }
}

#[tokio::test]
async fn a_sign_in_shows_its_address_only_while_it_waits() {
    let setup = setup();
    let fake = serve(vec![created()]).await;
    let bank = bank_of(&fake);
    let id = setup.connect(&bank).await.unwrap().id;
    let shown = serde_json::to_value(setup.view(&bank, id).await.unwrap()).unwrap();
    assert_eq!(shown["url"], URL);
    setup.cancel(id).await.unwrap();
    let shown = serde_json::to_value(setup.view(&bank, id).await.unwrap()).unwrap();
    assert_eq!(shown["state"], "cancelled");
    assert_eq!(shown.get("url"), Some(&serde_json::Value::Null));
}

#[tokio::test]
async fn connect_asks_plaid_for_730_days_of_history_on_its_hosted_page() {
    let setup = setup();
    let fake = serve(vec![created()]).await;
    let bank = bank_of(&fake);
    let started = setup.connect(&bank).await.unwrap();
    assert_eq!(started.state, SignInState::Waiting);
    assert_eq!(started.url.expose(), URL);
    // The address stops working 4 hours after creation, before the link token's expiration.
    assert_eq!(
        started.expires_at,
        now()
            .checked_add(jiff::SignedDuration::from_hours(4))
            .unwrap()
    );
    let shown = serde_json::to_value(&started).unwrap();
    assert_eq!(shown["url"], URL, "the owner is shown the address");
    assert!(!shown.to_string().contains("sentinel"), "{shown}");
    let requests = fake.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].path, "/link/token/create");
    assert_eq!(requests[0].body["transactions"]["days_requested"], 730);
    assert_eq!(
        requests[0].body["products"],
        serde_json::json!(["transactions"])
    );
    assert_eq!(
        requests[0].body["hosted_link"]["url_lifetime_seconds"],
        4 * 60 * 60
    );
    assert_eq!(sign_ins(&setup.path), [("waiting".to_owned(), false)]);
    assert!(batches(&setup.path).is_empty(), "a sign-in writes no batch");
    setup.sign_ins.stop().await;
}

#[tokio::test]
async fn the_status_of_a_waiting_sign_in_shows_when_its_address_stops_working() {
    let setup = setup();
    let fake = serve(vec![created()]).await;
    let bank = bank_of(&fake);
    let started = setup.connect(&bank).await.unwrap();
    let view = setup.view(&bank, started.id).await.unwrap();
    assert_eq!(view.state, SignInState::Waiting);
    assert_eq!(
        view.expires_at,
        now()
            .checked_add(jiff::SignedDuration::from_hours(4))
            .unwrap()
    );
    assert_eq!(view.expires_at, started.expires_at);
    assert_eq!(fake.requests().len(), 1, "the status asks Plaid nothing");
    setup.sign_ins.stop().await;
}

#[tokio::test]
async fn connect_run_again_resumes_the_open_sign_in_with_no_call_to_plaid() {
    let setup = setup();
    let fake = serve(vec![created()]).await;
    let bank = bank_of(&fake);
    let first = setup.connect(&bank).await.unwrap();
    let again = setup.connect(&bank).await.unwrap();
    assert_eq!(again, first);
    assert_eq!(fake.requests().len(), 1);
    assert_eq!(sign_ins(&setup.path).len(), 1);
    setup.sign_ins.stop().await;
}

#[tokio::test]
async fn an_expired_sign_in_still_being_read_is_reported_as_waiting_and_its_address_is_not_given() {
    let setup = setup();
    let connection = add_connection(&setup.path, "item-old", "sentinel-old-token");
    for kind in [SignInKind::Connect, SignInKind::Repair(connection)] {
        let new = NewSignIn {
            kind,
            link_token: Secret::new(LINK_TOKEN.to_owned()),
            url: Secret::new(URL.to_owned()),
            expires_at: now(),
            now: now(),
        };
        let (open, _) = setup.database.start_sign_in(new).await.unwrap().unwrap();
        let fake = serve(vec![]).await;
        let bank = bank_of(&fake);
        let error = match kind {
            SignInKind::Connect => setup.connect(&bank).await.unwrap_err(),
            SignInKind::Repair(connection) => setup.repair(&bank, connection).await.unwrap_err(),
        };
        assert!(
            matches!(error, OpError::SignInWaiting { id, .. } if id == open.id),
            "{error}"
        );
        assert!(fake.requests().is_empty());
        setup.cancel(open.id).await.unwrap();
    }
    setup.sign_ins.stop().await;
}

#[tokio::test]
async fn connect_without_plaid_keys_is_refused_and_stores_nothing() {
    let setup = setup();
    let error = setup.connect(&Bank::default()).await.unwrap_err();
    assert!(matches!(error, OpError::PlaidKeysMissing), "{error}");
    assert!(sign_ins(&setup.path).is_empty());
}

#[tokio::test]
async fn connect_while_a_repair_is_open_is_refused() {
    let setup = setup();
    let connection = add_connection(&setup.path, "item-old", "sentinel-old-token");
    let new = NewSignIn {
        kind: SignInKind::Repair(connection),
        link_token: Secret::new(LINK_TOKEN.to_owned()),
        url: Secret::new(URL.to_owned()),
        expires_at: now(),
        now: now(),
    };
    let (repair, _) = setup.database.start_sign_in(new).await.unwrap().unwrap();
    let fake = serve(vec![]).await;
    let error = setup.connect(&bank_of(&fake)).await.unwrap_err();
    assert!(
        matches!(error, OpError::SignInWaiting { id, .. } if id == repair.id),
        "{error}"
    );
    assert!(fake.requests().is_empty());
}

#[tokio::test]
async fn connect_at_the_trial_plan_s_connection_limit_says_so_and_stores_nothing() {
    let setup = setup();
    let refusal = Reply::status(429, fixture("error_trial_connection_limit.json"));
    let fake = serve(vec![refusal]).await;
    let error = setup.connect(&bank_of(&fake)).await.unwrap_err();
    assert_eq!(error.code(), "plaid_trial_connection_limit");
    let said = format!("{error}. {}", error.hint());
    for part in [
        "connection limit of Plaid's Trial plan is reached",
        "removed bank gives no connection back",
        "paid plan",
    ] {
        assert!(said.contains(part), "{said}");
    }
    assert!(!said.contains("again"), "{said}");
    assert!(sign_ins(&setup.path).is_empty());
}

#[tokio::test]
async fn connect_that_plaid_rate_limits_otherwise_is_answered_as_unreachable() {
    let setup = setup();
    for body in [
        fixture("error_rate_limit.json"),
        "{}".to_owned(),
        "not json".to_owned(),
    ] {
        let fake = serve(vec![Reply::status(429, body)]).await;
        let error = setup.connect(&bank_of(&fake)).await.unwrap_err();
        assert!(matches!(error, OpError::PlaidUnreachable), "{error}");
    }
    assert!(sign_ins(&setup.path).is_empty());
}

#[tokio::test]
async fn connect_when_plaid_cannot_be_reached_stores_nothing() {
    let setup = setup();
    for reply in [
        None,
        Some(Reply::status(500, "{}")),
        Some(Reply::ok("not json")),
    ] {
        let fake = match reply {
            None => Fake::unreachable().await,
            Some(reply) => serve(vec![reply]).await,
        };
        let error = setup.connect(&bank_of(&fake)).await.unwrap_err();
        assert!(matches!(error, OpError::PlaidUnreachable), "{error}");
    }
    let fake = serve(vec![Reply::status(
        400,
        fixture("error_invalid_api_keys.json"),
    )])
    .await;
    let error = setup.connect(&bank_of(&fake)).await.unwrap_err();
    assert_eq!(error.code(), "internal");
    assert!(sign_ins(&setup.path).is_empty());
}

#[tokio::test]
async fn a_connect_that_waits_for_answers_is_shown_again_after_its_address_expired() {
    let setup = setup();
    // Its address expires at the time every command of these tests runs.
    let id = setup.answering().await;
    let fake = serve(vec![]).await;
    let shown = setup.connect(&bank_of(&fake)).await.unwrap();
    assert_eq!((shown.id, shown.state), (id, SignInState::Answering));
    assert!(fake.requests().is_empty());
}

#[tokio::test]
async fn an_answering_sign_in_asks_about_each_new_account_with_its_closed_matches() {
    let setup = setup();
    let closed = add_closed_account(&setup.path, "Old checking", "Placeholder Bank", "0000");
    add_closed_account(&setup.path, "Other bank", "Other Bank", "0000");
    let id = setup.answering().await;
    let fake = serve(vec![accounts()]).await;
    let view = setup.view(&bank_of(&fake), id).await.unwrap();
    assert_eq!(view.state, SignInState::Answering);
    let asked: Vec<(&str, &str, Option<&str>, Vec<AccountId>)> = view
        .questions
        .iter()
        .map(|question| {
            (
                question.provider_account.as_str(),
                question.name.as_str(),
                question.last_four.as_deref(),
                question.matches.iter().map(|account| account.id).collect(),
            )
        })
        .collect();
    assert_eq!(
        asked,
        [
            ("account-checking-1", "Checking", Some("0000"), vec![closed]),
            ("account-card-1", "Credit Card", None, vec![]),
        ]
    );
    let requests = fake.requests();
    assert_eq!(requests[0].path, "/accounts/get");
    assert_eq!(requests[0].body["access_token"], ACCESS_TOKEN);
    let shown = serde_json::to_string(&view).unwrap();
    assert!(!shown.contains("sentinel"), "{shown}");
}

#[tokio::test]
async fn yes_reopens_the_closed_account_and_joins_it_to_the_new_connection() {
    let setup = setup();
    let closed = add_closed_account(&setup.path, "Old checking", "Placeholder Bank", "0000");
    let id = setup.answering().await;
    let fake = serve(vec![accounts()]).await;
    let connected = setup
        .answer(
            &bank_of(&fake),
            id,
            vec![answer("account-checking-1", Some(closed))],
        )
        .await
        .unwrap();
    assert_eq!(connected.accounts[0], closed);
    let connection = Some(connected.connection.0);
    let s = |text: &str| Some(text.to_owned());
    assert_eq!(
        account_rows(&setup.path),
        [
            (
                "Old checking".to_owned(),
                s("Placeholder Bank"),
                s("0000"),
                false,
                connection,
                s("account-checking-1")
            ),
            (
                "Credit Card".to_owned(),
                s("Placeholder Bank"),
                None,
                false,
                connection,
                s("account-card-1")
            ),
        ]
    );
    assert_eq!(
        batches(&setup.path),
        [StoredBatch {
            actor: "owner".to_owned(),
            operation: "connect_bank".to_owned()
        }]
    );
    assert_eq!(sign_ins(&setup.path), [("finished".to_owned(), false)]);
    let journal = setup.journal_text();
    assert!(!journal.contains("sentinel"), "{journal}");
}

#[tokio::test]
async fn no_creates_a_new_account_and_leaves_the_closed_one_closed() {
    let setup = setup();
    let closed = add_closed_account(&setup.path, "Old checking", "Placeholder Bank", "0000");
    let id = setup.answering().await;
    let fake = serve(vec![accounts()]).await;
    let connected = setup
        .answer(
            &bank_of(&fake),
            id,
            vec![answer("account-checking-1", None)],
        )
        .await
        .unwrap();
    assert_eq!(connected.accounts.len(), 2);
    assert!(!connected.accounts.contains(&closed));
    let rows = account_rows(&setup.path);
    assert_eq!(rows.len(), 3);
    assert!(rows[0].3, "the closed account stays closed");
    assert_eq!(rows[0].4, None);
    assert_eq!(rows[1].0, "Checking");
    assert_eq!(rows[1].4, Some(connected.connection.0));
    assert_eq!(batches(&setup.path).len(), 1);
}

#[tokio::test]
async fn answers_that_do_not_fit_the_questions_are_refused_and_nothing_is_saved() {
    let setup = setup();
    let closed = add_closed_account(&setup.path, "Old checking", "Placeholder Bank", "0000");
    let other = add_closed_account(&setup.path, "Other", "Other Bank", "0000");
    let id = setup.answering().await;
    let refused = [
        vec![],
        vec![answer("account-checking-1", Some(other))],
        vec![answer("account-card-1", Some(closed))],
        vec![
            answer("account-checking-1", None),
            answer("account-checking-1", None),
        ],
        vec![
            answer("account-checking-1", None),
            answer("account-unknown", None),
        ],
    ];
    let fake = serve(refused.iter().map(|_| accounts()).collect()).await;
    let bank = bank_of(&fake);
    for answers in refused {
        let label = format!("{answers:?}");
        let error = setup.answer(&bank, id, answers).await.unwrap_err();
        assert!(matches!(error, OpError::SignInAnswersInvalid), "{label}");
    }
    assert!(batches(&setup.path).is_empty());
    assert_eq!(sign_ins(&setup.path), [("answering".to_owned(), true)]);
}

#[tokio::test]
async fn a_second_answer_changes_nothing_and_says_the_sign_in_finished() {
    let setup = setup();
    let id = setup.answering().await;
    let fake = serve(vec![accounts()]).await;
    let bank = bank_of(&fake);
    setup.answer(&bank, id, vec![]).await.unwrap();
    let error = setup.answer(&bank, id, vec![]).await.unwrap_err();
    assert!(
        matches!(
            error,
            OpError::SignInNotWaiting {
                state: SignInState::Finished,
                ..
            }
        ),
        "{error}"
    );
    assert_eq!(batches(&setup.path).len(), 1);
    let view = setup.view(&bank, id).await.unwrap();
    assert_eq!(view.state, SignInState::Finished);
    assert!(view.connection.is_some());
    assert!(view.questions.is_empty());
}

#[tokio::test]
async fn a_connection_plaid_no_longer_knows_ends_the_sign_in_and_drops_its_token() {
    for answering in [false, true] {
        let setup = setup();
        let id = setup.answering().await;
        let fake = serve(vec![Reply::status(
            400,
            fixture("error_item_not_found.json"),
        )])
        .await;
        let bank = bank_of(&fake);
        if answering {
            let error = setup.answer(&bank, id, vec![]).await.unwrap_err();
            assert!(
                matches!(
                    error,
                    OpError::SignInNotWaiting {
                        state: SignInState::Expired,
                        ..
                    }
                ),
                "{error}"
            );
        } else {
            let view = setup.view(&bank, id).await.unwrap();
            assert_eq!(view.state, SignInState::Expired);
            assert!(view.questions.is_empty());
        }
        assert_eq!(sign_ins(&setup.path), [("expired".to_owned(), false)]);
        assert!(batches(&setup.path).is_empty());
    }
}

#[tokio::test]
async fn questions_need_the_plaid_keys_and_plaid() {
    let setup = setup();
    let id = setup.answering().await;
    let error = setup.view(&Bank::default(), id).await.unwrap_err();
    assert!(matches!(error, OpError::PlaidKeysMissing), "{error}");
    let fake = Fake::unreachable().await;
    let error = setup.view(&bank_of(&fake), id).await.unwrap_err();
    assert!(matches!(error, OpError::PlaidUnreachable), "{error}");
    let mut other: serde_json::Value = serde_json::from_str(&fixture("accounts_get.json")).unwrap();
    other["item"]["item_id"] = "item-other".into();
    let fake = serve(vec![Reply::ok(other.to_string())]).await;
    let error = setup.view(&bank_of(&fake), id).await.unwrap_err();
    assert_eq!(error.code(), "internal");
    assert_eq!(sign_ins(&setup.path), [("answering".to_owned(), true)]);
}

#[tokio::test]
async fn a_sign_in_that_does_not_exist_is_not_found() {
    let setup = setup();
    let fake = serve(vec![]).await;
    let bank = bank_of(&fake);
    let missing = SignInId(42);
    for error in [
        setup.view(&bank, missing).await.unwrap_err(),
        setup.answer(&bank, missing, vec![]).await.unwrap_err(),
        setup.cancel(missing).await.unwrap_err(),
    ] {
        assert!(matches!(error, OpError::SignInNotFound), "{error}");
    }
}

#[tokio::test]
async fn a_waiting_sign_in_is_cancelled_once_and_an_answering_one_is_answered_instead() {
    let setup = setup();
    let fake = serve(vec![created()]).await;
    let started = setup.connect(&bank_of(&fake)).await.unwrap();
    for _ in 0..2 {
        let cancelled = setup.cancel(started.id).await.unwrap();
        assert_eq!(cancelled.state, SignInState::Cancelled);
    }
    assert_eq!(sign_ins(&setup.path), [("cancelled".to_owned(), false)]);
    let fake = serve(vec![]).await;
    let error = setup
        .answer(&bank_of(&fake), started.id, vec![])
        .await
        .unwrap_err();
    assert!(
        matches!(
            error,
            OpError::SignInNotWaiting {
                state: SignInState::Cancelled,
                ..
            }
        ),
        "{error}"
    );
    let id = setup.answering().await;
    let error = setup.cancel(id).await.unwrap_err();
    assert!(
        matches!(
            error,
            OpError::SignInNotWaiting {
                state: SignInState::Answering,
                ..
            }
        ),
        "{error}"
    );
    assert_eq!(sign_ins(&setup.path)[1], ("answering".to_owned(), true));
    setup.sign_ins.stop().await;
}

#[tokio::test]
async fn agents_may_run_none_of_the_connect_commands() {
    let setup = setup();
    let fake = serve(vec![]).await;
    let bank = bank_of(&fake);
    let id = SignInId(1);
    let errors = [
        connect_bank(
            &setup.database,
            agent(),
            ConnectBankRequest {},
            &bank,
            &setup.sign_ins,
            now(),
        )
        .await
        .map(drop),
        sign_in(&setup.database, agent(), SignInRequest { id }, &bank, now())
            .await
            .map(drop),
        answer_sign_in(
            &setup.database,
            agent(),
            AnswerSignInRequest {
                id,
                answers: vec![],
            },
            &bank,
            now(),
        )
        .await
        .map(drop),
        cancel_sign_in(&setup.database, agent(), SignInRequest { id }, now())
            .await
            .map(drop),
        repair_connection(
            &setup.database,
            agent(),
            RepairConnectionRequest {
                connection: ConnectionId(1),
            },
            &bank,
            &setup.sign_ins,
            now(),
        )
        .await
        .map(drop),
        remove_connection(
            &setup.database,
            agent(),
            RemoveConnectionRequest {
                connection: ConnectionId(1),
                shown: shown(),
            },
            &bank,
            now(),
        )
        .await
        .map(drop),
    ];
    for error in errors {
        assert!(matches!(error, Err(OpError::NotAllowed)), "{error:?}");
    }
    assert!(fake.requests().is_empty());
}

#[test]
fn an_account_name_from_plaid_is_cleaned_and_cut_like_an_owner_s() {
    assert_eq!(account_name("Checking"), "Checking");
    assert_eq!(
        account_name("  Plaid\u{200b} Saving\u{7}s \n"),
        "Plaid Savings"
    );
    let long = "A".repeat(39) + " BCD";
    assert_eq!(account_name(&long), "A".repeat(39));
    assert_eq!(account_name(&"é".repeat(50)).chars().count(), 40);
    for empty in ["", "   ", "\u{200b}\u{7}"] {
        assert_eq!(account_name(empty), "Bank account");
    }
}

#[test]
fn the_requests_refuse_unknown_fields() {
    for (body, valid) in [(r#"{}"#, true), (r#"{"x": 1}"#, false)] {
        assert_eq!(
            serde_json::from_str::<ConnectBankRequest>(body).is_ok(),
            valid,
            "{body}"
        );
    }
    assert!(serde_json::from_str::<SignInRequest>(r#"{"id": 1}"#).is_ok());
    assert!(serde_json::from_str::<SignInRequest>(r#"{"id": 1, "x": 1}"#).is_err());
    let answered: AnswerSignInRequest = serde_json::from_str(
        r#"{"id": 1, "answers": [{"provider_account": "a"}, {"provider_account": "b", "same_as": 3}]}"#,
    )
    .unwrap();
    assert_eq!(
        answered.answers,
        [answer("a", None), answer("b", Some(AccountId(3)))]
    );
    assert!(
        serde_json::from_str::<AnswerSignInRequest>(
            r#"{"id": 1, "answers": [{"provider_account": "a", "x": 1}]}"#
        )
        .is_err()
    );
    let request = r#"{"connection": 1}"#;
    assert!(serde_json::from_str::<RepairConnectionRequest>(request).is_ok());
    assert!(serde_json::from_str::<CheckRemovalRequest>(request).is_ok());
    assert!(serde_json::from_str::<RemoveConnectionRequest>(request).is_err());
    assert!(serde_json::from_str::<BankAccountsRequest>(request).is_ok());
    for request in [r#"{}"#, r#"{"connection": 1, "x": 1}"#] {
        assert!(serde_json::from_str::<RepairConnectionRequest>(request).is_err());
        assert!(serde_json::from_str::<CheckRemovalRequest>(request).is_err());
        assert!(serde_json::from_str::<BankAccountsRequest>(request).is_err());
    }
    let removal = serde_json::to_value(RemoveConnectionRequest {
        connection: ConnectionId(1),
        shown: shown(),
    })
    .unwrap();
    assert!(serde_json::from_value::<RemoveConnectionRequest>(removal.clone()).is_ok());
    for part in ["", "/shown"] {
        let mut removal = removal.clone();
        removal.pointer_mut(part).unwrap()["x"] = serde_json::json!(1);
        assert!(serde_json::from_value::<RemoveConnectionRequest>(removal).is_err());
    }
    let correction = r#"{"connection": 1, "provider_account": "a", "from": 2"#;
    for (rest, to) in [
        ("}", None),
        (r#", "to": null}"#, None),
        (r#", "to": 3}"#, Some(AccountId(3))),
    ] {
        let request: CorrectAccountRequest =
            serde_json::from_str(&format!("{correction}{rest}")).unwrap();
        assert_eq!(request.to, to, "{rest}");
    }
    assert!(
        serde_json::from_str::<CorrectAccountRequest>(&format!(r#"{correction}, "x": 1}}"#))
            .is_err()
    );
}

impl Setup {
    async fn repair(
        &self,
        bank: &Bank,
        connection: ConnectionId,
    ) -> Result<super::SignInStarted, OpError> {
        repair_connection(
            &self.database,
            Caller::Owner,
            RepairConnectionRequest { connection },
            bank,
            &self.sign_ins,
            now(),
        )
        .await
    }

    /// Removes `connection` as it is stored now.
    async fn remove(
        &self,
        bank: &Bank,
        connection: ConnectionId,
    ) -> Result<super::RemovedConnection, OpError> {
        let check = CheckRemovalRequest { connection };
        let shown = check_remove_connection(&self.database, Caller::Owner, check).await?;
        self.remove_shown(bank, connection, shown).await
    }

    /// Removes `connection` after the owner was shown `shown`.
    async fn remove_shown(
        &self,
        bank: &Bank,
        connection: ConnectionId,
        shown: RemovableConnection,
    ) -> Result<super::RemovedConnection, OpError> {
        remove_connection(
            &self.database,
            Caller::Owner,
            RemoveConnectionRequest { connection, shown },
            bank,
            now(),
        )
        .await
    }
}

#[tokio::test]
async fn repair_opens_an_update_mode_sign_in_from_the_stored_token_and_makes_no_connection() {
    let setup = setup();
    let connection = add_connection(&setup.path, "item-old", ACCESS_TOKEN);
    let fake = serve(vec![created()]).await;
    let bank = bank_of(&fake);
    let started = setup.repair(&bank, connection).await.unwrap();
    assert_eq!(started.state, SignInState::Waiting);
    assert_eq!(started.url.expose(), URL);
    // The address stops working 4 hours after creation, before the link token's expiration.
    assert_eq!(
        started.expires_at,
        now()
            .checked_add(jiff::SignedDuration::from_hours(4))
            .unwrap()
    );
    let shown = serde_json::to_value(&started).unwrap();
    assert!(!shown.to_string().contains("sentinel"), "{shown}");
    let again = setup.repair(&bank, connection).await.unwrap();
    assert_eq!(again, started, "run again, it resumes the open repair");
    let requests = fake.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].path, "/link/token/create");
    assert_eq!(requests[0].body["access_token"], ACCESS_TOKEN);
    assert!(requests[0].body.get("products").is_none());
    assert!(requests[0].body.get("transactions").is_none());
    assert_eq!(
        requests[0].body["hosted_link"]["url_lifetime_seconds"],
        4 * 60 * 60
    );
    let session = setup
        .database
        .read(move |reader| reader.sign_in(started.id))
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(session.kind, SignInKind::Repair(connection));
    assert_eq!(session.expires_at, started.expires_at);
    assert_eq!(sign_ins(&setup.path), [("waiting".to_owned(), false)]);
    assert_eq!(
        batches(&setup.path).len(),
        1,
        "starting a repair writes no batch"
    );
    assert_eq!(
        stored_token(&setup.path, connection),
        (ACCESS_TOKEN.to_owned(), "item-old".to_owned(), 1)
    );
    setup.sign_ins.stop().await;
}

#[tokio::test]
async fn repair_while_another_sign_in_is_open_is_refused() {
    let setup = setup();
    let connection = add_connection(&setup.path, "item-old", ACCESS_TOKEN);
    let other = add_connection(&setup.path, "item-other", "sentinel-other-token");
    let fake = serve(vec![created()]).await;
    let open = setup.repair(&bank_of(&fake), other).await.unwrap();
    let fake = serve(vec![]).await;
    let error = setup.repair(&bank_of(&fake), connection).await.unwrap_err();
    assert!(
        matches!(error, OpError::SignInWaiting { id, .. } if id == open.id),
        "{error}"
    );
    setup.cancel(open.id).await.unwrap();
    let id = setup.answering().await;
    let error = setup.repair(&bank_of(&fake), connection).await.unwrap_err();
    assert!(
        matches!(error, OpError::SignInWaiting { id: open, .. } if open == id),
        "{error}"
    );
    assert!(fake.requests().is_empty());
    setup.sign_ins.stop().await;
}

#[tokio::test]
async fn a_repair_that_waited_past_the_expiry_of_the_open_address_returns_no_address() {
    let setup = setup();
    let connection = add_connection(&setup.path, "item-old", ACCESS_TOKEN);
    let open = NewSignIn {
        kind: SignInKind::Repair(connection),
        link_token: Secret::new(LINK_TOKEN.to_owned()),
        url: Secret::new(URL.to_owned()),
        expires_at: now() + jiff::SignedDuration::from_secs(1),
        now: now(),
    };
    let (open, _) = setup.database.start_sign_in(open).await.unwrap().unwrap();
    // The stand-in gives the client its address, and no request is expected.
    let fake = serve(vec![]).await;
    let bank = bank_of(&fake);
    // Another command has the turn, as a check of new keys does, and lets go after the address expired.
    let turn = setup.database.environment_turn().await;
    let letting_go = async {
        tokio::time::sleep(Duration::from_secs(2)).await;
        drop(turn);
    };
    let (repaired, ()) = tokio::join!(setup.repair(&bank, connection), letting_go);
    let refused = repaired.unwrap_err();
    assert!(
        matches!(refused, OpError::SignInWaiting { id, .. } if id == open.id),
        "{refused}"
    );
    assert!(fake.requests().is_empty());
}

#[tokio::test]
async fn repair_needs_a_connection_that_exists_and_is_not_removed_and_the_plaid_keys() {
    let setup = setup();
    let fake = serve(vec![]).await;
    let bank = bank_of(&fake);
    let error = setup.repair(&bank, ConnectionId(99)).await.unwrap_err();
    assert!(matches!(error, OpError::ConnectionNotFound), "{error}");
    let connection = add_connection(&setup.path, "item-old", ACCESS_TOKEN);
    let error = setup
        .repair(&Bank::default(), connection)
        .await
        .unwrap_err();
    assert!(matches!(error, OpError::PlaidKeysMissing), "{error}");
    setup
        .database
        .remove_gone_connection(connection, now())
        .await
        .unwrap()
        .unwrap();
    let error = setup.repair(&bank, connection).await.unwrap_err();
    assert!(matches!(error, OpError::ConnectionRemoved), "{error}");
    assert!(fake.requests().is_empty());
    assert!(sign_ins(&setup.path).is_empty());
}

#[tokio::test]
async fn repair_when_plaid_cannot_be_reached_stores_nothing() {
    let setup = setup();
    let connection = add_connection(&setup.path, "item-old", ACCESS_TOKEN);
    let fake = Fake::unreachable().await;
    let error = setup.repair(&bank_of(&fake), connection).await.unwrap_err();
    assert!(matches!(error, OpError::PlaidUnreachable), "{error}");
    assert!(sign_ins(&setup.path).is_empty());
}

#[tokio::test]
async fn repair_of_a_connection_plaid_no_longer_knows_says_it_was_removed_and_stores_nothing() {
    let setup = setup();
    let connection = add_connection(&setup.path, "item-old", ACCESS_TOKEN);
    let fake = serve(vec![Reply::status(
        400,
        fixture("error_item_not_found.json"),
    )])
    .await;
    let error = setup.repair(&bank_of(&fake), connection).await.unwrap_err();
    assert!(matches!(error, OpError::ConnectionRemoved), "{error}");
    assert!(sign_ins(&setup.path).is_empty());
    assert_eq!(
        batches(&setup.path).len(),
        1,
        "the next sync marks it removed"
    );
}

#[tokio::test]
async fn remove_calls_plaid_then_closes_the_accounts_in_one_owner_batch_and_a_second_remove_changes_nothing()
 {
    let setup = setup();
    let connection = add_connection(&setup.path, "item-old", ACCESS_TOKEN);
    add_account(&setup.path, connection, "account-checking-1");
    let fake = serve(vec![Reply::ok(fixture("item_remove.json"))]).await;
    let removed = setup.remove(&bank_of(&fake), connection).await.unwrap();
    assert!(removed.removed);
    let requests = fake.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].path, "/item/remove");
    assert_eq!(requests[0].body["access_token"], ACCESS_TOKEN);
    assert_eq!(
        batches(&setup.path)[1],
        StoredBatch {
            actor: "owner".to_owned(),
            operation: "remove_connection".to_owned()
        }
    );
    assert_eq!(
        stored_connection(&setup.path, connection).removed_at,
        Some(now().as_millisecond())
    );
    assert!(account_rows(&setup.path)[0].3, "its account is closed");
    assert_eq!(account_rows(&setup.path)[0].4, Some(connection.0));
    assert!(!setup.journal_text().contains("sentinel"));
    let shown = serde_json::to_value(&removed).unwrap();
    assert_eq!(shown, serde_json::json!({"removed": true}));

    let fake = serve(vec![]).await;
    let again = setup.remove(&bank_of(&fake), connection).await.unwrap();
    assert!(!again.removed);
    assert!(fake.requests().is_empty(), "no second call to Plaid");
    assert_eq!(batches(&setup.path).len(), 2);
    let again = setup.remove(&Bank::default(), connection).await.unwrap();
    assert!(!again.removed, "a removed connection needs no keys");
}

/// A restore or an update can change what a number stands for after the owner was shown it.
#[tokio::test]
async fn remove_of_a_connection_that_is_not_what_the_owner_was_shown_is_refused_before_plaid_is_called()
 {
    let setup = setup();
    let connection = add_connection(&setup.path, "item-old", ACCESS_TOKEN);
    add_account(&setup.path, connection, "account-checking-1");
    let check = CheckRemovalRequest { connection };
    let stored = check_remove_connection(&setup.database, Caller::Owner, check)
        .await
        .unwrap();
    let fake = serve(vec![]).await;
    let made = stored.connected_at;
    for shown in [
        RemovableConnection {
            institution: Some("Another Bank".to_owned()),
            ..stored.clone()
        },
        RemovableConnection {
            open_accounts: stored.open_accounts + 1,
            ..stored.clone()
        },
        RemovableConnection {
            connected_at: made - jiff::SignedDuration::from_millis(1),
            ..stored.clone()
        },
        RemovableConnection {
            removed: true,
            ..stored.clone()
        },
    ] {
        let error = setup
            .remove_shown(&bank_of(&fake), connection, shown.clone())
            .await
            .unwrap_err();
        assert_eq!(error.code(), "removal_not_confirmed", "{shown:?}");
    }
    assert!(fake.requests().is_empty());
    assert_eq!(stored_connection(&setup.path, connection).removed_at, None);
    assert!(!account_rows(&setup.path)[0].3);
    assert_eq!(batches(&setup.path).len(), 1);
}

/// What a restore can put under the number of a connection while Plaid is asked to remove it.
#[tokio::test]
async fn a_removal_marks_only_the_connection_plaid_removed_when_a_restore_comes_in_between() {
    for (restored, code) in [
        ("another bank", Some("connection_replaced")),
        ("no connection", Some("connection_replaced")),
        ("the same bank with fewer accounts", None),
    ] {
        let setup = setup();
        let folder = setup.path.with_file_name("saved");
        let saved = async |minute: i64| {
            let at = now() + jiff::SignedDuration::from_mins(minute);
            setup.database.backup(&folder, at).await.unwrap()
        };
        let restore = async |backup: &std::path::Path, minute: i64| {
            let at = now() + jiff::SignedDuration::from_mins(minute);
            let lost = [ConnectionId(1)];
            let restoring = setup.database.restore(backup, &folder, None, &lost, at);
            restoring.await.unwrap();
        };
        let empty = saved(1).await;
        let other = add_connection(&setup.path, "item-other", "sentinel-other-token");
        add_account(&setup.path, other, "account-other");
        let with_other = saved(2).await;
        restore(&empty, 3).await;
        let connection = add_connection(&setup.path, "item-shown", ACCESS_TOKEN);
        assert_eq!(connection, other, "the number is used again");
        add_account(&setup.path, connection, "account-shown");
        let with_shown = saved(4).await;
        add_account(&setup.path, connection, "account-added");
        let backup = match restored {
            "another bank" => with_other,
            "no connection" => empty,
            _ => with_shown,
        };

        let gate = Arc::new(tokio::sync::Notify::new());
        let fake = serve(vec![Reply::ok(fixture("item_remove.json")).once(&gate)]).await;
        let bank = bank_of(&fake);
        let meanwhile = async {
            while fake.received() == 0 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            restore(&backup, 5).await;
            let before = (account_rows(&setup.path), batches(&setup.path).len());
            gate.notify_one();
            before
        };
        let (removed, before) = tokio::join!(setup.remove(&bank, connection), meanwhile);
        assert_eq!(fake.requests()[0].body["access_token"], ACCESS_TOKEN);
        match code {
            Some(code) => {
                assert_eq!(removed.unwrap_err().code(), code, "{restored}");
                let after = (account_rows(&setup.path), batches(&setup.path).len());
                assert_eq!(after, before, "{restored}: nothing changes");
            }
            None => {
                assert!(removed.unwrap().removed, "{restored}");
                assert!(account_rows(&setup.path).iter().all(|account| account.3));
            }
        }
        if restored == "another bank" {
            assert_eq!(stored_connection(&setup.path, other).removed_at, None);
        }
    }
}

#[tokio::test]
async fn remove_of_a_connection_plaid_no_longer_knows_still_marks_it_removed() {
    let setup = setup();
    let connection = add_connection(&setup.path, "item-old", ACCESS_TOKEN);
    let fake = serve(vec![Reply::status(
        400,
        fixture("error_item_not_found.json"),
    )])
    .await;
    let removed = setup.remove(&bank_of(&fake), connection).await.unwrap();
    assert!(removed.removed);
    assert_eq!(
        stored_connection(&setup.path, connection).removed_at,
        Some(now().as_millisecond())
    );
}

#[tokio::test]
async fn remove_when_plaid_fails_changes_nothing() {
    let setup = setup();
    let connection = add_connection(&setup.path, "item-old", ACCESS_TOKEN);
    add_account(&setup.path, connection, "account-checking-1");
    let fake = Fake::unreachable().await;
    let error = setup.remove(&bank_of(&fake), connection).await.unwrap_err();
    assert!(matches!(error, OpError::PlaidUnreachable), "{error}");
    let fake = serve(vec![Reply::status(
        400,
        fixture("error_invalid_api_keys.json"),
    )])
    .await;
    let error = setup.remove(&bank_of(&fake), connection).await.unwrap_err();
    assert_eq!(error.code(), "internal");
    assert!(!format!("{error:?}").contains("sentinel"));
    assert_eq!(stored_connection(&setup.path, connection).removed_at, None);
    assert!(!account_rows(&setup.path)[0].3);
    assert_eq!(batches(&setup.path).len(), 1);
}

#[tokio::test]
async fn remove_needs_a_connection_that_exists_and_the_plaid_keys() {
    let setup = setup();
    let error = setup
        .remove(&Bank::default(), ConnectionId(99))
        .await
        .unwrap_err();
    assert!(matches!(error, OpError::ConnectionNotFound), "{error}");
    let connection = add_connection(&setup.path, "item-old", ACCESS_TOKEN);
    let error = setup
        .remove(&Bank::default(), connection)
        .await
        .unwrap_err();
    assert!(matches!(error, OpError::PlaidKeysMissing), "{error}");
    assert_eq!(batches(&setup.path).len(), 1);
}

/// The accounts of `accounts_get.json` for the connection Plaid names `item`, with a last four digits on the card too, so the owner can name each closed account again.
fn accounts_with_masks(item: &str) -> Reply {
    Reply::ok(
        fixture("accounts_get.json")
            .replace(r#""mask": null"#, r#""mask": "1111""#)
            .replace("item-placeholder-1", item),
    )
}

/// One Plaid transaction of `amount` dollars, as `/transactions/sync` reports it.
fn plaid_transaction(
    id: &str,
    account: &str,
    amount: &str,
    date: &str,
    pending: bool,
) -> serde_json::Value {
    serde_json::json!({
        "account_id": account,
        "amount": amount.parse::<serde_json::Number>().unwrap(),
        "iso_currency_code": "USD",
        "unofficial_currency_code": null,
        "date": date,
        "datetime": null,
        "authorized_date": null,
        "authorized_datetime": null,
        "name": "PURCHASE",
        "merchant_name": null,
        "payment_channel": "in store",
        "pending": pending,
        "pending_transaction_id": null,
        "transaction_id": id,
        "personal_finance_category": null
    })
}

/// One complete page of the purchases both connections report, each under an identifier that starts with `prefix`: two coffees of the same amount on the same day, a paycheck, and a card purchase, all posted.
fn purchases(prefix: &str) -> Reply {
    let id = |n: u8| format!("{prefix}-{n}");
    let page = serde_json::json!({
        "accounts": [],
        "added": [
            plaid_transaction(&id(1), "account-checking-1", "4.50", "2026-12-01", false),
            plaid_transaction(&id(2), "account-checking-1", "4.50", "2026-12-01", false),
            plaid_transaction(&id(3), "account-checking-1", "-1500", "2026-12-02", false),
            plaid_transaction(&id(4), "account-card-1", "30.25", "2026-12-02", false),
        ],
        "modified": [],
        "removed": [],
        "next_cursor": format!("{prefix}-cursor"),
        "has_more": false,
        "transactions_update_status": "HISTORICAL_UPDATE_COMPLETE",
        "request_id": "request-placeholder"
    });
    Reply::ok(page.to_string())
}

impl Setup {
    /// A connect sign-in that finished at Plaid, holding a connection Plaid names `item`.
    async fn answering_for(&self, item: &str) -> SignInId {
        let new = NewSignIn {
            kind: SignInKind::Connect,
            link_token: Secret::new(LINK_TOKEN.to_owned()),
            url: Secret::new(URL.to_owned()),
            expires_at: now(),
            now: now(),
        };
        let (session, _) = self.database.start_sign_in(new).await.unwrap().unwrap();
        let held = HeldConnection {
            access_token: Secret::new(ACCESS_TOKEN.to_owned()),
            provider_item: item.to_owned(),
        };
        assert!(
            self.database
                .sign_in_answered(session.id, held)
                .await
                .unwrap()
                .unwrap()
        );
        session.id
    }

    /// Syncs the one connection that is not removed once, against a stand-in that answers with `page`.
    async fn sync(&self, page: Reply) {
        let fake = serve(vec![page]).await;
        let mut polled = self
            .database
            .read(|reader| reader.connections_to_poll())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(polled.len(), 1);
        let report =
            crate::sync::sync(&self.database, &fake.client(), polled.remove(0), now()).await;
        assert!(!report.failed(), "{}", report.summary());
    }

    /// Every line of the overview of December 2026, and the count of counted transactions and their total in cents.
    async fn counted(&self) -> (impl PartialEq + std::fmt::Debug, usize, i64) {
        let (from, to) = ("2026-12-01".parse().unwrap(), "2026-12-31".parse().unwrap());
        let totals = self
            .database
            .read(move |reader| reader.overview(from, to))
            .await
            .unwrap()
            .unwrap();
        let counted: Vec<i64> = transactions(&self.path)
            .iter()
            .filter(|transaction| transaction.counted)
            .map(|transaction| transaction.amount)
            .collect();
        (totals, counted.len(), counted.iter().sum())
    }
}

#[tokio::test]
async fn a_reopened_account_s_transactions_link_to_the_new_connection_and_leave_every_total_and_the_count_unchanged()
 {
    let setup = setup();
    let first = setup.answering_for("item-placeholder-1").await;
    let fake = serve(vec![accounts_with_masks("item-placeholder-1")]).await;
    let connected = setup
        .answer(
            &bank_of(&fake),
            first,
            vec![
                answer("account-checking-1", None),
                answer("account-card-1", None),
            ],
        )
        .await
        .unwrap();
    setup.sync(purchases("first")).await;
    let synced = setup.counted().await;
    assert_eq!(synced.1, 4, "two coffees of one amount on one day stay two");
    let held = transactions(&setup.path).len();

    let fake = serve(vec![Reply::ok(fixture("item_remove.json"))]).await;
    assert!(
        setup
            .remove(&bank_of(&fake), connected.connection)
            .await
            .unwrap()
            .removed
    );
    let second = setup.answering_for("item-placeholder-2").await;
    let fake = serve(vec![accounts_with_masks("item-placeholder-2")]).await;
    let reconnected = setup
        .answer(
            &bank_of(&fake),
            second,
            vec![
                answer("account-checking-1", Some(connected.accounts[0])),
                answer("account-card-1", Some(connected.accounts[1])),
            ],
        )
        .await
        .unwrap();
    assert_eq!(reconnected.accounts, connected.accounts);
    setup.sync(purchases("second")).await;

    assert_eq!(setup.counted().await, synced);
    assert_eq!(transactions(&setup.path).len(), held);
    let stored = links(&setup.path);
    assert_eq!(
        stored.len(),
        8,
        "each purchase holds a link to each connection"
    );
    assert!(stored.iter().all(|link| !link.removed));
}

/// One complete page of `transactions`, with the bookmark `cursor`.
fn page(cursor: &str, transactions: Vec<serde_json::Value>) -> Reply {
    let page = serde_json::json!({
        "accounts": [],
        "added": transactions,
        "modified": [],
        "removed": [],
        "next_cursor": cursor,
        "has_more": false,
        "transactions_update_status": "HISTORICAL_UPDATE_COMPLETE",
        "request_id": "request-placeholder"
    });
    Reply::ok(page.to_string())
}

impl Setup {
    /// The overview's pending line for December 2026, as (total in cents, count).
    async fn pending_line(&self) -> (crate::money::Cents, u64) {
        let (from, to) = ("2026-12-01".parse().unwrap(), "2026-12-31".parse().unwrap());
        let overview = self
            .database
            .read(move |reader| reader.overview(from, to))
            .await
            .unwrap()
            .unwrap();
        (overview.pending.total, overview.pending.count)
    }
}

#[tokio::test]
async fn a_removed_connection_s_pending_purchase_leaves_the_pending_line_and_a_reconnect_shows_it_once()
 {
    let setup = setup();
    let first = setup.answering_for("item-placeholder-1").await;
    let fake = serve(vec![accounts_with_masks("item-placeholder-1")]).await;
    let connected = setup
        .answer(
            &bank_of(&fake),
            first,
            vec![
                answer("account-checking-1", None),
                answer("account-card-1", None),
            ],
        )
        .await
        .unwrap();
    setup
        .sync(page(
            "first-cursor",
            vec![
                plaid_transaction("first-p", "account-card-1", "9.99", "2026-12-03", true),
                plaid_transaction("first-1", "account-checking-1", "4.50", "2026-12-01", false),
            ],
        ))
        .await;
    let one = (crate::money::Cents::new(999), 1);
    assert_eq!(setup.pending_line().await, one);
    let synced = setup.counted().await;
    let pending = transactions(&setup.path)
        .into_iter()
        .find(|transaction| transaction.state == "pending")
        .unwrap();
    let food = crate::storage::testing::add_spending_category(&setup.path, "Test food");
    let classified = crate::storage::testing::classify(&setup.path, pending.id, food);

    let fake = serve(vec![Reply::ok(fixture("item_remove.json"))]).await;
    assert!(
        setup
            .remove(&bank_of(&fake), connected.connection)
            .await
            .unwrap()
            .removed
    );
    let after_removal = setup.pending_line().await;
    assert_eq!(
        setup.counted().await.1,
        synced.1,
        "its posted purchase stays counted"
    );
    let removal = batches(&setup.path).len();
    let ended: Vec<_> = entries(&setup.path)
        .into_iter()
        .filter(|entry| {
            entry.batch == i64::try_from(removal).unwrap()
                && entry.record.0 == "transaction_link_id"
        })
        .map(|entry| entry.field)
        .collect();

    let second = setup.answering_for("item-placeholder-2").await;
    let fake = serve(vec![accounts_with_masks("item-placeholder-2")]).await;
    setup
        .answer(
            &bank_of(&fake),
            second,
            vec![
                answer("account-checking-1", Some(connected.accounts[0])),
                answer("account-card-1", Some(connected.accounts[1])),
            ],
        )
        .await
        .unwrap();
    setup
        .sync(page(
            "second-cursor",
            vec![
                plaid_transaction("second-p", "account-card-1", "9.99", "2026-12-03", true),
                plaid_transaction(
                    "second-1",
                    "account-checking-1",
                    "4.50",
                    "2026-12-01",
                    false,
                ),
            ],
        ))
        .await;
    assert_eq!(
        (after_removal, setup.pending_line().await),
        ((crate::money::Cents::new(0), 0), one),
        "a removed connection can never post its pending purchase, and after a reconnect the pending line equals what one connection reports"
    );
    assert_eq!(
        ended,
        [Some("removed_at".to_owned())],
        "the removal batch ends the pending link"
    );
    assert_eq!(setup.counted().await, synced);
    let kept = transactions(&setup.path)
        .into_iter()
        .find(|transaction| transaction.id == pending.id)
        .unwrap();
    assert_eq!(
        (kept.category, kept.category_set_by),
        (Some(food), Some(classified)),
        "the removed connection's pending row keeps its category"
    );

    // The new connection's own pending row carries its category to its posted version.
    let reported = transactions(&setup.path)
        .into_iter()
        .find(|transaction| transaction.state == "pending" && transaction.id != pending.id)
        .unwrap();
    let carried = crate::storage::testing::classify(&setup.path, reported.id, food);
    let mut posted = plaid_transaction("second-2", "account-card-1", "9.99", "2026-12-04", false);
    posted["pending_transaction_id"] = serde_json::json!("second-p");
    let posting = serde_json::json!({
        "accounts": [],
        "added": [posted],
        "modified": [],
        "removed": [{"transaction_id": "second-p"}],
        "next_cursor": "second-cursor-2",
        "has_more": false,
        "transactions_update_status": "HISTORICAL_UPDATE_COMPLETE",
        "request_id": "request-placeholder"
    });
    setup.sync(Reply::ok(posting.to_string())).await;
    assert_eq!(setup.pending_line().await, (crate::money::Cents::new(0), 0));
    let posted = transactions(&setup.path).pop().unwrap();
    assert_eq!(posted.replaced_pending, Some(reported.id));
    assert_eq!(
        (posted.category, posted.category_set_by, posted.counted),
        (Some(food), Some(carried), true)
    );
}

impl Setup {
    /// A connected bank that reports a checking account and a card, each stored as a new account.
    async fn connected(&self) -> storage::Connected {
        let session = self.answering().await;
        let fake = serve(vec![accounts_with_masks("item-placeholder-1")]).await;
        self.answer(
            &bank_of(&fake),
            session,
            vec![
                answer("account-checking-1", None),
                answer("account-card-1", None),
            ],
        )
        .await
        .unwrap()
    }

    async fn bank_accounts(&self, connection: ConnectionId) -> Result<BankAccounts, OpError> {
        let request = BankAccountsRequest { connection };
        bank_accounts(&self.database, Caller::Owner, request).await
    }

    /// Corrects the checking account of `connection` from `from` to `to`.
    async fn correct(
        &self,
        connection: ConnectionId,
        from: AccountId,
        to: Option<AccountId>,
    ) -> Result<CorrectedAccount, OpError> {
        let request = checking(connection, from, to);
        correct_account(&self.database, Caller::Owner, request, now()).await
    }
}

fn checking(
    connection: ConnectionId,
    from: AccountId,
    to: Option<AccountId>,
) -> CorrectAccountRequest {
    CorrectAccountRequest {
        connection,
        provider_account: "account-checking-1".to_owned(),
        from,
        to,
    }
}

#[tokio::test]
async fn the_owner_corrects_an_account_in_one_owner_batch_and_a_repeat_changes_nothing() {
    let setup = setup();
    let connected = setup.connected().await;
    let new = connected.accounts[0];
    let old = add_closed_account(&setup.path, "Old checking", "Placeholder Bank", "9999");
    let earlier = earlier_connection(&setup.path, old, "account-old");
    setup
        .database
        .remove_connection(earlier, now())
        .await
        .unwrap()
        .unwrap();
    name_as(&setup.path, earlier, connected.connection);
    let listed = setup.bank_accounts(connected.connection).await.unwrap();
    assert_eq!(listed.accounts.len(), 3);
    let listed = listed
        .accounts
        .iter()
        .find(|bank| bank.provider_account == "account-checking-1")
        .unwrap();
    assert_eq!(listed.connection, connected.connection);
    assert!(!listed.ended);
    assert_eq!(listed.name, "Checking");
    assert_eq!(listed.last_four.as_deref(), Some("0000"));
    assert_eq!(listed.account.id, new);
    let choices: Vec<AccountId> = listed.choices.iter().map(|choice| choice.id).collect();
    assert_eq!(choices, [old], "the bank reports the card already");

    let before = batches(&setup.path).len();
    let corrected = setup
        .correct(connected.connection, new, Some(old))
        .await
        .unwrap();
    assert_eq!(corrected.account, old);
    assert!(corrected.batch.is_some());
    let stored = batches(&setup.path);
    assert_eq!(stored.len(), before + 1);
    assert_eq!(
        stored[before],
        StoredBatch {
            actor: "owner".to_owned(),
            operation: "correct_account".to_owned(),
        }
    );
    let listed = setup.bank_accounts(connected.connection).await.unwrap();
    assert!(listed.accounts.iter().any(|bank| {
        bank.provider_account == "account-checking-1"
            && bank.account.id == old
            && !bank.account.closed
    }));

    let rows = account_rows(&setup.path);
    let repeated = setup
        .correct(connected.connection, new, Some(old))
        .await
        .unwrap();
    assert_eq!(
        repeated,
        CorrectedAccount {
            account: old,
            unsure: Vec::new(),
            batch: None,
        }
    );
    assert_eq!(batches(&setup.path), stored);
    assert_eq!(account_rows(&setup.path), rows);

    let back = setup
        .correct(connected.connection, old, Some(new))
        .await
        .unwrap();
    assert_eq!(back.account, new);
    assert!(back.batch.is_some());
}

/// A bank that Plaid renamed, connected again: the account the owner chose keeps the name the bank had before, which sorts after the new one.
#[tokio::test]
async fn the_removal_question_names_the_bank_as_plaid_named_it_for_this_connection() {
    let setup = setup();
    let connected = setup.connected().await;
    let old = add_closed_account(&setup.path, "Old checking", "Zebra Bank", "9999");
    let earlier = earlier_connection(&setup.path, old, "account-old");
    setup
        .database
        .remove_connection(earlier, now())
        .await
        .unwrap()
        .unwrap();
    name_as(&setup.path, earlier, connected.connection);
    let asked = async || {
        let check = CheckRemovalRequest {
            connection: connected.connection,
        };
        check_remove_connection(&setup.database, Caller::Owner, check)
            .await
            .unwrap()
    };
    let before = asked().await;
    assert_eq!(before.institution.as_deref(), Some("Placeholder Bank"));
    assert_eq!(before.open_accounts, 2);

    setup
        .correct(connected.connection, connected.accounts[0], Some(old))
        .await
        .unwrap();

    assert_eq!(asked().await, before);
}

/// Plaid gave no readable name when the bank was connected, so the question names the bank by its accounts.
#[tokio::test]
async fn a_name_with_nothing_to_read_at_the_connect_does_not_hide_the_name_of_an_account() {
    for given in ["", "  ", "\u{200b}", "\u{3164}", "..."] {
        let setup = setup();
        let session = setup.answering().await;
        let accounts = fixture("accounts_get.json").replace("Placeholder Bank", given);
        let fake = serve(vec![Reply::ok(accounts)]).await;
        let answers = ["account-checking-1", "account-card-1"].map(|account| answer(account, None));
        let connected = setup
            .answer(&bank_of(&fake), session, answers.to_vec())
            .await
            .unwrap();
        rusqlite::Connection::open(&setup.path)
            .unwrap()
            .execute("UPDATE accounts SET institution = 'Zebra Bank'", [])
            .unwrap();
        let check = CheckRemovalRequest {
            connection: connected.connection,
        };
        let asked = check_remove_connection(&setup.database, Caller::Owner, check)
            .await
            .unwrap();
        assert_eq!(
            asked.institution.as_deref(),
            Some("Zebra Bank"),
            "{given:?}"
        );
    }
}

#[tokio::test]
async fn the_answer_of_a_correction_names_another_account_that_reported_the_same_purchase() {
    let setup = setup();
    let connected = setup.connected().await;
    let [new, card] = [connected.accounts[0], connected.accounts[1]];
    let old = add_closed_account(&setup.path, "Old checking", "Placeholder Bank", "9999");
    let earlier = earlier_connection(&setup.path, old, "account-old");
    setup
        .database
        .remove_connection(earlier, now())
        .await
        .unwrap()
        .unwrap();
    name_as(&setup.path, earlier, connected.connection);
    for provider_account in ["account-checking-1", "account-card-1"] {
        let stored = stored_connection(&setup.path, connected.connection);
        let purchase = Transaction {
            transaction_id: "transaction-1".to_owned(),
            account_id: provider_account.to_owned(),
            amount: Cents::new(450),
            date: "2026-12-01".parse().unwrap(),
            authorized_date: None,
            description: BankText::new("COFFEE".to_owned()),
            pending: false,
            pending_transaction_id: None,
        };
        let changes = Changes {
            added: vec![purchase],
            modified: Vec::new(),
            removed: Vec::new(),
            skipped: Skipped::default(),
            refused: Vec::new(),
            cursor: format!("{}+", stored.cursor),
            history: History::Complete,
        };
        let item = "item-placeholder-1".to_owned();
        setup
            .database
            .apply_changes(connected.connection, item, stored.cursor, changes, now())
            .await
            .unwrap()
            .unwrap();
    }

    let corrected = setup
        .correct(connected.connection, new, Some(old))
        .await
        .unwrap();

    let unsure: Vec<AccountId> = corrected.unsure.iter().map(|account| account.id).collect();
    assert_eq!(unsure, [card]);
}

#[tokio::test]
async fn a_refused_correction_carries_its_code_and_no_bank_text_and_changes_nothing() {
    let setup = setup();
    let connected = setup.connected().await;
    let connection = connected.connection;
    let [new, card] = [connected.accounts[0], connected.accounts[1]];
    let old = add_closed_account(&setup.path, "Old checking", "Placeholder Bank", "9999");
    let earlier = earlier_connection(&setup.path, old, "account-old");
    setup
        .database
        .remove_connection(earlier, now())
        .await
        .unwrap()
        .unwrap();
    name_as(&setup.path, earlier, connected.connection);
    let other = add_closed_account(&setup.path, "Checking", "Second Bank", "0000");
    let (stored, rows) = (batches(&setup.path), account_rows(&setup.path));
    for (connection, from, to, code) in [
        (connection, new, other, "account_of_another_bank"),
        (connection, new, card, "account_reported_already"),
        (connection, card, old, "bank_account_changed"),
        (connection, new, AccountId(99), "account_not_found"),
        (ConnectionId(99), new, old, "connection_not_found"),
    ] {
        let error = setup.correct(connection, from, Some(to)).await.unwrap_err();
        assert_eq!(error.code(), code);
        let text = format!("{error} {}", error.hint());
        for bank_text in ["Checking", "Placeholder", "Second", "0000", "9999"] {
            assert!(!text.contains(bank_text), "{text}");
        }
        assert_eq!(batches(&setup.path), stored, "{code}");
        assert_eq!(account_rows(&setup.path), rows, "{code}");
    }
    let error = setup.bank_accounts(ConnectionId(99)).await.unwrap_err();
    assert_eq!(error.code(), "connection_not_found");
}

#[tokio::test]
async fn the_undo_of_a_correction_is_refused_and_names_the_command_that_takes_it_back() {
    let setup = setup();
    let connected = setup.connected().await;
    let old = add_closed_account(&setup.path, "Old checking", "Placeholder Bank", "9999");
    let earlier = earlier_connection(&setup.path, old, "account-old");
    setup
        .database
        .remove_connection(earlier, now())
        .await
        .unwrap()
        .unwrap();
    name_as(&setup.path, earlier, connected.connection);
    let batch = setup
        .correct(connected.connection, connected.accounts[0], Some(old))
        .await
        .unwrap()
        .batch
        .unwrap();
    let (stored, rows) = (batches(&setup.path), account_rows(&setup.path));
    let request = crate::ops::OwnerUndoRequest { batch };
    let error = crate::ops::owner_undo(&setup.database, Caller::Owner, request, now())
        .await
        .unwrap_err();
    assert_eq!(error.code(), "batch_not_undoable");
    assert!(
        error.to_string().contains("bagang bank accounts"),
        "{error}"
    );
    assert_eq!(batches(&setup.path), stored);
    assert_eq!(account_rows(&setup.path), rows);
}

#[tokio::test]
async fn an_agent_may_neither_list_nor_correct_a_bank_s_accounts() {
    let setup = setup();
    let connected = setup.connected().await;
    let connection = connected.connection;
    let old = add_closed_account(&setup.path, "Old checking", "Placeholder Bank", "9999");
    let earlier = earlier_connection(&setup.path, old, "account-old");
    setup
        .database
        .remove_connection(earlier, now())
        .await
        .unwrap()
        .unwrap();
    name_as(&setup.path, earlier, connected.connection);
    let (stored, rows) = (batches(&setup.path), account_rows(&setup.path));
    let request = BankAccountsRequest { connection };
    let listed = bank_accounts(&setup.database, agent(), request).await;
    assert!(matches!(listed, Err(OpError::NotAllowed)), "{listed:?}");
    let request = checking(connection, connected.accounts[0], Some(old));
    let corrected = correct_account(&setup.database, agent(), request, now()).await;
    assert!(
        matches!(corrected, Err(OpError::NotAllowed)),
        "{corrected:?}"
    );
    assert_eq!(batches(&setup.path), stored);
    assert_eq!(account_rows(&setup.path), rows);
}

/// Two connections of two banks that have the name `name`, each with new accounts: the first bank's account is refused for the second bank's.
async fn two_banks_called(name: &str) {
    let setup = setup();
    let mut made = Vec::new();
    for place in ["1", "2"] {
        let item = format!("item-{place}");
        let id = setup.answering_for(&item).await;
        let reported = fixture("accounts_get.json")
            .replace("item-placeholder-1", &item)
            .replace("institution-placeholder-1", &format!("institution-{place}"))
            .replace("Placeholder Bank", name);
        let fake = serve(vec![Reply::ok(reported)]).await;
        let answers = vec![
            answer("account-checking-1", None),
            answer("account-card-1", None),
        ];
        let connected = setup.answer(&bank_of(&fake), id, answers).await.unwrap();
        if place == "1" {
            let fake = serve(vec![Reply::ok(fixture("item_remove.json"))]).await;
            setup
                .remove(&bank_of(&fake), connected.connection)
                .await
                .unwrap();
        }
        made.push(connected);
    }
    let (first, second) = (&made[0], &made[1]);
    let listed = setup.bank_accounts(second.connection).await.unwrap();
    assert_eq!(listed.accounts.len(), 2, "{name:?}");
    for bank in &listed.accounts {
        assert_eq!(bank.connection, second.connection);
        assert!(bank.choices.is_empty(), "{name:?}");
    }
    let refused = setup
        .correct(
            second.connection,
            second.accounts[0],
            Some(first.accounts[0]),
        )
        .await;
    assert_eq!(refused.unwrap_err().code(), "account_of_another_bank");
}

#[tokio::test]
async fn an_account_of_another_bank_is_refused_also_when_both_have_one_name_or_none() {
    two_banks_called("Placeholder Bank").await;
    two_banks_called("").await;
}

#[tokio::test]
async fn the_list_shows_the_name_the_bank_reports_now_for_an_account_it_continued() {
    let setup = setup();
    let first = setup.answering_for("item-placeholder-1").await;
    let fake = serve(vec![accounts_with_masks("item-placeholder-1")]).await;
    let answers = vec![
        answer("account-checking-1", None),
        answer("account-card-1", None),
    ];
    let connected = setup.answer(&bank_of(&fake), first, answers).await.unwrap();
    let fake = serve(vec![Reply::ok(fixture("item_remove.json"))]).await;
    setup
        .remove(&bank_of(&fake), connected.connection)
        .await
        .unwrap();
    let second = setup.answering_for("item-placeholder-2").await;
    let renamed = fixture("accounts_get.json")
        .replace(r#""mask": null"#, r#""mask": "1111""#)
        .replace("item-placeholder-1", "item-placeholder-2")
        .replace(r#""name": "Checking""#, r#""name": "Everyday""#);
    let fake = serve(vec![Reply::ok(renamed)]).await;
    let answers = vec![
        answer("account-checking-1", Some(connected.accounts[0])),
        answer("account-card-1", Some(connected.accounts[1])),
    ];
    let again = setup
        .answer(&bank_of(&fake), second, answers)
        .await
        .unwrap();

    let listed = setup.bank_accounts(again.connection).await.unwrap();
    let shown = |connection: ConnectionId| {
        listed
            .accounts
            .iter()
            .find(|bank| {
                bank.connection == connection && bank.provider_account == "account-checking-1"
            })
            .unwrap()
    };
    assert_eq!(shown(again.connection).name, "Everyday");
    assert_eq!(shown(connected.connection).name, "Checking");
    assert_eq!(shown(again.connection).account.name, "Checking");

    let new = setup
        .correct(again.connection, connected.accounts[0], None)
        .await
        .unwrap()
        .account;
    let listed = setup.bank_accounts(again.connection).await.unwrap();
    let row = listed.accounts.iter().find(|bank| bank.account.id == new);
    assert_eq!(row.unwrap().account.name, "Everyday");
}

impl Setup {
    /// Stores a waiting sign-in of `kind` whose address stops working at `expires_at`.
    async fn waiting(&self, kind: SignInKind, expires_at: jiff::Timestamp) -> SignInId {
        let new = NewSignIn {
            kind,
            link_token: Secret::new(LINK_TOKEN.to_owned()),
            url: Secret::new(URL.to_owned()),
            expires_at,
            now: now(),
        };
        let (open, _) = self.database.start_sign_in(new).await.unwrap().unwrap();
        open.id
    }

    /// The hints of a repair of `connection`, and of a connect when `connect` is set, that an open sign-in refuses.
    async fn refused(&self, connection: ConnectionId, connect: bool) -> Vec<String> {
        let fake = serve(vec![]).await;
        let bank = bank_of(&fake);
        let mut errors = vec![self.repair(&bank, connection).await.unwrap_err()];
        if connect {
            errors.push(self.connect(&bank).await.unwrap_err());
        }
        assert!(fake.requests().is_empty());
        errors
            .iter()
            .map(|error| {
                assert_eq!(error.code(), "sign_in_waiting");
                error.hint().to_string()
            })
            .collect()
    }
}

impl Setup {
    /// Runs the command that starts a sign-in of `kind`, and returns the new sign-in, which waits at its address.
    async fn opens(&self, kind: SignInKind) -> SignInId {
        let fake = serve(vec![created()]).await;
        let bank = bank_of(&fake);
        let started = match kind {
            SignInKind::Connect => self.connect(&bank).await,
            SignInKind::Repair(connection) => self.repair(&bank, connection).await,
        }
        .unwrap();
        assert_eq!(started.state, SignInState::Waiting);
        assert_eq!(fake.requests().len(), 1);
        started.id
    }

    /// What `bagang sync-status --owner` shows of the first account's bank connection.
    async fn connection_status(&self) -> serde_json::Value {
        let status = crate::ops::accounts_and_sync_status(
            &self.database,
            Caller::Owner,
            crate::ops::SyncStatusRequest::default(),
            true,
            now(),
        )
        .await
        .unwrap();
        serde_json::to_value(&status.accounts[0]).unwrap()["connection"].clone()
    }
}

/// Whether `hint` sends the owner to look before it names `command`.
fn looks_before(hint: &str, command: &str) -> bool {
    let look = hint.find("bagang sync-status --owner");
    let command = hint.find(command);
    matches!((look, command), (Some(look), Some(command)) if look < command)
}

/// Whether `hint` sends the owner to look before it names a new connect.
fn looks_before_connecting(hint: &str) -> bool {
    looks_before(hint, "bagang bank connect")
}

#[tokio::test]
async fn a_command_refused_by_a_sign_in_whose_address_works_says_how_to_open_it_again() {
    let setup = setup();
    let connection = add_connection(&setup.path, "item-old", "sentinel-old-token");
    let other = add_connection(&setup.path, "item-other", "sentinel-other-token");
    let later = now() + jiff::SignedDuration::from_mins(1);
    let (connects, repairs) = ("bagang bank connect", "bagang bank repair");
    let repairs_other = format!("run bagang bank repair {} again", other.0);
    for (kind, connect, started_by, never) in [
        (SignInKind::Connect, false, connects, repairs),
        (SignInKind::Repair(other), true, &*repairs_other, connects),
    ] {
        let id = setup.waiting(kind, later).await;
        for hint in setup.refused(connection, connect).await {
            assert!(hint.contains("open the address it shows"), "{hint}");
            assert!(hint.contains(started_by), "{hint}");
            assert!(!hint.contains(never), "{hint}");
            assert!(hint.contains("bagang bank cancel <id>"), "{hint}");
        }
        setup.cancel(id).await.unwrap();
    }
}

#[tokio::test]
async fn removing_the_connection_of_an_open_repair_ends_it_and_a_connect_opens_after_a_look() {
    let setup = setup();
    let connection = add_connection(&setup.path, "item-old", "sentinel-old-token");
    add_account(&setup.path, connection, "account-old");
    let later = now() + jiff::SignedDuration::from_mins(1);
    let id = setup.waiting(SignInKind::Repair(connection), later).await;
    setup
        .database
        .remove_connection(connection, now())
        .await
        .unwrap()
        .unwrap();
    let fake = serve(vec![]).await;
    let bank = bank_of(&fake);
    let view = setup.view(&bank, id).await.unwrap();
    assert_eq!(view.state, SignInState::Cancelled);
    let cancelled = setup.cancel(id).await.unwrap();
    assert_eq!(cancelled.state, SignInState::Cancelled);
    let error = setup.answer(&bank, id, vec![]).await.unwrap_err();
    assert_eq!(error.code(), "sign_in_not_waiting");
    let hint = error.hint().to_string();
    assert!(looks_before_connecting(&hint), "{hint}");
    assert!(!hint.contains("only if it is not there"), "{hint}");
    assert!(setup.connection_status().await["removed_at"].is_string());
    let error = setup.repair(&bank, connection).await.unwrap_err();
    assert_eq!(error.code(), "connection_removed");
    assert!(fake.requests().is_empty());
    setup.opens(SignInKind::Connect).await;
}

#[tokio::test]
async fn a_connect_finished_after_its_address_expired_shows_where_its_hint_says_to_look() {
    let setup = setup();
    let id = setup.answering().await;
    let fake = serve(vec![accounts()]).await;
    setup.answer(&bank_of(&fake), id, vec![]).await.unwrap();
    let shown = setup.connection_status().await;
    for field in ["needs_repair", "error", "consent_warning"] {
        assert!(shown.get(field).is_some(), "{field}: {shown}");
    }
    assert_eq!(shown["removed_at"], serde_json::Value::Null, "{shown}");
    assert!(shown.get("removed_at").is_some(), "{shown}");
}

#[tokio::test]
async fn a_command_refused_by_a_sign_in_whose_address_expired_names_only_the_command_of_its_kind() {
    let setup = setup();
    let connection = add_connection(&setup.path, "item-old", "sentinel-old-token");
    let other = add_connection(&setup.path, "item-other", "sentinel-other-token");
    let (connects, repairs) = ("bagang bank connect", "bagang bank repair");
    let repairs_other = format!("{repairs} {}", other.0);
    let repair_result = format!(
        "the repair of connection {} has not worked while needs_repair is true for it, or while the error or consent_warning you repaired it for is still there after the next read",
        other.0
    );
    for (kind, command, never, results) in [
        (
            SignInKind::Connect,
            connects,
            repairs,
            [
                "a new bank that is connected is listed there, with no time in removed_at",
                "run bagang bank connect again only if the look shows that this sign-in did not work",
            ],
        ),
        (
            SignInKind::Repair(other),
            &*repairs_other,
            connects,
            [
                &*repair_result,
                "again only if the look shows that it did not work",
            ],
        ),
    ] {
        let id = setup.waiting(kind, now()).await;
        let mut hints = setup.refused(connection, true).await;
        hints.extend(setup.refused(other, false).await);
        for hint in hints {
            assert!(hint.contains("its address no longer works"), "{hint}");
            assert!(
                hint.contains("if you finished at the bank, do not cancel it"),
                "{hint}"
            );
            assert!(!hint.contains("ends the sign-in by itself"), "{hint}");
            assert!(!hint.contains("same command"), "{hint}");
            assert!(!hint.contains("open the address"), "{hint}");
            assert!(!hint.contains(never), "{hint}");
            for result in results {
                assert!(hint.contains(result), "{result}: {hint}");
            }
            assert!(looks_before(&hint, command), "{hint}");
            assert!(
                hint.contains(&format!("run {command} again only if")),
                "{hint}"
            );
        }
        setup.cancel(id).await.unwrap();
        let opened = setup.opens(kind).await;
        setup.cancel(opened).await.unwrap();
    }
}

#[tokio::test]
async fn a_command_refused_by_a_sign_in_with_questions_says_to_answer_them_and_offers_no_cancel() {
    let setup = setup();
    let connection = add_connection(&setup.path, "item-old", "sentinel-old-token");
    let id = setup.answering().await;
    let mut hints = setup.refused(connection, false).await;
    let error = setup.cancel(id).await.unwrap_err();
    assert_eq!(error.code(), "sign_in_not_waiting");
    hints.push(error.hint().to_string());
    for hint in hints {
        assert!(hint.contains("run bagang bank connect"), "{hint}");
        assert!(hint.contains("any question"), "{hint}");
        assert!(!hint.contains("are left"), "{hint}");
        assert!(!hint.contains("bagang bank cancel"), "{hint}");
    }
}

#[tokio::test]
async fn a_finished_sign_in_is_never_followed_by_advice_to_connect_again() {
    let setup = setup();
    let id = setup.answering().await;
    let fake = serve(vec![accounts()]).await;
    let bank = bank_of(&fake);
    setup.answer(&bank, id, vec![]).await.unwrap();
    for error in [
        setup.cancel(id).await.unwrap_err(),
        setup.answer(&bank, id, vec![]).await.unwrap_err(),
    ] {
        assert_eq!(error.code(), "sign_in_not_waiting");
        let hint = error.hint();
        assert_eq!(
            hint,
            "this sign-in worked, so nothing is left to answer or cancel: bagang sync-status --owner shows its connection"
        );
    }
}

#[tokio::test]
async fn a_sign_in_that_ended_with_nothing_stored_says_to_look_before_a_new_connect() {
    let setup = setup();
    let fake = serve(vec![]).await;
    let bank = bank_of(&fake);
    let cancelled = setup.waiting(SignInKind::Connect, now()).await;
    setup.cancel(cancelled).await.unwrap();
    let expired = setup.waiting(SignInKind::Connect, now()).await;
    setup
        .database
        .end_sign_in(expired, Ending::Expired, now())
        .await
        .unwrap()
        .unwrap();
    for error in [
        setup.answer(&bank, cancelled, vec![]).await.unwrap_err(),
        setup.cancel(expired).await.unwrap_err(),
    ] {
        assert_eq!(error.code(), "sign_in_not_waiting");
        let hint = error.hint().to_string();
        assert!(looks_before_connecting(&hint), "{hint}");
        assert!(!hint.contains("only if it is not there"), "{hint}");
        assert!(!hint.contains("worked"), "{hint}");
    }
}

impl Setup {
    /// A closed account ending in 0000 of a bank called `name`, whose removed connection has the identifier `institution`, if any.
    fn closed_at(&self, name: &str, institution: Option<&str>) -> AccountId {
        let closed = add_closed_account(&self.path, "Old checking", name, "0000");
        let earlier = earlier_connection(&self.path, closed, "account-old");
        let conn = rusqlite::Connection::open(&self.path).unwrap();
        conn.execute(
            "UPDATE provider_connections SET provider_institution = ?1, removed_at = 1 WHERE id = ?2",
            rusqlite::params![institution, earlier.0],
        )
        .unwrap();
        conn.execute("UPDATE accounts SET closed = 1 WHERE id = ?1", [closed.0])
            .unwrap();
        closed
    }
}

#[tokio::test]
async fn a_connect_offers_no_closed_account_of_another_bank_with_the_same_name() {
    let setup = setup();
    let closed = setup.closed_at("Placeholder Bank", Some("institution-other"));
    let id = setup.answering().await;
    let fake = serve(vec![accounts(), accounts()]).await;
    let bank = bank_of(&fake);
    let view = setup.view(&bank, id).await.unwrap();
    assert!(view.questions.iter().all(|asked| asked.matches.is_empty()));
    let rows = account_rows(&setup.path);
    let answers = vec![answer("account-checking-1", Some(closed))];
    let refused = setup.answer(&bank, id, answers).await;
    assert!(
        matches!(refused, Err(OpError::SignInAnswersInvalid)),
        "{refused:?}"
    );
    assert_eq!(account_rows(&setup.path), rows);
}

/// The sign-in does not hold an identifier that a live connection has, so only Plaid's answer about the accounts tells the bank.
#[tokio::test]
async fn an_identifier_that_a_live_connection_has_still_tells_the_banks_apart() {
    for (closed_at, name, joins) in [
        ("institution-other", "Placeholder Bank", false),
        ("institution-placeholder-1", "Renamed Bank", true),
    ] {
        let setup = setup();
        let closed = setup.closed_at("Placeholder Bank", Some(closed_at));
        let live = add_connection(&setup.path, "item-live", "sentinel-live-token");
        rusqlite::Connection::open(&setup.path)
            .unwrap()
            .execute(
                "UPDATE provider_connections SET provider_institution = 'institution-placeholder-1' WHERE id = ?1",
                [live.0],
            )
            .unwrap();
        let id = setup.answering().await;
        let reported = fixture("accounts_get.json").replace("Placeholder Bank", name);
        let fake = serve(vec![Reply::ok(reported.clone()), Reply::ok(reported)]).await;
        let bank = bank_of(&fake);
        let view = setup.view(&bank, id).await.unwrap();
        let offered: Vec<AccountId> = view
            .questions
            .iter()
            .flat_map(|asked| asked.matches.iter().map(|account| account.id))
            .collect();
        let answers = vec![answer("account-checking-1", Some(closed))];
        let answered = setup.answer(&bank, id, answers).await;
        if joins {
            assert_eq!(offered, [closed]);
            assert_eq!(answered.unwrap().accounts[0], closed);
        } else {
            assert_eq!(offered, []);
            assert!(
                matches!(answered, Err(OpError::SignInAnswersInvalid)),
                "{answered:?}"
            );
        }
    }
}

/// With no name to read and an identifier missing, nothing says that the bank is the same, so its account becomes a second one. The owner can join them once Plaid has identified both.
#[tokio::test]
async fn an_account_of_a_bank_without_a_name_or_identifier_becomes_a_new_one_that_a_correction_joins()
 {
    for (identified, joins) in [(Some("institution-placeholder-1"), true), (None, false)] {
        let setup = setup();
        let closed = setup.closed_at("", identified);
        let id = setup.answering().await;
        let unnamed = fixture("accounts_get.json")
            .replace(r#""institution-placeholder-1""#, "null")
            .replace("Placeholder Bank", "");
        let fake = serve(vec![Reply::ok(unnamed)]).await;
        let settled = settle(&setup.database, &fake.client(), id, now())
            .await
            .unwrap();
        let Settled::Finished(connected) = settled else {
            panic!("the owner is asked: {settled:?}");
        };
        let made = connected.accounts[0];
        assert_ne!(made, closed);
        assert_eq!(account_rows(&setup.path).len(), 3);
        setup
            .database
            .name_institution(
                connected.connection,
                "item-placeholder-1".to_owned(),
                "institution-placeholder-1".to_owned(),
                now(),
            )
            .await
            .unwrap()
            .unwrap();
        let corrected = setup
            .correct(connected.connection, made, Some(closed))
            .await;
        if joins {
            assert_eq!(corrected.unwrap().account, closed);
        } else {
            assert!(
                matches!(corrected, Err(OpError::AccountOfAnotherBank)),
                "{corrected:?}"
            );
        }
    }
}

#[tokio::test]
async fn answers_to_a_waiting_sign_in_say_it_has_no_questions_to_answer() {
    let setup = setup();
    let id = setup.waiting(SignInKind::Connect, now()).await;
    let fake = serve(vec![]).await;
    let error = setup.answer(&bank_of(&fake), id, vec![]).await.unwrap_err();
    assert_eq!(error.code(), "sign_in_not_waiting");
    let hint = error.hint();
    assert!(hint.contains("has no questions to answer now"), "{hint}");
    assert!(
        hint.contains("run the command that started it again"),
        "{hint}"
    );
}

#[tokio::test]
async fn an_unknown_sign_in_says_to_look_before_a_new_connect() {
    let error = setup().cancel(SignInId(404)).await.unwrap_err();
    assert_eq!(error.code(), "sign_in_not_found");
    let hint = error.hint().to_string();
    assert!(looks_before_connecting(&hint), "{hint}");
}

/// Waits until `late` is asked, does `meanwhile`, and lets `late` reply.
async fn before_reply<T>(
    late: &Fake,
    gate: &tokio::sync::Notify,
    meanwhile: impl Future<Output = T>,
) -> T {
    while late.received() == 0 {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let done = meanwhile.await;
    gate.notify_one();
    done
}

/// The accounts, and the number of journaled batches.
fn stored(setup: &Setup) -> (Vec<storage::testing::AccountRow>, usize) {
    (account_rows(&setup.path), batches(&setup.path).len())
}

/// Whatever Plaid replies, a look or an answer that waits for it while the sign-in ends says how it ended, at once or at the next look. A cancel is not among the endings, as it ends only a sign-in that is still waiting.
#[tokio::test]
async fn a_look_or_an_answer_overtaken_by_the_end_of_the_sign_in_says_how_it_ended() {
    for ending in ["finished", "refused", "expired"] {
        for (status, body) in [
            (200, fixture("accounts_get.json")),
            (400, fixture("error_item_not_found.json")),
            (500, "{}".to_owned()),
        ] {
            for answers in [false, true] {
                let case = format!("{ending}, Plaid says {status}, an answer: {answers}");
                let setup = setup();
                let id = setup.answering().await;
                let live = (ending == "refused").then(|| setup.connected_already());
                let gate = Arc::new(tokio::sync::Notify::new());
                let late = serve(vec![Reply::status(status, body.clone()).once(&gate)]).await;
                let bank = bank_of(&late);
                let first = serve(vec![accounts()]).await;
                let ends = before_reply(&late, &gate, async {
                    if ending == "expired" {
                        let ended = setup.database.end_sign_in(id, Ending::Expired, now());
                        ended.await.unwrap().unwrap();
                    } else {
                        settle(&setup.database, &first.client(), id, now())
                            .await
                            .unwrap();
                    }
                    stored(&setup)
                });
                let state = if ending == "finished" {
                    SignInState::Finished
                } else {
                    SignInState::Expired
                };

                let (shown, before) = if answers {
                    let (answered, before) = tokio::join!(setup.answer(&bank, id, vec![]), ends);
                    assert!(
                        matches!(answered, Err(OpError::SignInNotWaiting { state: said, .. }) if said == state),
                        "{case}: {answered:?}"
                    );
                    (setup.view(&bank, id).await, before)
                } else {
                    let (looked, before) = tokio::join!(setup.view(&bank, id), ends);
                    if status == 200 {
                        assert_eq!(looked.unwrap().state, SignInState::Answering, "{case}");
                        (setup.view(&bank, id).await, before)
                    } else {
                        (looked, before)
                    }
                };
                match live {
                    Some(live) => assert!(
                        matches!(shown, Err(OpError::BankAlreadyConnected { connection }) if connection == live),
                        "{case}: {shown:?}"
                    ),
                    None => {
                        let shown = shown.unwrap();
                        assert_eq!(shown.state, state, "{case}");
                        let connected = ending == "finished";
                        assert_eq!(shown.connection.is_some(), connected, "{case}");
                    }
                }
                assert_eq!(stored(&setup), before, "{case}: nothing changes");
                let ended = [(state.as_str().to_owned(), false)];
                assert_eq!(sign_ins(&setup.path), ended, "{case}");
            }
        }
    }
}

impl Setup {
    /// A live connection of the bank that the open sign-in holds a connection of.
    fn connected_already(&self) -> ConnectionId {
        let live = add_connection(&self.path, "item-live", "sentinel-live-token");
        rusqlite::Connection::open(&self.path)
            .unwrap()
            .execute_batch(
                "UPDATE provider_connections SET provider_institution = 'institution-placeholder-1';
                 UPDATE sign_in_sessions SET provider_institution = 'institution-placeholder-1';",
            )
            .unwrap();
        live
    }
}

/// Both answers name the same closed account, and the first one reopens it, so the second one fits no question any more.
#[tokio::test]
async fn an_answer_overtaken_by_another_answer_says_the_sign_in_is_finished() {
    let setup = setup();
    let closed = setup.closed_at("Placeholder Bank", Some("institution-placeholder-1"));
    let answers = vec![answer("account-checking-1", Some(closed))];
    let id = setup.answering().await;
    let gate = Arc::new(tokio::sync::Notify::new());
    let late = serve(vec![accounts().once(&gate)]).await;
    let late_bank = bank_of(&late);
    let first = serve(vec![accounts()]).await;
    let overtaking = before_reply(&late, &gate, async {
        let answered = setup.answer(&bank_of(&first), id, answers.clone()).await;
        assert_eq!(answered.unwrap().accounts[0], closed);
        stored(&setup)
    });
    let (answered, before) =
        tokio::join!(setup.answer(&late_bank, id, answers.clone()), overtaking);
    assert!(
        matches!(
            answered,
            Err(OpError::SignInNotWaiting {
                state: SignInState::Finished,
                ..
            })
        ),
        "{answered:?}"
    );
    assert_eq!(stored(&setup), before, "nothing changes");
}
