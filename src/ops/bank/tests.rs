use super::{
    AddAccountsRequest, AnswerSignInRequest, ConnectBankRequest, NewAccountsRequest,
    RemoveConnectionRequest, RepairConnectionRequest, SignInAnswer, SignInRequest, account_name,
    add_accounts, answer_sign_in, cancel_sign_in, connect_bank, new_accounts, remove_connection,
    repair_connection, sign_in,
};
use crate::ops::{Caller, OpError};
use crate::plaid::Bank;
use crate::plaid::tests::{Fake, Reply, fixture, serve};
use crate::secret::Secret;
use crate::sign_in::SignIns;
use crate::storage::testing::{
    StoredBatch, account_rows, add_account, add_closed_account, add_connection, batches,
    connection as stored_connection, entries, links, sign_ins, stored_token, transactions,
};
use crate::storage::{
    self, AccountId, ConnectionId, DATABASE_FILE, Database, HeldConnection, NewSignIn, Opened,
    SignInId, SignInKind, SignInState,
};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

/// The link token and the access token of these tests: every scan for a secret looks for `sentinel`.
const LINK_TOKEN: &str = "sentinel-link-token";
const ACCESS_TOKEN: &str = "sentinel-access-token";
/// The address of the session the stand-in creates; it is shown to the owner, so it is no sentinel.
const URL: &str = "https://hosted.plaid.example/link/placeholder-1";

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
        matches!(error, OpError::SignInWaiting { id } if id == repair.id),
        "{error}"
    );
    assert!(fake.requests().is_empty());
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
    assert!(serde_json::from_str::<RemoveConnectionRequest>(request).is_ok());
    for request in [r#"{}"#, r#"{"connection": 1, "x": 1}"#] {
        assert!(serde_json::from_str::<RepairConnectionRequest>(request).is_err());
        assert!(serde_json::from_str::<RemoveConnectionRequest>(request).is_err());
    }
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

    async fn remove(
        &self,
        bank: &Bank,
        connection: ConnectionId,
    ) -> Result<super::RemovedConnection, OpError> {
        remove_connection(
            &self.database,
            Caller::Owner,
            RemoveConnectionRequest { connection },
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
        matches!(error, OpError::SignInWaiting { id } if id == open.id),
        "{error}"
    );
    setup.cancel(open.id).await.unwrap();
    let id = setup.answering().await;
    let error = setup.repair(&bank_of(&fake), connection).await.unwrap_err();
    assert!(
        matches!(error, OpError::SignInWaiting { id: open } if open == id),
        "{error}"
    );
    assert!(fake.requests().is_empty());
    setup.sign_ins.stop().await;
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

/// The accounts of `accounts_get.json` with a savings account added, all three with last four digits: the card and the savings account end in 1111.
fn three_accounts() -> Reply {
    let mut reported: serde_json::Value =
        serde_json::from_str(&fixture("accounts_get.json")).unwrap();
    let accounts = reported["accounts"].as_array_mut().unwrap();
    accounts[1]["mask"] = serde_json::json!("1111");
    let mut savings = accounts[0].clone();
    savings["account_id"] = serde_json::json!("account-savings-1");
    savings["name"] = serde_json::json!("Savings");
    savings["mask"] = serde_json::json!("1111");
    accounts.push(savings);
    Reply::ok(reported.to_string())
}

/// A connection Plaid names `item-placeholder-1` that holds only the checking account, as connect left it before the bank reported the card and the savings account.
fn checking_only(path: &std::path::Path) -> ConnectionId {
    let connection = add_connection(path, "item-placeholder-1", ACCESS_TOKEN);
    add_account(path, connection, "account-checking-1");
    connection
}

/// A coffee on the checking account, a purchase on the card, and a deposit to the savings account, all posted.
fn three_purchases() -> Vec<serde_json::Value> {
    vec![
        plaid_transaction(
            "checking-1",
            "account-checking-1",
            "4.50",
            "2026-12-01",
            false,
        ),
        plaid_transaction("card-1", "account-card-1", "30.25", "2026-12-02", false),
        plaid_transaction("savings-1", "account-savings-1", "-9", "2026-12-03", false),
    ]
}

impl Setup {
    async fn new_accounts(
        &self,
        bank: &Bank,
        connection: ConnectionId,
    ) -> Result<super::NewAccounts, OpError> {
        new_accounts(
            &self.database,
            Caller::Owner,
            NewAccountsRequest { connection },
            bank,
        )
        .await
    }

    async fn add(
        &self,
        bank: &Bank,
        connection: ConnectionId,
        add: Vec<SignInAnswer>,
    ) -> Result<super::AddedAccounts, OpError> {
        add_accounts(
            &self.database,
            Caller::Owner,
            AddAccountsRequest { connection, add },
            bank,
            now(),
        )
        .await
    }

    /// Each refusal's identifier and resolution, in the order stored.
    fn refusals(&self) -> Vec<(Option<String>, String, Option<String>)> {
        crate::storage::testing::refusals(&self.path)
            .into_iter()
            .map(|refusal| (refusal.identifier, refusal.reason, refusal.resolution))
            .collect()
    }
}

#[tokio::test]
async fn new_accounts_lists_each_account_plaid_reports_that_the_connection_does_not_hold() {
    let setup = setup();
    let connection = checking_only(&setup.path);
    let closed = add_closed_account(&setup.path, "Old Card", "Placeholder Bank", "1111");
    let before = batches(&setup.path);
    let fake = serve(vec![three_accounts()]).await;
    let listed = setup
        .new_accounts(&bank_of(&fake), connection)
        .await
        .unwrap();
    assert_eq!(listed.connection, connection);
    type Shown<'a> = (
        &'a str,
        &'a str,
        Option<&'a str>,
        Option<&'a str>,
        Vec<AccountId>,
    );
    let shown: Vec<Shown<'_>> = listed
        .accounts
        .iter()
        .map(|question| {
            (
                question.provider_account.as_str(),
                question.name.as_str(),
                question.institution.as_deref(),
                question.last_four.as_deref(),
                question.matches.iter().map(|account| account.id).collect(),
            )
        })
        .collect();
    assert_eq!(
        shown,
        [
            (
                "account-card-1",
                "Credit Card",
                Some("Placeholder Bank"),
                Some("1111"),
                vec![closed]
            ),
            (
                "account-savings-1",
                "Savings",
                Some("Placeholder Bank"),
                Some("1111"),
                vec![closed]
            ),
        ]
    );
    let requests = fake.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].path, "/accounts/get");
    assert_eq!(requests[0].body["access_token"], ACCESS_TOKEN);
    assert_eq!(batches(&setup.path), before, "listing changes nothing");
    let printed = serde_json::to_string(&listed).unwrap();
    assert!(!printed.contains("sentinel"), "{printed}");
}

#[tokio::test]
async fn adding_an_account_counts_each_of_its_refused_transactions_once_and_each_held_one_once() {
    let setup = setup();
    let connection = checking_only(&setup.path);
    setup.sync(page("cursor-1", three_purchases())).await;
    assert_eq!(
        setup.counted().await.1,
        1,
        "only the checking coffee counts"
    );
    assert_eq!(
        stored_connection(&setup.path, connection).cursor,
        "cursor-1"
    );
    let before = batches(&setup.path).len();

    let fake = serve(vec![three_accounts()]).await;
    let added = setup
        .add(
            &bank_of(&fake),
            connection,
            vec![answer("account-card-1", None)],
        )
        .await
        .unwrap();
    assert_eq!(added.accounts.len(), 1);
    let stored = batches(&setup.path);
    assert_eq!(stored.len(), before + 1, "one batch");
    assert_eq!(
        stored[before],
        StoredBatch {
            actor: "owner".to_owned(),
            operation: "add_accounts".to_owned(),
        }
    );
    let rows = account_rows(&setup.path);
    assert_eq!(
        rows.last().unwrap(),
        &(
            "Credit Card".to_owned(),
            Some("Placeholder Bank".to_owned()),
            Some("1111".to_owned()),
            false,
            Some(connection.0),
            Some("account-card-1".to_owned()),
        )
    );
    assert_eq!(
        rows.len(),
        2,
        "the savings account the owner did not name is not added"
    );
    assert_eq!(
        stored_connection(&setup.path, connection).cursor,
        "",
        "the add empties the bookmark, so the next sync reads the whole history"
    );
    assert!(setup.journal_text().contains("account-card-1"));
    assert!(!setup.journal_text().contains("sentinel"));

    // The whole history again, as Plaid sends it for a fetch with no bookmark.
    let fake = serve(vec![page("cursor-2", three_purchases())]).await;
    let mut polled = setup
        .database
        .read(|reader| reader.connections_to_poll())
        .await
        .unwrap()
        .unwrap();
    let report = crate::sync::sync(&setup.database, &fake.client(), polled.remove(0), now()).await;
    assert!(!report.failed(), "{}", report.summary());
    assert!(fake.requests()[0].body.get("cursor").is_none());

    let (_, count, total) = setup.counted().await;
    assert_eq!((count, total), (2, 450 + 3025), "each counted once");
    assert_eq!(transactions(&setup.path).len(), 2);
    let refusals = setup.refusals();
    let open: Vec<_> = refusals
        .iter()
        .filter(|refusal| refusal.2.is_none())
        .collect();
    assert_eq!(
        open,
        [&(
            Some("savings-1".to_owned()),
            "unknown_account".to_owned(),
            None
        )],
        "only the savings account, not added, stays refused, once"
    );
    assert!(refusals.contains(&(
        Some("card-1".to_owned()),
        "unknown_account".to_owned(),
        Some("readable".to_owned())
    )));
    assert_eq!(
        stored_connection(&setup.path, connection).cursor,
        "cursor-2"
    );

    // The same page once more changes no count.
    setup.sync(page("cursor-3", three_purchases())).await;
    let (_, count, total) = setup.counted().await;
    assert_eq!((count, total), (2, 3475));
}

#[tokio::test]
async fn adding_an_account_can_reopen_one_of_its_closed_matches() {
    let setup = setup();
    let connection = checking_only(&setup.path);
    let closed = add_closed_account(&setup.path, "Old Card", "Placeholder Bank", "1111");
    let fake = serve(vec![three_accounts(), three_accounts()]).await;
    let added = setup
        .add(
            &bank_of(&fake),
            connection,
            vec![answer("account-card-1", Some(closed))],
        )
        .await
        .unwrap();
    assert_eq!(added.accounts, [closed]);
    let rows = account_rows(&setup.path);
    assert_eq!(rows.len(), 2);
    let reopened = &rows[1];
    assert!(!reopened.3, "reopened");
    assert_eq!(reopened.4, Some(connection.0));
    assert_eq!(reopened.5.as_deref(), Some("account-card-1"));
    let before = batches(&setup.path).len();
    let again = setup
        .add(
            &bank_of(&fake),
            connection,
            vec![answer("account-card-1", Some(closed))],
        )
        .await
        .unwrap();
    assert!(
        again.accounts.is_empty(),
        "the same answer again adds nothing"
    );
    assert_eq!(batches(&setup.path).len(), before);
}

#[tokio::test]
async fn adding_the_same_accounts_again_writes_no_batch() {
    let setup = setup();
    let connection = checking_only(&setup.path);
    let fake = serve(vec![three_accounts(), three_accounts(), three_accounts()]).await;
    let bank = bank_of(&fake);
    setup
        .add(&bank, connection, vec![answer("account-card-1", None)])
        .await
        .unwrap();
    setup.sync(page("cursor-1", three_purchases())).await;
    let before = (batches(&setup.path).len(), account_rows(&setup.path));
    for add in [
        vec![answer("account-card-1", None)],
        vec![answer("account-checking-1", None)],
        vec![],
    ] {
        let again = setup.add(&bank, connection, add).await.unwrap();
        assert!(again.accounts.is_empty());
    }
    assert_eq!(
        (batches(&setup.path).len(), account_rows(&setup.path)),
        before
    );
    assert_eq!(
        stored_connection(&setup.path, connection).cursor,
        "cursor-1",
        "an add that adds nothing keeps the bookmark"
    );
}

#[tokio::test]
async fn a_sync_fetched_from_the_old_bookmark_while_an_account_was_added_saves_nothing() {
    let setup = setup();
    let connection = checking_only(&setup.path);
    setup.sync(page("cursor-1", three_purchases())).await;
    let mut polled = setup
        .database
        .read(|reader| reader.connections_to_poll())
        .await
        .unwrap()
        .unwrap();
    let fake = serve(vec![three_accounts()]).await;
    setup
        .add(
            &bank_of(&fake),
            connection,
            vec![answer("account-card-1", None)],
        )
        .await
        .unwrap();
    let held = (transactions(&setup.path).len(), setup.refusals());
    let stale = serve(vec![page(
        "cursor-stale",
        vec![plaid_transaction(
            "card-2",
            "account-card-1",
            "12",
            "2026-12-04",
            false,
        )],
    )])
    .await;
    crate::sync::sync(&setup.database, &stale.client(), polled.remove(0), now()).await;
    assert_eq!(stale.requests()[0].body["cursor"], "cursor-1");
    assert_eq!(stored_connection(&setup.path, connection).cursor, "");
    assert_eq!((transactions(&setup.path).len(), setup.refusals()), held);
}

#[tokio::test]
async fn adding_accounts_refuses_answers_that_do_not_fit_and_saves_nothing() {
    let setup = setup();
    let connection = checking_only(&setup.path);
    let closed = add_closed_account(&setup.path, "Old Card", "Placeholder Bank", "1111");
    let other = add_closed_account(&setup.path, "Other Card", "Placeholder Bank", "2222");
    let fake = serve((0..5).map(|_| three_accounts()).collect()).await;
    let bank = bank_of(&fake);
    let before = (batches(&setup.path).len(), account_rows(&setup.path));
    for add in [
        vec![answer("account-unknown-1", None)],
        vec![
            answer("account-card-1", None),
            answer("account-card-1", None),
        ],
        vec![answer("account-card-1", Some(other))],
        vec![
            answer("account-card-1", Some(closed)),
            answer("account-savings-1", Some(closed)),
        ],
        vec![answer("account-checking-1", Some(closed))],
    ] {
        let error = setup.add(&bank, connection, add.clone()).await.unwrap_err();
        assert!(
            matches!(error, OpError::NewAccountsInvalid),
            "{add:?}: {error}"
        );
        assert_eq!(error.code(), "new_accounts_invalid");
    }
    assert_eq!(
        (batches(&setup.path).len(), account_rows(&setup.path)),
        before
    );
}

#[tokio::test]
async fn new_accounts_and_adding_them_refuse_a_removed_or_unknown_connection_with_no_call_to_plaid()
{
    let setup = setup();
    checking_only(&setup.path);
    let removed = ConnectionId(1);
    crate::storage::testing::remove_connection(&setup.path, "item-placeholder-1");
    let fake = serve(vec![]).await;
    let bank = bank_of(&fake);
    let before = batches(&setup.path).len();
    for (connection, code) in [
        (removed, "connection_removed"),
        (ConnectionId(99), "connection_not_found"),
    ] {
        let error = setup.new_accounts(&bank, connection).await.unwrap_err();
        assert_eq!(error.code(), code);
        let error = setup
            .add(&bank, connection, vec![answer("account-card-1", None)])
            .await
            .unwrap_err();
        assert_eq!(error.code(), code);
    }
    assert!(fake.requests().is_empty());
    assert_eq!(batches(&setup.path).len(), before);
}

#[tokio::test]
async fn agents_may_not_list_or_add_new_accounts() {
    let setup = setup();
    let connection = checking_only(&setup.path);
    let fake = serve(vec![]).await;
    let bank = bank_of(&fake);
    let listed = new_accounts(
        &setup.database,
        agent(),
        NewAccountsRequest { connection },
        &bank,
    )
    .await
    .map(drop);
    let added = add_accounts(
        &setup.database,
        agent(),
        AddAccountsRequest {
            connection,
            add: vec![answer("account-card-1", None)],
        },
        &bank,
        now(),
    )
    .await
    .map(drop);
    for error in [listed, added] {
        assert!(matches!(error, Err(OpError::NotAllowed)), "{error:?}");
    }
    assert!(fake.requests().is_empty());
}

#[test]
fn the_new_accounts_requests_refuse_unknown_fields() {
    assert!(serde_json::from_str::<NewAccountsRequest>(r#"{"connection": 1}"#).is_ok());
    assert!(serde_json::from_str::<NewAccountsRequest>(r#"{"connection": 1, "x": 1}"#).is_err());
    let request: AddAccountsRequest = serde_json::from_str(
        r#"{"connection": 1, "add": [{"provider_account": "a"}, {"provider_account": "b", "same_as": 3}]}"#,
    )
    .unwrap();
    assert_eq!(
        request.add,
        [answer("a", None), answer("b", Some(AccountId(3)))]
    );
    for body in [
        r#"{"connection": 1}"#,
        r#"{"connection": 1, "add": [], "x": 1}"#,
        r#"{"connection": 1, "add": [{"provider_account": "a", "x": 1}]}"#,
    ] {
        assert!(
            serde_json::from_str::<AddAccountsRequest>(body).is_err(),
            "{body}"
        );
    }
}

#[tokio::test]
async fn new_accounts_and_adding_them_need_the_plaid_keys_and_save_nothing() {
    let setup = setup();
    let connection = checking_only(&setup.path);
    let before = batches(&setup.path);
    let bank = Bank::default();
    let error = setup.new_accounts(&bank, connection).await.unwrap_err();
    assert_eq!(error.code(), "plaid_keys_missing");
    let error = setup
        .add(&bank, connection, vec![answer("account-card-1", None)])
        .await
        .unwrap_err();
    assert_eq!(error.code(), "plaid_keys_missing");
    assert_eq!(batches(&setup.path), before);
}

#[tokio::test]
async fn new_accounts_and_adding_them_refuse_what_plaid_answers_wrongly_and_save_nothing() {
    let mut other: serde_json::Value = serde_json::from_str(&fixture("accounts_get.json")).unwrap();
    other["item"]["item_id"] = "item-other".into();
    let cases = [
        (
            400,
            fixture("error_item_not_found.json"),
            "connection_removed",
        ),
        (200, other.to_string(), "internal"),
        (503, fixture("error_rate_limit.json"), "plaid_unreachable"),
    ];
    for (status, body, code) in cases {
        let setup = setup();
        let connection = checking_only(&setup.path);
        let before = (batches(&setup.path), account_rows(&setup.path));
        let fake = serve(vec![
            Reply::status(status, body.clone()),
            Reply::status(status, body),
        ])
        .await;
        let bank = bank_of(&fake);
        let error = setup.new_accounts(&bank, connection).await.unwrap_err();
        assert_eq!(error.code(), code);
        let error = setup
            .add(&bank, connection, vec![answer("account-card-1", None)])
            .await
            .unwrap_err();
        assert_eq!(error.code(), code);
        let paths: Vec<_> = fake.requests().into_iter().map(|r| r.path).collect();
        assert_eq!(paths, ["/accounts/get", "/accounts/get"], "{code}");
        assert_eq!(
            (batches(&setup.path), account_rows(&setup.path)),
            before,
            "{code}"
        );
    }
}

#[tokio::test]
async fn adding_a_held_account_named_as_the_same_held_account_adds_nothing() {
    let setup = setup();
    let connection = add_connection(&setup.path, "item-placeholder-1", ACCESS_TOKEN);
    let checking = add_account(&setup.path, connection, "account-checking-1");
    let before = (batches(&setup.path), account_rows(&setup.path));
    let fake = serve(vec![three_accounts()]).await;
    let added = setup
        .add(
            &bank_of(&fake),
            connection,
            vec![answer("account-checking-1", Some(checking))],
        )
        .await
        .unwrap();
    assert!(added.accounts.is_empty());
    assert_eq!((batches(&setup.path), account_rows(&setup.path)), before);
}

#[tokio::test]
async fn an_empty_add_calls_no_plaid_and_a_repeat_calls_only_accounts_get() {
    let setup = setup();
    let connection = checking_only(&setup.path);
    let before = batches(&setup.path);
    let fake = serve(vec![]).await;
    let added = setup
        .add(&bank_of(&fake), connection, vec![])
        .await
        .unwrap();
    assert!(added.accounts.is_empty());
    assert!(fake.requests().is_empty());
    let fake = serve(vec![three_accounts()]).await;
    let added = setup
        .add(
            &bank_of(&fake),
            connection,
            vec![answer("account-checking-1", None)],
        )
        .await
        .unwrap();
    assert!(added.accounts.is_empty());
    let paths: Vec<_> = fake.requests().into_iter().map(|r| r.path).collect();
    assert_eq!(paths, ["/accounts/get"]);
    assert_eq!(batches(&setup.path), before);
}
