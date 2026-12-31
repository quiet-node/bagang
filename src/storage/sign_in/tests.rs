use super::{
    Connected, Ending, HeldConnection, NewAccount, NewSignIn, RepairEnd, SignIn, SignInId,
    SignInKind, SignInState,
};
use crate::plaid::Environment;
use crate::secret::Secret;
use crate::storage::testing::{
    StoredBatch, add_connection, batches, entries, journal_feed, last_listed, repair_times,
    stored_token,
};
use crate::storage::{
    AccountId, ConnectionId, DATABASE_FILE, Database, Opened, StorageError, open,
};
use jiff::Timestamp;
use rusqlite::Connection;
use std::path::PathBuf;

/// A journaled field change: the record, the field, and the old and new values.
type FieldChange = (i64, Option<String>, Option<String>, Option<String>);

const ACCESS_TOKEN: &str = "sentinel-access-token";
const LINK_TOKEN: &str = "sentinel-link-token";
const URL: &str = "https://hosted.plaid.example/link/sentinel-url";

struct Setup {
    _dir: tempfile::TempDir,
    path: PathBuf,
    database: Database,
}

fn setup() -> Setup {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(DATABASE_FILE);
    let Opened::Ready(database) = open(&path).unwrap() else {
        panic!("a new database is never newer");
    };
    Setup {
        _dir: dir,
        path,
        database,
    }
}

fn at(minute: i64) -> Timestamp {
    Timestamp::from_millisecond(1_765_000_000_000 + minute * 60_000).unwrap()
}

fn new_connect() -> NewSignIn {
    NewSignIn {
        kind: SignInKind::Connect,
        link_token: Secret::new(LINK_TOKEN.to_owned()),
        url: Secret::new(URL.to_owned()),
        expires_at: at(30),
        now: at(0),
    }
}

fn held() -> HeldConnection {
    HeldConnection {
        access_token: Secret::new(ACCESS_TOKEN.to_owned()),
        provider_item: "item-new".to_owned(),
    }
}

impl Setup {
    fn start(&self) -> (SignIn, bool) {
        self.database
            .start_sign_in(new_connect())
            .blocking_recv()
            .unwrap()
            .unwrap()
    }

    /// A connect session that finished at Plaid and waits for the owner's answers.
    fn answering(&self) -> SignInId {
        let (session, _) = self.start();
        assert!(self.answered(session.id));
        session.id
    }

    fn answered(&self, id: SignInId) -> bool {
        self.database
            .sign_in_answered(id, held())
            .blocking_recv()
            .unwrap()
            .unwrap()
    }

    fn end(&self, id: SignInId, ending: Ending) -> Option<SignInState> {
        self.database
            .end_sign_in(id, ending, at(5))
            .blocking_recv()
            .unwrap()
            .unwrap()
    }

    fn finish(&self, id: SignInId, accounts: Vec<NewAccount>) -> Result<Connected, StorageError> {
        self.database
            .finish_connect(id, Environment::Sandbox, accounts, at(6))
            .blocking_recv()
            .unwrap()
    }

    fn read(&self, id: SignInId) -> Option<SignIn> {
        self.database
            .read(move |reader| reader.sign_in(id))
            .blocking_recv()
            .unwrap()
            .unwrap()
    }

    fn raw(&self) -> Connection {
        Connection::open(&self.path).unwrap()
    }

    /// The access token and Plaid identifier the session row holds.
    fn held_columns(&self, id: SignInId) -> (Option<String>, Option<String>) {
        self.raw()
            .query_row(
                "SELECT access_token, provider_item FROM sign_in_sessions WHERE id = ?1",
                [id.0],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap()
    }

    /// Adds a closed account of `institution` ending in `last_four`, joined to `connection` when given.
    fn closed_account(
        &self,
        institution: &str,
        last_four: &str,
        connection: Option<(ConnectionId, &str)>,
    ) -> AccountId {
        let conn = self.raw();
        conn.execute(
            "INSERT INTO accounts (name, institution, last_four, closed, provider_connection_id, provider_account)
             VALUES ('Old checking', ?1, ?2, 1, ?3, ?4)",
            rusqlite::params![
                institution,
                last_four,
                connection.map(|(id, _)| id.0),
                connection.map(|(_, account)| account)
            ],
        )
        .unwrap();
        AccountId(conn.last_insert_rowid())
    }

    fn account_row(&self, id: AccountId) -> (String, bool, Option<i64>, Option<String>) {
        self.raw()
            .query_row(
                "SELECT name, closed, provider_connection_id, provider_account FROM accounts WHERE id = ?1",
                [id.0],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .unwrap()
    }
}

fn plaid_account(
    provider_account: &str,
    last_four: Option<&str>,
    reopen: Option<AccountId>,
) -> NewAccount {
    NewAccount {
        provider_account: provider_account.to_owned(),
        name: "Checking".to_owned(),
        institution: Some("Placeholder Bank".to_owned()),
        last_four: last_four.map(str::to_owned),
        reopen,
    }
}

#[test]
fn a_started_sign_in_waits_and_holds_its_address_until_it_expires() {
    let setup = setup();
    let (session, new) = setup.start();
    assert!(new);
    assert_eq!(session.kind, SignInKind::Connect);
    assert_eq!(session.state, SignInState::Waiting);
    assert_eq!(session.link_token.expose(), LINK_TOKEN);
    assert_eq!(session.url.expose(), URL);
    assert_eq!(session.expires_at, at(30));
    assert_eq!(session.connection, None);
    assert_eq!(setup.read(session.id), Some(session));
    assert!(batches(&setup.path).is_empty(), "a sign-in writes no batch");
}

#[test]
fn only_one_sign_in_is_open_and_a_second_start_returns_it() {
    let setup = setup();
    let (first, _) = setup.start();
    let (again, new) = setup.start();
    assert!(!new);
    assert_eq!(again, first);
    setup.answered(first.id);
    let (again, new) = setup.start();
    assert!(!new);
    assert_eq!(again.id, first.id);
    assert_eq!(again.state, SignInState::Answering);
    let open = setup
        .database
        .read(|reader| reader.open_sign_in())
        .blocking_recv()
        .unwrap()
        .unwrap();
    assert_eq!(open.map(|open| open.id), Some(first.id));
    let count: i64 = setup
        .raw()
        .query_row("SELECT count(*) FROM sign_in_sessions", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(count, 1);
}

#[test]
fn the_schema_refuses_a_second_open_sign_in() {
    let setup = setup();
    setup.start();
    let second = setup.raw().execute(
        "INSERT INTO sign_in_sessions (kind, link_token, url, created_at, expires_at, state)
         VALUES ('connect', 'l', 'u', 0, 1, 'waiting')",
        [],
    );
    assert!(second.is_err());
}

#[test]
fn an_ended_sign_in_lets_a_new_one_start() {
    let setup = setup();
    let (first, _) = setup.start();
    assert_eq!(
        setup.end(first.id, Ending::Cancelled),
        Some(SignInState::Waiting)
    );
    let (second, new) = setup.start();
    assert!(new);
    assert_ne!(second.id, first.id);
}

#[test]
fn an_answered_sign_in_holds_the_connection_once() {
    let setup = setup();
    let (session, _) = setup.start();
    assert!(setup.answered(session.id));
    assert_eq!(
        setup.read(session.id).unwrap().state,
        SignInState::Answering
    );
    let held = setup
        .database
        .read(move |reader| reader.held_connection(session.id))
        .blocking_recv()
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(held.access_token.expose(), ACCESS_TOKEN);
    assert_eq!(held.provider_item, "item-new");
    assert!(!setup.answered(session.id), "a second answer holds nothing");
}

#[test]
fn a_cancelled_or_expired_sign_in_holds_nothing_and_takes_no_answer() {
    for ending in [Ending::Cancelled, Ending::Expired] {
        let setup = setup();
        let (session, _) = setup.start();
        assert_eq!(setup.end(session.id, ending), Some(SignInState::Waiting));
        let state = setup.read(session.id).unwrap().state;
        let expected = match ending {
            Ending::Cancelled => SignInState::Cancelled,
            Ending::Expired => SignInState::Expired,
        };
        assert_eq!(state, expected);
        assert!(!setup.answered(session.id));
        assert_eq!(setup.held_columns(session.id), (None, None));
        let ended_at: Option<i64> = setup
            .raw()
            .query_row(
                "SELECT ended_at FROM sign_in_sessions WHERE id = ?1",
                [session.id.0],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(ended_at, Some(at(5).as_millisecond()));
    }
}

#[test]
fn an_answering_sign_in_is_not_cancelled_but_expires_and_drops_its_token() {
    let setup = setup();
    let id = setup.answering();
    assert_eq!(
        setup.end(id, Ending::Cancelled),
        Some(SignInState::Answering)
    );
    assert_eq!(setup.read(id).unwrap().state, SignInState::Answering);
    assert_eq!(setup.end(id, Ending::Expired), Some(SignInState::Answering));
    assert_eq!(setup.read(id).unwrap().state, SignInState::Expired);
    assert_eq!(setup.held_columns(id), (None, None));
}

#[test]
fn ending_a_sign_in_twice_or_one_that_does_not_exist_changes_nothing() {
    let setup = setup();
    let (session, _) = setup.start();
    setup.end(session.id, Ending::Cancelled);
    assert_eq!(
        setup.end(session.id, Ending::Expired),
        Some(SignInState::Cancelled)
    );
    assert_eq!(
        setup.read(session.id).unwrap().state,
        SignInState::Cancelled
    );
    assert_eq!(setup.end(SignInId(99), Ending::Cancelled), None);
    assert_eq!(setup.read(SignInId(99)), None);
}

#[test]
fn a_finished_connect_is_one_owner_batch_that_stores_the_connection_and_its_new_accounts() {
    let setup = setup();
    let id = setup.answering();
    let connected = setup
        .finish(
            id,
            vec![
                plaid_account("account-checking-1", Some("0000"), None),
                NewAccount {
                    provider_account: "account-card-1".to_owned(),
                    name: "Credit Card".to_owned(),
                    institution: Some("Placeholder Bank".to_owned()),
                    last_four: None,
                    reopen: None,
                },
            ],
        )
        .unwrap();
    assert_eq!(connected.accounts.len(), 2);
    assert_eq!(
        batches(&setup.path),
        [StoredBatch {
            actor: "owner".to_owned(),
            operation: "connect_bank".to_owned()
        }]
    );
    let stored: (String, String, String, i64) = setup
        .raw()
        .query_row(
            "SELECT environment, provider_item, access_token, created_batch_id FROM provider_connections WHERE id = ?1",
            [connected.connection.0],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .unwrap();
    assert_eq!(
        stored,
        (
            "sandbox".to_owned(),
            "item-new".to_owned(),
            ACCESS_TOKEN.to_owned(),
            1
        )
    );
    let journal = entries(&setup.path);
    let rows: Vec<(&str, Option<String>, serde_json::Value)> = journal
        .iter()
        .map(|entry| {
            assert_eq!(entry.batch, 1);
            assert_eq!(entry.old, None);
            let new = serde_json::from_str(entry.new.as_deref().unwrap()).unwrap();
            (entry.record.0, entry.field.clone(), new)
        })
        .collect();
    let connection = connected.connection.0;
    assert_eq!(
        rows,
        [
            (
                "provider_connection_id",
                None,
                serde_json::json!({"environment": "sandbox", "provider_item": "item-new", "provider_institution": null})
            ),
            (
                "account_id",
                None,
                serde_json::json!({"name": "Checking", "institution": "Placeholder Bank", "last_four": "0000", "closed": false, "provider_connection": connection, "provider_account": "account-checking-1"})
            ),
            (
                "account_id",
                None,
                serde_json::json!({"name": "Credit Card", "institution": "Placeholder Bank", "last_four": null, "closed": false, "provider_connection": connection, "provider_account": "account-card-1"})
            ),
        ]
    );
    assert_eq!(
        setup.account_row(connected.accounts[0]),
        (
            "Checking".to_owned(),
            false,
            Some(connection),
            Some("account-checking-1".to_owned())
        )
    );
    let session = setup.read(id).unwrap();
    assert_eq!(session.state, SignInState::Finished);
    assert_eq!(session.connection, Some(connected.connection));
    assert_eq!(setup.held_columns(id), (None, None));
}

#[test]
fn no_access_or_link_token_reaches_the_journal() {
    let setup = setup();
    let id = setup.answering();
    setup
        .finish(
            id,
            vec![plaid_account("account-checking-1", Some("0000"), None)],
        )
        .unwrap();
    for entry in entries(&setup.path) {
        let text = format!("{:?} {:?} {:?}", entry.field, entry.old, entry.new);
        assert!(!text.contains("sentinel"), "{text}");
    }
}

#[test]
fn a_closed_account_the_owner_names_is_reopened_and_joined_to_the_new_connection() {
    let setup = setup();
    let gone = add_connection(&setup.path, "item-old", "sentinel-old-token");
    setup
        .raw()
        .execute(
            "UPDATE provider_connections SET removed_at = 1 WHERE id = ?1",
            [gone.0],
        )
        .unwrap();
    let from_removed =
        setup.closed_account("Placeholder Bank", "0000", Some((gone, "old-account")));
    let unjoined = setup.closed_account("Placeholder Bank", "1111", None);
    let id = setup.answering();
    let before = entries(&setup.path).len();
    let connected = setup
        .finish(
            id,
            vec![
                plaid_account("account-checking-1", Some("0000"), Some(from_removed)),
                plaid_account("account-savings-1", Some("1111"), Some(unjoined)),
            ],
        )
        .unwrap();
    assert_eq!(connected.accounts, [from_removed, unjoined]);
    for account in [from_removed, unjoined] {
        assert_eq!(
            last_listed(&setup.path, account),
            Some(at(6).as_millisecond())
        );
    }
    let connection = connected.connection.0;
    assert_eq!(
        setup.account_row(from_removed),
        (
            "Old checking".to_owned(),
            false,
            Some(connection),
            Some("account-checking-1".to_owned())
        )
    );
    let changes: Vec<FieldChange> = entries(&setup.path)[before + 1..]
        .iter()
        .map(|entry| {
            (
                entry.record.1,
                entry.field.clone(),
                entry.old.clone(),
                entry.new.clone(),
            )
        })
        .collect();
    let s = |text: &str| Some(text.to_owned());
    let joined = connection.to_string();
    let answer = |provider_account: &str, last_four: &str| {
        let answer = serde_json::json!({
            "provider_connection": connection,
            "provider_account": provider_account,
            "name": "Checking",
            "last_four": last_four,
        });
        Some(answer.to_string())
    };
    assert_eq!(
        changes,
        [
            (from_removed.0, s("closed"), s("true"), s("false")),
            (
                from_removed.0,
                s("provider_connection"),
                Some(gone.0.to_string()),
                Some(joined.clone())
            ),
            (
                from_removed.0,
                s("provider_account"),
                s("\"old-account\""),
                s("\"account-checking-1\"")
            ),
            (
                from_removed.0,
                s("bank_account"),
                None,
                answer("account-checking-1", "0000")
            ),
            (unjoined.0, s("closed"), s("true"), s("false")),
            (
                unjoined.0,
                s("provider_connection"),
                s("null"),
                Some(joined)
            ),
            (
                unjoined.0,
                s("provider_account"),
                s("null"),
                s("\"account-savings-1\"")
            ),
            (
                unjoined.0,
                s("bank_account"),
                None,
                answer("account-savings-1", "1111")
            ),
        ]
    );
    let rows = entries(&setup.path);
    assert!(
        rows[before..]
            .iter()
            .all(|entry| entry.batch == rows[before].batch)
    );
}

#[test]
fn a_reopen_that_does_not_fit_is_refused_and_nothing_is_saved() {
    let setup = setup();
    let live = add_connection(&setup.path, "item-live", "sentinel-live-token");
    let joined_live =
        setup.closed_account("Placeholder Bank", "0000", Some((live, "live-account")));
    let other_bank = setup.closed_account("Other Bank", "0000", None);
    let closed = setup.closed_account("Placeholder Bank", "0000", None);
    let open_account = {
        let conn = setup.raw();
        conn.execute(
            "INSERT INTO accounts (name, institution, last_four) VALUES ('Open', 'Placeholder Bank', '0000')",
            [],
        )
        .unwrap();
        AccountId(conn.last_insert_rowid())
    };
    let id = setup.answering();
    let before = (batches(&setup.path), entries(&setup.path));
    let refused = [
        vec![plaid_account("a", Some("0000"), Some(joined_live))],
        vec![plaid_account("a", Some("0000"), Some(other_bank))],
        vec![plaid_account("a", Some("0000"), Some(open_account))],
        vec![plaid_account("a", Some("9999"), Some(closed))],
        vec![plaid_account("a", None, Some(closed))],
        vec![plaid_account("a", Some("0000"), Some(AccountId(999)))],
        vec![
            plaid_account("a", Some("0000"), Some(closed)),
            plaid_account("b", Some("0000"), Some(closed)),
        ],
    ];
    for accounts in refused {
        let label = format!("{accounts:?}");
        assert!(
            matches!(
                setup.finish(id, accounts),
                Err(StorageError::SignInAnswersInvalid)
            ),
            "{label}"
        );
        assert_eq!(
            (batches(&setup.path), entries(&setup.path)),
            before,
            "{label}"
        );
        assert_eq!(setup.read(id).unwrap().state, SignInState::Answering);
    }
}

#[test]
fn only_an_answering_sign_in_finishes() {
    let setup = setup();
    let (waiting, _) = setup.start();
    let accounts = || vec![plaid_account("account-checking-1", Some("0000"), None)];
    assert!(matches!(
        setup.finish(waiting.id, accounts()),
        Err(StorageError::SignInAnswersInvalid)
    ));
    setup.answered(waiting.id);
    setup.finish(waiting.id, accounts()).unwrap();
    assert!(matches!(
        setup.finish(waiting.id, accounts()),
        Err(StorageError::SignInAnswersInvalid)
    ));
    assert!(matches!(
        setup.finish(SignInId(99), accounts()),
        Err(StorageError::SignInAnswersInvalid)
    ));
    assert_eq!(batches(&setup.path).len(), 1);
}

#[test]
fn closed_matches_are_closed_accounts_of_the_same_institution_and_last_four() {
    let setup = setup();
    let first = setup.closed_account("Placeholder Bank", "0000", None);
    setup.closed_account("Placeholder Bank", "1111", None);
    setup.closed_account("Other Bank", "0000", None);
    let second = setup.closed_account("Placeholder Bank", "0000", None);
    setup
        .raw()
        .execute(
            "INSERT INTO accounts (name, institution, last_four) VALUES ('Open', 'Placeholder Bank', '0000')",
            [],
        )
        .unwrap();
    let id = setup.answering();
    let matches = |institution: Option<&'static str>, last_four: Option<&'static str>| {
        setup
            .database
            .read(move |reader| {
                reader.closed_matches(id, Environment::Sandbox, institution, last_four)
            })
            .blocking_recv()
            .unwrap()
            .unwrap()
            .into_iter()
            .map(|account| account.id)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        matches(Some("Placeholder Bank"), Some("0000")),
        [first, second]
    );
    assert_eq!(matches(None, Some("0000")), []);
    assert_eq!(matches(Some("Placeholder Bank"), None), []);
    assert_eq!(matches(Some("Unknown Bank"), Some("0000")), []);
}

impl Setup {
    /// A removed connection of `environment` at the bank that Plaid identifies by `institution`, or gave no identifier for.
    fn removed_connection(&self, environment: &str, institution: Option<&str>) -> ConnectionId {
        let conn = self.raw();
        conn.execute(
            "INSERT INTO batches (created_at, actor, operation) VALUES (0, 'owner', 'connect_bank')",
            [],
        )
        .unwrap();
        let batch = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO provider_connections (environment, provider_item, access_token, created_batch_id, provider_institution)
             VALUES (?1, ?2, 'sentinel-old-token', ?3, ?4)",
            rusqlite::params![environment, format!("item-{batch}"), batch, institution],
        )
        .unwrap();
        let connection = ConnectionId(conn.last_insert_rowid());
        conn.execute(
            "UPDATE provider_connections SET removed_at = 1 WHERE id = ?1",
            [connection.0],
        )
        .unwrap();
        connection
    }

    /// A closed account ending in 0000 of a bank called `name`, which a removed Sandbox connection at `institution` reported.
    fn closed_at(&self, name: &str, institution: Option<&str>) -> AccountId {
        let connection = self.removed_connection("sandbox", institution);
        let account = self.closed_account(name, "0000", Some((connection, "old-account")));
        journal_feed(&self.path, account, connection, "old-account");
        account
    }

    /// An answering connect in the Sandbox at the bank that Plaid identifies by `institution`, or gives no identifier for.
    fn answering_at(&self, institution: Option<&str>) -> SignInId {
        let made: i64 = self
            .raw()
            .query_row("SELECT count(*) FROM provider_connections", [], |row| {
                row.get(0)
            })
            .unwrap();
        let held = HeldConnection {
            provider_item: format!("item-new-{made}"),
            ..held()
        };
        let item = held.provider_item.clone();
        let (session, _) = self.start();
        assert!(
            self.database
                .sign_in_answered(session.id, held)
                .blocking_recv()
                .unwrap()
                .unwrap()
        );
        if let Some(institution) = institution {
            self.database
                .name_held_institution(
                    session.id,
                    Environment::Sandbox,
                    item,
                    institution.to_owned(),
                )
                .blocking_recv()
                .unwrap()
                .unwrap();
        }
        session.id
    }

    /// Ends every sign-in and connection and gives every account other last digits, so that the next case of a test meets none of them.
    fn clear(&self) {
        self.raw()
            .execute_batch(
                "DELETE FROM sign_in_sessions;
                 UPDATE provider_connections SET removed_at = 1 WHERE removed_at IS NULL;
                 UPDATE accounts SET last_four = '9999', closed = 1;",
            )
            .unwrap();
    }

    /// The closed accounts offered for an account ending in 0000 that the connect `id` found at a bank called `name`.
    fn offered(&self, id: SignInId, name: Option<&str>) -> Vec<AccountId> {
        let name = name.map(str::to_owned);
        self.database
            .read(move |reader| {
                reader.closed_matches(id, Environment::Sandbox, name.as_deref(), Some("0000"))
            })
            .blocking_recv()
            .unwrap()
            .unwrap()
            .into_iter()
            .map(|account| account.id)
            .collect()
    }

    /// Finishes the connect `id` with one account ending in 0000 at a bank called `name`, which the owner says is `closed`.
    fn name_closed(
        &self,
        id: SignInId,
        name: Option<&str>,
        closed: AccountId,
    ) -> Result<Connected, StorageError> {
        let account = NewAccount {
            institution: name.map(str::to_owned),
            ..plaid_account("account-checking-1", Some("0000"), Some(closed))
        };
        self.finish(id, vec![account])
    }

    /// Asserts that a connect at `institution`, called `name`, is offered `closed` and joins it when the owner names it.
    fn assert_joins(
        &self,
        institution: Option<&str>,
        name: Option<&str>,
        closed: AccountId,
        case: &str,
    ) {
        let label = format!("{case}: {institution:?} {name:?}");
        let id = self.answering_at(institution);
        assert_eq!(self.offered(id, name), [closed], "{label}");
        let joined = self.name_closed(id, name, closed);
        assert!(
            matches!(&joined, Ok(connected) if connected.accounts == [closed]),
            "{label}: {joined:?}"
        );
    }

    /// Asserts that a connect at `institution`, called `name`, is offered nothing, and that an answer naming `closed` is refused and saves nothing.
    fn assert_never_joins(
        &self,
        institution: Option<&str>,
        name: Option<&str>,
        closed: AccountId,
        case: &str,
    ) {
        let label = format!("{case}: {institution:?} {name:?}");
        let id = self.answering_at(institution);
        assert_eq!(self.offered(id, name), [], "{label}");
        let before = (batches(&self.path), entries(&self.path));
        let refused = self.name_closed(id, name, closed);
        assert!(
            matches!(refused, Err(StorageError::SignInAnswersInvalid)),
            "{label}"
        );
        assert_eq!(
            (batches(&self.path), entries(&self.path)),
            before,
            "{label}"
        );
    }
}

#[test]
fn a_closed_account_of_another_bank_with_the_same_name_and_digits_is_never_joined() {
    let setup = setup();
    let closed = setup.closed_at("Placeholder Bank", Some("bank-a"));
    setup.assert_never_joins(Some("bank-b"), Some("Placeholder Bank"), closed, "");
}

#[test]
fn a_closed_account_of_the_same_bank_with_the_same_name_and_digits_is_joined() {
    let setup = setup();
    let closed = setup.closed_at("Placeholder Bank", Some("bank-a"));
    setup.assert_joins(Some("bank-a"), Some("Placeholder Bank"), closed, "");
}

/// What decides whether a closed account may be the new one.
#[derive(Clone, Copy, Debug)]
enum Decision {
    Joins,
    ByName,
    Never,
}

/// For each set of banks that reported a closed account, by identifier or without one, what decides at a connect of `bank-a`, and at one of a bank without an identifier.
const DECISIONS: &[(&[Option<&str>], Decision, Decision)] = {
    use Decision::{ByName, Joins, Never};
    const SAME: Option<&str> = Some("bank-a");
    const OTHER: Option<&str> = Some("bank-b");
    const THIRD: Option<&str> = Some("bank-c");
    &[
        (&[], ByName, ByName),
        (&[None], ByName, ByName),
        (&[SAME], Joins, ByName),
        (&[OTHER], Never, ByName),
        (&[None, None], ByName, ByName),
        (&[SAME, SAME], Joins, ByName),
        (&[SAME, None], Joins, ByName),
        (&[None, SAME], Joins, ByName),
        (&[OTHER, None], Never, ByName),
        (&[None, OTHER], Never, ByName),
        (&[SAME, OTHER], Never, Never),
        (&[OTHER, SAME], Never, Never),
        (&[OTHER, THIRD], Never, Never),
        (&[SAME, None, OTHER], Never, Never),
    ]
};

/// The name stored with a closed account, the name Plaid gives the bank of the connect, and whether both name one bank.
const NAMES: &[(Option<&str>, Option<&str>, bool)] = &[
    (Some("Placeholder Bank"), Some("Placeholder Bank"), true),
    (Some("Placeholder Bank"), Some("Other Bank"), false),
    (Some("Placeholder Bank"), Some(""), false),
    (Some("Placeholder Bank"), None, false),
    (Some(""), Some("Placeholder Bank"), false),
    (Some(""), Some(""), false),
    (Some(""), None, false),
    (None, Some("Placeholder Bank"), false),
    (None, Some(""), false),
    (None, None, false),
];

/// The offer and the check of the owner's answer agree in every case.
#[test]
fn the_reporters_of_a_closed_account_and_the_names_decide_whether_it_is_joined() {
    let setup = setup();
    for (reporters, identified, unidentified) in DECISIONS {
        for (institution, decision) in [(Some("bank-a"), identified), (None, unidentified)] {
            for (then, now, same_name) in NAMES {
                let closed = setup.closed_account("", "0000", None);
                for reporter in *reporters {
                    let connection = setup.removed_connection("sandbox", *reporter);
                    setup
                        .raw()
                        .execute(
                            "UPDATE accounts SET provider_connection_id = ?1, provider_account = 'old-account' WHERE id = ?2",
                            [connection.0, closed.0],
                        )
                        .unwrap();
                    journal_feed(&setup.path, closed, connection, "old-account");
                }
                setup
                    .raw()
                    .execute(
                        "UPDATE accounts SET institution = ?1 WHERE id = ?2",
                        rusqlite::params![then, closed.0],
                    )
                    .unwrap();
                let case = format!("{reporters:?} stored as {then:?}");
                let joins = match decision {
                    Decision::Joins => true,
                    Decision::ByName => *same_name,
                    Decision::Never => false,
                };
                if joins {
                    setup.assert_joins(institution, *now, closed, &case);
                } else {
                    setup.assert_never_joins(institution, *now, closed, &case);
                }
                setup.clear();
            }
        }
    }
}

#[test]
fn a_name_with_nothing_to_read_joins_nothing_when_an_identifier_is_missing() {
    for name in ["", "  ", "\u{200b}", "..."] {
        for (then, now) in [(Some("bank-a"), None), (None, Some("bank-a")), (None, None)] {
            let setup = setup();
            let closed = setup.closed_at(name, then);
            setup.assert_never_joins(now, Some(name), closed, "");
        }
        let setup = setup();
        let closed = setup.closed_account(name, "0000", None);
        setup.assert_never_joins(Some("bank-a"), Some(name), closed, "");
    }
}

/// A correction takes the connection from the account it leaves, so only the journal says which bank reported it.
#[test]
fn a_closed_account_that_lost_its_connection_is_still_of_the_bank_that_reported_it() {
    let closed_without_connection = |setup: &Setup| {
        let connection = setup.removed_connection("sandbox", Some("bank-a"));
        let closed = setup.closed_account("Placeholder Bank", "0000", None);
        journal_feed(&setup.path, closed, connection, "old-account");
        closed
    };
    let other = setup();
    let closed = closed_without_connection(&other);
    other.assert_never_joins(Some("bank-b"), Some("Placeholder Bank"), closed, "");
    let same = setup();
    let closed = closed_without_connection(&same);
    same.assert_joins(Some("bank-a"), Some("Renamed Bank"), closed, "");
}

#[test]
fn a_closed_account_of_another_plaid_environment_is_never_joined() {
    for institution in [Some("bank-a"), None] {
        let setup = setup();
        let connection = setup.removed_connection("production", institution);
        let closed = setup.closed_account(
            "Placeholder Bank",
            "0000",
            Some((connection, "old-account")),
        );
        journal_feed(&setup.path, closed, connection, "old-account");
        setup.assert_never_joins(institution, Some("Placeholder Bank"), closed, "");
    }
}

#[test]
fn a_session_s_debug_prints_no_token_or_address() {
    let setup = setup();
    let (session, _) = setup.start();
    let printed = format!("{session:?} {:?} {:?}", held(), new_connect());
    assert!(!printed.contains("sentinel"), "{printed}");
}

impl Setup {
    /// A waiting repair session of `connection`.
    fn repairing(&self, connection: ConnectionId) -> SignInId {
        let new = NewSignIn {
            kind: SignInKind::Repair(connection),
            ..new_connect()
        };
        let (session, made) = self
            .database
            .start_sign_in(new)
            .blocking_recv()
            .unwrap()
            .unwrap();
        assert!(made);
        session.id
    }

    fn finish_repair(&self, id: SignInId) -> RepairEnd {
        self.database
            .finish_repair(id, at(7))
            .blocking_recv()
            .unwrap()
            .unwrap()
    }
}

#[test]
fn a_finished_repair_is_one_owner_batch_that_journals_it_and_keeps_the_token() {
    let setup = setup();
    let connection = add_connection(&setup.path, "item-old", ACCESS_TOKEN);
    setup
        .database
        .record_repair_needed(connection, "needs repair".to_owned(), at(1))
        .blocking_recv()
        .unwrap()
        .unwrap();
    let failed_at = || {
        setup
            .database
            .read(|reader| reader.connections_to_poll())
            .blocking_recv()
            .unwrap()
            .unwrap()
            .into_iter()
            .find(|polled| polled.id == connection)
            .unwrap()
            .poll_failed_at
    };
    assert_eq!(failed_at(), Some(at(1).as_millisecond()));
    let id = setup.repairing(connection);
    assert_eq!(setup.finish_repair(id), RepairEnd::Finished);
    assert_eq!(
        failed_at(),
        None,
        "a finished repair clears when the sync failed"
    );
    assert_eq!(
        crate::storage::testing::connection(&setup.path, connection).last_error,
        None,
        "a finished repair clears the connection's error"
    );
    assert_eq!(
        batches(&setup.path)[1],
        StoredBatch {
            actor: "owner".to_owned(),
            operation: "repair_connection".to_owned()
        }
    );
    let journal = entries(&setup.path);
    let repaired: Vec<_> = journal.iter().filter(|entry| entry.batch == 2).collect();
    assert_eq!(repaired.len(), 1);
    assert_eq!(repaired[0].record, ("provider_connection_id", connection.0));
    assert_eq!(repaired[0].field.as_deref(), Some("repaired_at"));
    assert_eq!(repaired[0].old, None);
    assert_eq!(repaired[0].new, Some(at(7).as_millisecond().to_string()));
    assert_eq!(
        repair_times(&setup.path, connection),
        (None, Some(at(7).as_millisecond()))
    );
    assert_eq!(
        stored_token(&setup.path, connection),
        (ACCESS_TOKEN.to_owned(), "item-old".to_owned(), 1),
        "the token is kept and no connection is made"
    );
    let session = setup.read(id).unwrap();
    assert_eq!(session.state, SignInState::Finished);
    assert_eq!(session.connection, Some(connection));
    assert_eq!(setup.held_columns(id), (None, None));
    for entry in journal {
        let text = format!("{:?} {:?} {:?}", entry.field, entry.old, entry.new);
        assert!(!text.contains("sentinel"), "{text}");
    }
    assert_eq!(setup.finish_repair(id), RepairEnd::NotWaiting);
    assert_eq!(
        batches(&setup.path).len(),
        2,
        "a second finish changes nothing"
    );
}

#[test]
fn finishing_a_repair_whose_sign_in_is_not_stored_changes_nothing() {
    let setup = setup();
    let connection = add_connection(&setup.path, "item-old", ACCESS_TOKEN);
    let id = setup.repairing(connection);
    // Everything but the identifier is that of the stored repair, so the identifier alone tells them apart.
    let unknown = SignIn {
        id: SignInId(99),
        ..setup.read(id).unwrap()
    };
    let before = batches(&setup.path).len();
    let end = setup
        .database
        .finish_repair_of(&unknown, at(7))
        .blocking_recv()
        .unwrap()
        .unwrap();
    assert_eq!(end, RepairEnd::NotWaiting);
    assert_eq!(batches(&setup.path).len(), before);
    assert_eq!(repair_times(&setup.path, connection), (None, None));
    assert_eq!(setup.read(id).unwrap().state, SignInState::Waiting);
}

#[test]
fn a_repair_of_a_connection_removed_meanwhile_writes_no_batch() {
    let setup = setup();
    let connection = add_connection(&setup.path, "item-old", ACCESS_TOKEN);
    let id = setup.repairing(connection);
    // Every removal path ends a waiting repair, so only a database brought back in this state, as by a restore, holds a waiting repair of a removed connection.
    Connection::open(&setup.path)
        .unwrap()
        .execute(
            "UPDATE provider_connections SET removed_at = ?1 WHERE id = ?2",
            rusqlite::params![at(2).as_millisecond(), connection.0],
        )
        .unwrap();
    let before = batches(&setup.path).len();
    assert_eq!(setup.finish_repair(id), RepairEnd::ConnectionRemoved);
    assert_eq!(batches(&setup.path).len(), before);
    assert_eq!(repair_times(&setup.path, connection), (None, None));
    assert_eq!(setup.read(id).unwrap().state, SignInState::Waiting);
}

#[test]
fn a_repair_of_a_removed_or_unknown_connection_does_not_start() {
    let setup = setup();
    let connection = add_connection(&setup.path, "item-old", ACCESS_TOKEN);
    setup
        .database
        .remove_gone_connection(connection, at(1))
        .blocking_recv()
        .unwrap()
        .unwrap();
    let start = |connection| {
        setup
            .database
            .start_sign_in(NewSignIn {
                kind: SignInKind::Repair(connection),
                ..new_connect()
            })
            .blocking_recv()
            .unwrap()
    };
    assert!(matches!(
        start(connection),
        Err(StorageError::ConnectionRemoved)
    ));
    assert!(matches!(
        start(ConnectionId(99)),
        Err(StorageError::ConnectionNotFound)
    ));
    let sessions: i64 = Connection::open(&setup.path)
        .unwrap()
        .query_row("SELECT count(*) FROM sign_in_sessions", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(sessions, 0);
}

#[test]
fn only_a_waiting_repair_finishes_as_a_repair() {
    let setup = setup();
    let (connect, _) = setup.start();
    assert_eq!(setup.finish_repair(connect.id), RepairEnd::NotWaiting);
    assert_eq!(setup.read(connect.id).unwrap().state, SignInState::Waiting);
    assert_eq!(
        setup.end(connect.id, Ending::Cancelled),
        Some(SignInState::Waiting)
    );
    let connection = add_connection(&setup.path, "item-old", ACCESS_TOKEN);
    let id = setup.repairing(connection);
    setup.end(id, Ending::Expired);
    assert_eq!(setup.finish_repair(id), RepairEnd::NotWaiting);
    assert_eq!(batches(&setup.path).len(), 1);
}

fn poll_next_try(setup: &Setup) -> Timestamp {
    setup
        .database
        .read(|reader| reader.job(crate::storage::Job::BankPoll))
        .blocking_recv()
        .unwrap()
        .unwrap()
        .unwrap()
        .next_try_at
}

fn poll_ran_at(setup: &Setup, minute: i64) {
    setup
        .database
        .record_job(crate::storage::Job::BankPoll, at(minute), Ok(()))
        .blocking_recv()
        .unwrap()
        .unwrap();
}

#[test]
fn finishing_a_connect_makes_the_bank_poll_due_whatever_the_clock_says() {
    let setup = setup();
    poll_ran_at(&setup, 0);
    assert_eq!(poll_next_try(&setup), at(4 * 60));
    let id = setup.answering();
    setup
        .finish(
            id,
            vec![plaid_account("account-checking-1", Some("0000"), None)],
        )
        .unwrap();
    assert_eq!(poll_next_try(&setup), at(0), "no later than its last run");
}

#[test]
fn finishing_a_repair_makes_the_bank_poll_due_whatever_the_clock_says() {
    let setup = setup();
    let connection = add_connection(&setup.path, "item-old", ACCESS_TOKEN);
    poll_ran_at(&setup, 0);
    let id = setup.repairing(connection);
    assert_eq!(setup.finish_repair(id), RepairEnd::Finished);
    assert_eq!(poll_next_try(&setup), at(0), "no later than its last run");
}

/// The bank named each account at the connect, so a new account starts as listed then.
#[test]
fn a_new_account_of_a_connect_counts_as_listed_at_the_connect() {
    let setup = setup();
    let id = setup.answering();
    let connected = setup
        .finish(id, vec![plaid_account("account-checking-1", None, None)])
        .unwrap();
    assert_eq!(
        last_listed(&setup.path, connected.accounts[0]),
        Some(at(6).as_millisecond())
    );
}
