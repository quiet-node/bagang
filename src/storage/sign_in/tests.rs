use super::{
    Connected, Ending, HeldConnection, NewAccount, NewSignIn, RepairEnd, SignIn, SignInId,
    SignInKind, SignInState,
};
use crate::plaid::Environment;
use crate::secret::Secret;
use crate::storage::testing::{
    StoredBatch, add_connection, batches, entries, repair_times, stored_token,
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
                serde_json::json!({"environment": "sandbox", "provider_item": "item-new"})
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
    let matches = |institution: Option<&'static str>, last_four: Option<&'static str>| {
        setup
            .database
            .read(move |reader| reader.closed_matches(institution, last_four))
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
    let id = setup.repairing(connection);
    assert_eq!(setup.finish_repair(id), RepairEnd::Finished);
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
    assert_eq!(setup.finish_repair(SignInId(99)), RepairEnd::NotWaiting);
    assert_eq!(batches(&setup.path).len(), 1);
}

impl Setup {
    fn add(
        &self,
        connection: ConnectionId,
        accounts: Vec<NewAccount>,
    ) -> Result<Vec<AccountId>, StorageError> {
        self.database
            .add_accounts(connection, accounts, at(8))
            .blocking_recv()
            .unwrap()
    }

    fn connection_accounts(&self, connection: ConnectionId) -> Vec<(String, AccountId)> {
        self.database
            .read(move |reader| reader.connection_accounts(connection))
            .blocking_recv()
            .unwrap()
            .unwrap()
    }

    fn set_cursor(&self, connection: ConnectionId, cursor: &str) {
        self.raw()
            .execute(
                "UPDATE provider_connections SET cursor = ?1 WHERE id = ?2",
                rusqlite::params![cursor, connection.0],
            )
            .unwrap();
    }

    fn cursor(&self, connection: ConnectionId) -> String {
        crate::storage::testing::connection(&self.path, connection).cursor
    }

    /// Adds a closed account with no connection, whose institution and last four digits may be missing.
    fn closed_account_missing(
        &self,
        institution: Option<&str>,
        last_four: Option<&str>,
    ) -> AccountId {
        let conn = self.raw();
        conn.execute(
            "INSERT INTO accounts (name, institution, last_four, closed) VALUES ('Old checking', ?1, ?2, 1)",
            rusqlite::params![institution, last_four],
        )
        .unwrap();
        AccountId(conn.last_insert_rowid())
    }

    fn account_count(&self) -> i64 {
        self.raw()
            .query_row("SELECT count(*) FROM accounts", [], |row| row.get(0))
            .unwrap()
    }
}

#[test]
fn adding_accounts_to_an_unknown_or_removed_connection_is_refused_and_writes_no_batch() {
    let setup = setup();
    let connection = add_connection(&setup.path, "item-old", ACCESS_TOKEN);
    setup
        .database
        .remove_gone_connection(connection, at(1))
        .blocking_recv()
        .unwrap()
        .unwrap();
    let before = (
        batches(&setup.path),
        entries(&setup.path),
        setup.account_count(),
    );
    let accounts = || vec![plaid_account("account-checking-1", Some("0000"), None)];
    assert!(matches!(
        setup.add(ConnectionId(99), accounts()),
        Err(StorageError::ConnectionNotFound)
    ));
    assert!(matches!(
        setup.add(connection, accounts()),
        Err(StorageError::ConnectionRemoved)
    ));
    assert_eq!(
        (
            batches(&setup.path),
            entries(&setup.path),
            setup.account_count()
        ),
        before
    );
}

#[test]
fn an_added_reopen_that_does_not_fit_is_refused_and_nothing_is_saved() {
    let setup = setup();
    let live = add_connection(&setup.path, "item-live", ACCESS_TOKEN);
    let other = add_connection(&setup.path, "item-other", "sentinel-other-token");
    setup.set_cursor(live, "bookmark-1");
    let joined_live =
        setup.closed_account("Placeholder Bank", "0000", Some((other, "other-account")));
    let no_institution = setup.closed_account_missing(None, Some("0000"));
    let no_last_four = setup.closed_account_missing(Some("Placeholder Bank"), None);
    let before = (
        batches(&setup.path),
        entries(&setup.path),
        setup.account_count(),
    );
    let refused = [
        vec![plaid_account("a", Some("0000"), Some(joined_live))],
        vec![plaid_account("a", Some("0000"), Some(no_institution))],
        vec![NewAccount {
            institution: None,
            ..plaid_account("a", Some("0000"), Some(no_institution))
        }],
        vec![plaid_account("a", Some("0000"), Some(no_last_four))],
        vec![plaid_account("a", None, Some(no_last_four))],
        vec![
            plaid_account("new-account", Some("2222"), None),
            plaid_account("a", Some("0000"), Some(joined_live)),
        ],
    ];
    for accounts in refused {
        let label = format!("{accounts:?}");
        assert!(
            matches!(
                setup.add(live, accounts),
                Err(StorageError::SignInAnswersInvalid)
            ),
            "{label}"
        );
        assert_eq!(
            (
                batches(&setup.path),
                entries(&setup.path),
                setup.account_count()
            ),
            before,
            "{label}"
        );
        assert_eq!(setup.cursor(live), "bookmark-1", "{label}");
    }
    assert_eq!(
        setup.account_row(joined_live),
        (
            "Old checking".to_owned(),
            true,
            Some(other.0),
            Some("other-account".to_owned())
        )
    );
}

#[test]
fn an_added_account_reopens_a_closed_one_of_a_removed_connection_onto_the_live_one() {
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
    let live = add_connection(&setup.path, "item-live", ACCESS_TOKEN);
    let before = entries(&setup.path).len();
    let added = setup
        .add(
            live,
            vec![plaid_account(
                "account-checking-2",
                Some("0000"),
                Some(from_removed),
            )],
        )
        .unwrap();
    assert_eq!(added, [from_removed]);
    assert_eq!(
        setup.account_row(from_removed),
        (
            "Old checking".to_owned(),
            false,
            Some(live.0),
            Some("account-checking-2".to_owned())
        )
    );
    let changes: Vec<FieldChange> = entries(&setup.path)[before..]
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
    assert_eq!(
        changes,
        [
            (from_removed.0, s("closed"), s("true"), s("false")),
            (
                from_removed.0,
                s("provider_connection"),
                Some(gone.0.to_string()),
                Some(live.0.to_string())
            ),
            (
                from_removed.0,
                s("provider_account"),
                s("\"old-account\""),
                s("\"account-checking-2\"")
            ),
        ]
    );
}

#[test]
fn an_add_is_one_owner_batch_that_journals_each_new_and_reopened_account_and_empties_the_bookmark()
{
    let setup = setup();
    let live = add_connection(&setup.path, "item-live", ACCESS_TOKEN);
    let held = crate::storage::testing::add_account(&setup.path, live, "account-checking-1");
    let unjoined = setup.closed_account("Placeholder Bank", "1111", None);
    setup.set_cursor(live, "bookmark-1");
    let before = (batches(&setup.path).len(), entries(&setup.path).len());
    let added = setup
        .add(
            live,
            vec![
                plaid_account("account-checking-1", Some("0000"), None),
                plaid_account("account-card-1", Some("2222"), None),
                plaid_account("account-savings-1", Some("1111"), Some(unjoined)),
            ],
        )
        .unwrap();
    assert_eq!(added.len(), 2, "the held account is skipped");
    let card = added[0];
    assert_ne!(card, held);
    assert_eq!(added[1], unjoined);
    let stored = batches(&setup.path);
    assert_eq!(stored.len(), before.0 + 1);
    assert_eq!(
        stored[before.0],
        StoredBatch {
            actor: "owner".to_owned(),
            operation: "add_accounts".to_owned()
        }
    );
    let batch = crate::storage::testing::batch_ids(&setup.path)[before.0];
    let journal = entries(&setup.path);
    let rows: Vec<_> = journal[before.1..]
        .iter()
        .map(|entry| {
            assert_eq!(entry.batch, batch);
            (
                entry.record,
                entry.field.clone(),
                entry.old.clone(),
                entry
                    .new
                    .as_deref()
                    .map(|new| serde_json::from_str::<serde_json::Value>(new).unwrap()),
            )
        })
        .collect();
    use serde_json::json;
    assert_eq!(
        rows,
        [
            (
                ("account_id", card.0),
                None,
                None,
                Some(
                    json!({"name": "Checking", "institution": "Placeholder Bank", "last_four": "2222", "closed": false, "provider_connection": live.0, "provider_account": "account-card-1"})
                )
            ),
            (
                ("account_id", unjoined.0),
                Some("closed".to_owned()),
                Some("true".to_owned()),
                Some(json!(false))
            ),
            (
                ("account_id", unjoined.0),
                Some("provider_connection".to_owned()),
                Some("null".to_owned()),
                Some(json!(live.0))
            ),
            (
                ("account_id", unjoined.0),
                Some("provider_account".to_owned()),
                Some("null".to_owned()),
                Some(json!("account-savings-1"))
            ),
        ]
    );
    assert_eq!(
        setup.account_row(card),
        (
            "Checking".to_owned(),
            false,
            Some(live.0),
            Some("account-card-1".to_owned())
        )
    );
    assert_eq!(
        setup.cursor(live),
        "",
        "the bookmark is emptied so the next sync reads the whole history"
    );
    for entry in journal {
        let text = format!("{:?} {:?} {:?}", entry.field, entry.old, entry.new);
        assert!(!text.contains("sentinel"), "{text}");
        assert!(!text.contains("bookmark"), "{text}");
    }
}

#[test]
fn connection_accounts_are_the_connection_s_accounts_closed_included_by_plaid_identifier() {
    let setup = setup();
    let live = add_connection(&setup.path, "item-live", ACCESS_TOKEN);
    let other = add_connection(&setup.path, "item-other", "sentinel-other-token");
    let open_account = crate::storage::testing::add_account(&setup.path, live, "account-1");
    crate::storage::testing::add_account(&setup.path, other, "account-other");
    let closed = setup.closed_account("Placeholder Bank", "0000", Some((live, "account-2")));
    setup.closed_account("Placeholder Bank", "0000", None);
    assert!(
        setup
            .raw()
            .execute(
                "INSERT INTO accounts (name, provider_connection_id) VALUES ('Joined', ?1)",
                [live.0],
            )
            .is_err(),
        "the schema holds no joined account without Plaid's identifier"
    );
    assert_eq!(
        setup.connection_accounts(live),
        [
            ("account-1".to_owned(), open_account),
            ("account-2".to_owned(), closed)
        ]
    );
    assert_eq!(setup.connection_accounts(ConnectionId(99)), []);
}

#[test]
fn a_repeated_add_of_accounts_already_held_writes_no_batch_and_keeps_the_bookmark() {
    let setup = setup();
    let live = add_connection(&setup.path, "item-live", ACCESS_TOKEN);
    let unjoined = setup.closed_account("Placeholder Bank", "1111", None);
    let accounts = || {
        vec![
            plaid_account("account-card-1", Some("2222"), None),
            plaid_account("account-savings-1", Some("1111"), Some(unjoined)),
        ]
    };
    assert_eq!(setup.add(live, accounts()).unwrap().len(), 2);
    setup.set_cursor(live, "bookmark-2");
    let before = (
        batches(&setup.path),
        entries(&setup.path),
        setup.account_count(),
    );
    assert_eq!(setup.add(live, accounts()).unwrap(), []);
    assert_eq!(
        (
            batches(&setup.path),
            entries(&setup.path),
            setup.account_count()
        ),
        before
    );
    assert_eq!(setup.cursor(live), "bookmark-2");
}
