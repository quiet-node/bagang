use super::connection::{self, Role};
use super::{
    Actor, DATABASE_FILE, Database, KeyKind, Mode, NewBatch, NewerDatabase, Opened, Operation,
    READ_CONNECTIONS, SCHEMA_VERSION, Schema, StorageError, inspect, open,
};
use rusqlite::{Connection, ErrorCode};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;
use tempfile::TempDir;

fn database_path(dir: &TempDir) -> PathBuf {
    dir.path().join(DATABASE_FILE)
}

fn ready(path: &Path) -> Database {
    match open(path).unwrap() {
        Opened::Ready(database) => database,
        Opened::Newer(newer) => panic!("{newer}"),
    }
}

/// A plain connection for checking the schema, with foreign key checks on as every engine connection has them.
fn raw(path: &Path) -> Connection {
    let conn = Connection::open(path).unwrap();
    conn.pragma_update(None, "foreign_keys", true).unwrap();
    conn
}

fn pragma_i64(conn: &Connection, name: &str) -> i64 {
    conn.pragma_query_value(None, name, |row| row.get(0))
        .unwrap()
}

fn pragma_text(conn: &Connection, name: &str) -> String {
    conn.pragma_query_value(None, name, |row| row.get(0))
        .unwrap()
}

fn owner_batch() -> NewBatch {
    NewBatch {
        actor: Actor::Owner,
        operation: Operation::CreateKey,
        now: jiff::Timestamp::from_millisecond(1_765_000_000_000).unwrap(),
    }
}

fn create_key(
    database: &Database,
    name: &'static str,
    hash_byte: u8,
) -> Result<super::KeyId, StorageError> {
    database
        .write(owner_batch(), Mode::Save, move |journal| {
            journal.create_key(name, KeyKind::Full, &[hash_byte; 32])
        })
        .blocking_recv()
        .unwrap()
        .map(|(_, id)| id)
}

/// Asserts that `sql` is refused by the schema on a connection with foreign key checks on.
fn assert_refused(conn: &Connection, sql: &str) {
    assert!(
        conn.execute_batch(sql).is_err(),
        "the schema accepted: {sql}"
    );
}

fn create_newer_database(path: &Path, version: u32, write_ahead: bool) {
    let conn = Connection::open(path).unwrap();
    if write_ahead {
        conn.pragma_update(None, "journal_mode", "WAL").unwrap();
    }
    conn.execute_batch("CREATE TABLE later (x INTEGER) STRICT")
        .unwrap();
    conn.pragma_update(None, "user_version", version).unwrap();
}

// Connection setup.

#[test]
fn the_write_connection_is_durable_write_ahead_and_checks_foreign_keys() {
    let dir = tempfile::tempdir().unwrap();
    let conn = connection::open(&database_path(&dir), Role::Writer).unwrap();
    assert_eq!(pragma_text(&conn, "journal_mode"), "wal");
    assert_eq!(pragma_i64(&conn, "synchronous"), 2, "FULL");
    assert_eq!(pragma_i64(&conn, "foreign_keys"), 1);
    if cfg!(target_os = "macos") {
        assert_eq!(pragma_i64(&conn, "fullfsync"), 1);
        assert_eq!(pragma_i64(&conn, "checkpoint_fullfsync"), 1);
    }
}

#[test]
fn a_read_connection_on_a_write_ahead_database_gets_the_settings_valid_on_it() {
    let dir = tempfile::tempdir().unwrap();
    let path = database_path(&dir);
    let writer = connection::open(&path, Role::Writer).unwrap();
    writer
        .execute_batch("CREATE TABLE t (x INTEGER) STRICT")
        .unwrap();
    let reader = connection::open(&path, Role::Reader).unwrap();
    assert_eq!(pragma_text(&reader, "journal_mode"), "wal");
    assert_eq!(pragma_i64(&reader, "synchronous"), 2, "FULL");
    assert_eq!(pragma_i64(&reader, "foreign_keys"), 1);
    if cfg!(target_os = "macos") {
        assert_eq!(pragma_i64(&reader, "fullfsync"), 1);
        assert_eq!(pragma_i64(&reader, "checkpoint_fullfsync"), 1);
    }
    let refused = reader
        .execute("INSERT INTO t (x) VALUES (?1)", [1])
        .unwrap_err();
    assert_eq!(refused.sqlite_error_code(), Some(ErrorCode::ReadOnly));
}

// Opening, upgrading, and refusing a newer database.

#[test]
fn opening_a_new_file_creates_the_current_schema() {
    let dir = tempfile::tempdir().unwrap();
    let path = database_path(&dir);
    drop(ready(&path));
    let conn = raw(&path);
    assert_eq!(pragma_i64(&conn, "user_version"), i64::from(SCHEMA_VERSION));
    assert_eq!(
        tables(&conn),
        [
            "accounts",
            "batches",
            "categories",
            "category_requests",
            "connections_to_remove",
            "file_imports",
            "journal_entries",
            "keys",
            "provider_connections",
            "refused_transactions",
            "rules",
            "scheduled_jobs",
            "sign_in_sessions",
            "transaction_links",
            "transactions"
        ]
    );
}

#[test]
fn reopening_a_current_database_changes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let path = database_path(&dir);
    let database = ready(&path);
    create_key(&database, "agent", 1).unwrap();
    drop(database);
    let before = schema_objects(&raw(&path));
    let database = ready(&path);
    let keys = database
        .read(|reader| reader.keys(None, 50))
        .blocking_recv()
        .unwrap()
        .unwrap();
    assert_eq!(keys.len(), 1);
    drop(database);
    let conn = raw(&path);
    assert_eq!(schema_objects(&conn), before);
    assert_eq!(pragma_i64(&conn, "user_version"), i64::from(SCHEMA_VERSION));
}

/// The schema's own tables, indexes, and triggers, without the statistics tables that SQLite's optimize command adds.
fn schema_objects(conn: &Connection) -> Vec<(String, String)> {
    let mut statement = conn
        .prepare("SELECT name, sql FROM sqlite_schema WHERE name NOT LIKE 'sqlite\\_%' ESCAPE '\\' ORDER BY name")
        .unwrap();
    statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

#[test]
fn opening_runs_the_optimize_command_on_the_write_connection() {
    let dir = tempfile::tempdir().unwrap();
    let path = database_path(&dir);
    create_key(&ready(&path), "agent", 1).unwrap();
    drop(ready(&path));
    let analyzed: i64 = raw(&path)
        .query_row(
            "SELECT count(*) FROM sqlite_schema WHERE name = 'sqlite_stat1'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(analyzed, 1, "PRAGMA optimize=0x10002 analyzed no table");
}

#[test]
fn a_newer_database_is_reported_with_both_versions_and_left_as_it_was() {
    for write_ahead in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let path = database_path(&dir);
        let found = SCHEMA_VERSION + 1;
        create_newer_database(&path, found, write_ahead);
        let before = fs::read(&path).unwrap();
        let Opened::Newer(newer) = open(&path).unwrap() else {
            panic!("a newer database was opened");
        };
        assert_eq!(
            newer,
            NewerDatabase {
                found,
                known: SCHEMA_VERSION
            }
        );
        let message = newer.to_string();
        assert!(message.contains(&found.to_string()), "{message}");
        assert!(message.contains(&SCHEMA_VERSION.to_string()), "{message}");
        assert_eq!(fs::read(&path).unwrap(), before);
        // A read-only connection may leave SQLite's empty side files, but never a written frame.
        let wal = dir.path().join(format!("{DATABASE_FILE}-wal"));
        assert!(!wal.exists() || fs::metadata(&wal).unwrap().len() == 0);
        assert_eq!(pragma_i64(&raw(&path), "user_version"), i64::from(found));
    }
}

#[test]
fn a_newer_database_is_never_opened_for_writing() {
    use std::os::unix::fs::PermissionsExt;
    for write_ahead in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let path = database_path(&dir);
        create_newer_database(&path, SCHEMA_VERSION + 3, write_ahead);
        fs::set_permissions(&path, fs::Permissions::from_mode(0o444)).unwrap();
        assert!(matches!(open(&path).unwrap(), Opened::Newer(_)));
    }
}

#[test]
fn inspect_reads_the_version_without_writing() {
    let dir = tempfile::tempdir().unwrap();
    let path = database_path(&dir);
    assert_eq!(
        inspect(&path).unwrap(),
        Schema::Behind {
            found: 0,
            known: SCHEMA_VERSION
        }
    );
    assert!(!path.exists(), "inspect created the file");

    drop(Connection::open(&path).unwrap());
    assert!(matches!(
        inspect(&path).unwrap(),
        Schema::Behind { found: 0, .. }
    ));

    drop(ready(&path));
    assert_eq!(inspect(&path).unwrap(), Schema::Current);

    let newer_dir = tempfile::tempdir().unwrap();
    let newer = database_path(&newer_dir);
    create_newer_database(&newer, SCHEMA_VERSION + 1, true);
    assert_eq!(
        inspect(&newer).unwrap(),
        Schema::Newer(NewerDatabase {
            found: SCHEMA_VERSION + 1,
            known: SCHEMA_VERSION
        })
    );
}

// The threads.

#[test]
fn a_dropped_reply_never_cancels_its_job() {
    let dir = tempfile::tempdir().unwrap();
    let database = ready(&database_path(&dir));
    // Hold the writer busy, so the next job is still queued when its reply is dropped.
    let (release, gate) = std::sync::mpsc::channel::<()>();
    let busy = database.write(owner_batch(), Mode::Save, move |_| {
        gate.recv().unwrap();
        Ok::<_, StorageError>(())
    });
    drop(database.write(owner_batch(), Mode::Save, |journal| {
        journal.create_key("first", KeyKind::Full, &[1; 32])
    }));
    release.send(()).unwrap();
    busy.blocking_recv().unwrap().unwrap();
    create_key(&database, "second", 2).unwrap();
    let names: Vec<String> = database
        .read(|reader| reader.keys(None, 50))
        .blocking_recv()
        .unwrap()
        .unwrap()
        .into_iter()
        .map(|key| key.name)
        .collect();
    assert_eq!(names, ["first", "second"]);
}

#[test]
fn every_read_connection_serves_reads_at_the_same_time() {
    let dir = tempfile::tempdir().unwrap();
    let database = ready(&database_path(&dir));
    // Each read waits, for at most 10 seconds, until all of them have started. Fewer threads than READ_CONNECTIONS time out instead of hanging.
    let arrived = Arc::new((Mutex::new(0_usize), Condvar::new()));
    let replies: Vec<_> = (0..READ_CONNECTIONS)
        .map(|_| {
            let arrived = Arc::clone(&arrived);
            database.read(move |_| {
                let (count, all_here) = &*arrived;
                let mut count = count.lock().unwrap();
                *count += 1;
                all_here.notify_all();
                let (count, timeout) = all_here
                    .wait_timeout_while(count, Duration::from_secs(10), |count| {
                        *count < READ_CONNECTIONS
                    })
                    .unwrap();
                (
                    !timeout.timed_out() && *count == READ_CONNECTIONS,
                    format!("{:?}", std::thread::current().id()),
                )
            })
        })
        .collect();
    let mut threads = BTreeSet::new();
    for reply in replies {
        let (together, thread) = reply.blocking_recv().unwrap();
        assert!(together, "a read waited for a free connection");
        threads.insert(thread);
    }
    assert_eq!(threads.len(), READ_CONNECTIONS);
}

#[test]
fn a_read_connection_refuses_a_write() {
    let dir = tempfile::tempdir().unwrap();
    let database = ready(&database_path(&dir));
    let refused = database
        .read(|reader| {
            reader
                .conn
                .execute(
                    "INSERT INTO batches (created_at, actor, operation) VALUES (?1, ?2, ?3)",
                    rusqlite::params![1, "owner", "create_key"],
                )
                .unwrap_err()
                .sqlite_error_code()
        })
        .blocking_recv()
        .unwrap();
    assert_eq!(refused, Some(ErrorCode::ReadOnly));
}

// The invariants of ADR-0023 that the first schema carries.

fn tables(conn: &Connection) -> Vec<String> {
    let mut statement = conn
        .prepare("SELECT name FROM pragma_table_list WHERE schema = 'main' AND type = 'table' AND name NOT LIKE 'sqlite\\_%' ESCAPE '\\' ORDER BY name")
        .unwrap();
    statement
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

fn fresh_schema() -> (TempDir, Connection) {
    let dir = tempfile::tempdir().unwrap();
    let path = database_path(&dir);
    drop(ready(&path));
    let conn = raw(&path);
    (dir, conn)
}

#[test]
fn every_table_is_strict() {
    let (_dir, conn) = fresh_schema();
    let loose: i64 = conn
        .query_row(
            "SELECT count(*) FROM pragma_table_list WHERE schema = 'main' AND type = 'table' AND name NOT LIKE 'sqlite\\_%' ESCAPE '\\' AND strict = 0",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(loose, 0);
}

#[test]
fn every_reference_is_a_foreign_key_and_none_cascades() {
    let (_dir, conn) = fresh_schema();
    let mut references = BTreeSet::new();
    for table in tables(&conn) {
        let mut statement = conn
            .prepare("SELECT \"from\", \"table\", \"to\", on_delete, on_update FROM pragma_foreign_key_list(?1)")
            .unwrap();
        let rows = statement
            .query_map([&table], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                ))
            })
            .unwrap();
        for row in rows {
            let (from, parent, to, on_delete, on_update) = row.unwrap();
            assert_eq!(on_delete, "NO ACTION", "{table}.{from}");
            assert_eq!(on_update, "NO ACTION", "{table}.{from}");
            references.insert(format!("{table}.{from} -> {parent}.{to}"));
        }
    }
    let expected: BTreeSet<String> = [
        "batches.agent_key_id -> keys.id",
        "batches.undone_by_batch_id -> batches.id",
        "categories.merged_into_category_id -> categories.id",
        "category_requests.applied_batch_id -> batches.id",
        "category_requests.category_id -> categories.id",
        "category_requests.created_batch_id -> batches.id",
        "category_requests.into_category_id -> categories.id",
        "category_requests.key_id -> keys.id",
        "journal_entries.account_id -> accounts.id",
        "journal_entries.batch_id -> batches.id",
        "journal_entries.category_request_id -> category_requests.id",
        "journal_entries.key_id -> keys.id",
        "keys.created_batch_id -> batches.id",
        "accounts.provider_connection_id -> provider_connections.id",
        "journal_entries.provider_connection_id -> provider_connections.id",
        "journal_entries.transaction_id -> transactions.id",
        "journal_entries.transaction_link_id -> transaction_links.id",
        "journal_entries.rule_id -> rules.id",
        "journal_entries.category_id -> categories.id",
        "rules.category_id -> categories.id",
        "rules.created_batch_id -> batches.id",
        "rules.undone_by_batch_id -> batches.id",
        "transactions.category_set_by_rule_id -> rules.id",
        "provider_connections.created_batch_id -> batches.id",
        "sign_in_sessions.provider_connection_id -> provider_connections.id",
        "sign_in_sessions.refused_for -> provider_connections.id",
        "transaction_links.provider_connection_id -> provider_connections.id",
        "transaction_links.transaction_id -> transactions.id",
        "transactions.account_id -> accounts.id",
        "transactions.category_id -> categories.id",
        "transactions.category_set_by_batch_id -> batches.id",
        "transactions.duplicate_of_id -> transactions.id",
        "transactions.replaced_pending_id -> transactions.id",
        "file_imports.account_id -> accounts.id",
        "journal_entries.file_import_id -> file_imports.id",
        "transaction_links.file_import_id -> file_imports.id",
        "transaction_links.ended_by_link_id -> transaction_links.id",
        "refused_transactions.provider_connection_id -> provider_connections.id",
        "refused_transactions.refused_batch_id -> batches.id",
        "refused_transactions.resolved_batch_id -> batches.id",
        "journal_entries.refused_transaction_id -> refused_transactions.id",
    ]
    .into_iter()
    .map(String::from)
    .collect();
    assert_eq!(references, expected);

    // Every column named as a reference is one of them.
    for table in tables(&conn) {
        let mut statement = conn
            .prepare("SELECT name FROM pragma_table_info(?1) WHERE name LIKE '%\\_id' ESCAPE '\\'")
            .unwrap();
        for column in statement
            .query_map([&table], |row| row.get::<_, String>(0))
            .unwrap()
        {
            let column = column.unwrap();
            assert!(
                references
                    .iter()
                    .any(|r| r.starts_with(&format!("{table}.{column} "))),
                "{table}.{column} is not a foreign key"
            );
        }
    }
}

#[test]
fn no_column_holds_a_floating_point_number_and_times_are_integers() {
    let (_dir, conn) = fresh_schema();
    for table in tables(&conn) {
        let mut statement = conn
            .prepare("SELECT name, type FROM pragma_table_info(?1)")
            .unwrap();
        for column in statement
            .query_map([&table], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .unwrap()
        {
            let (name, kind) = column.unwrap();
            assert!(
                ["INTEGER", "TEXT", "BLOB"].contains(&kind.as_str()),
                "{table}.{name} is {kind}"
            );
            if name.ends_with("_at") {
                assert_eq!(kind, "INTEGER", "{table}.{name}");
            }
        }
    }
}

#[test]
fn a_key_name_is_unique_and_never_reused() {
    let dir = tempfile::tempdir().unwrap();
    let path = database_path(&dir);
    let database = ready(&path);
    let key = create_key(&database, "agent", 1).unwrap();
    assert!(matches!(
        create_key(&database, "agent", 2),
        Err(StorageError::KeyNameTaken)
    ));
    database
        .write(owner_batch(), Mode::Save, move |journal| {
            journal.remove_key(key)
        })
        .blocking_recv()
        .unwrap()
        .unwrap();
    assert!(matches!(
        create_key(&database, "agent", 3),
        Err(StorageError::KeyNameTaken)
    ));
    drop(database);

    let conn = raw(&path);
    let rows: i64 = conn
        .query_row(
            "SELECT count(*) FROM keys WHERE removed_at IS NOT NULL",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(rows, 1, "a removed key keeps its row");
    assert_refused(&conn, "DELETE FROM keys");
    assert_refused(&conn, "UPDATE keys SET name = 'other'");
    assert_refused(&conn, "UPDATE keys SET kind = 'sorter'");
    assert_refused(&conn, "UPDATE keys SET hash = zeroblob(32)");
    assert_refused(&conn, "UPDATE keys SET removed_at = removed_at + 1");
    assert_refused(&conn, "UPDATE keys SET removed_at = NULL");
    assert_refused(
        &conn,
        "INSERT INTO keys (name, kind, hash, created_batch_id) SELECT 'agent', 'full', zeroblob(32), id FROM batches LIMIT 1",
    );
}

#[test]
fn a_key_holds_a_known_kind_and_a_32_byte_hash() {
    let (_dir, conn) = fresh_schema();
    conn.execute_batch(
        "INSERT INTO batches (created_at, actor, operation) VALUES (1, 'owner', 'create_key')",
    )
    .unwrap();
    assert_refused(
        &conn,
        "INSERT INTO keys (name, kind, hash, created_batch_id) VALUES ('a', 'admin', zeroblob(32), 1)",
    );
    assert_refused(
        &conn,
        "INSERT INTO keys (name, kind, hash, created_batch_id) VALUES ('a', 'full', zeroblob(31), 1)",
    );
}

#[test]
fn journal_entries_are_never_updated_or_deleted() {
    let dir = tempfile::tempdir().unwrap();
    let path = database_path(&dir);
    create_key(&ready(&path), "agent", 1).unwrap();
    let conn = raw(&path);
    assert_refused(&conn, "UPDATE journal_entries SET field = 'name'");
    assert_refused(&conn, "DELETE FROM journal_entries");
    assert_refused(&conn, "DELETE FROM batches");
}

#[test]
fn a_journal_entry_names_exactly_one_record_in_its_batch_with_json_values() {
    let dir = tempfile::tempdir().unwrap();
    let path = database_path(&dir);
    create_key(&ready(&path), "agent", 1).unwrap();
    let conn = raw(&path);
    assert_refused(
        &conn,
        "INSERT INTO journal_entries (batch_id, key_id, field, new_value) VALUES (1, NULL, 'name', '\"a\"')",
    );
    assert_refused(
        &conn,
        "INSERT INTO journal_entries (batch_id, key_id, field, new_value) VALUES (999, 1, 'name', '\"a\"')",
    );
    conn.execute_batch(
        "INSERT INTO category_requests (change, name, kind, key_id, state, created_batch_id) VALUES ('create', 'Coffee', 'spending', 1, 'waiting', 1)",
    )
    .unwrap();
    assert_refused(
        &conn,
        "INSERT INTO journal_entries (batch_id, key_id, category_request_id, new_value) VALUES (1, 1, 1, '{}')",
    );
    assert_refused(
        &conn,
        "INSERT INTO journal_entries (batch_id, category_request_id, new_value) VALUES (1, 999, '{}')",
    );
    conn.execute_batch(
        "INSERT INTO journal_entries (batch_id, category_request_id, new_value) VALUES (1, 1, '{}')",
    )
    .unwrap();
    assert_refused(
        &conn,
        "INSERT INTO journal_entries (batch_id, key_id, field, new_value) VALUES (1, 999, 'name', '\"a\"')",
    );
    assert_refused(
        &conn,
        "INSERT INTO journal_entries (batch_id, key_id, field, new_value) VALUES (1, 1, 'name', 'not json')",
    );
    assert_refused(
        &conn,
        "INSERT INTO journal_entries (batch_id, key_id, field, old_value) VALUES (1, 1, 'name', 'not json')",
    );
    conn.execute_batch(
        "INSERT INTO journal_entries (batch_id, key_id, field, new_value) VALUES (1, 1, 'name', '\"a\"')",
    )
    .unwrap();

    conn.execute_batch("INSERT INTO accounts (name) VALUES ('Checking')")
        .unwrap();
    for refused in [
        "INSERT INTO journal_entries (batch_id, key_id, account_id, new_value) VALUES (1, 1, 1, '{}')",
        "INSERT INTO journal_entries (batch_id, category_request_id, account_id, new_value) VALUES (1, 1, 1, '{}')",
        "INSERT INTO journal_entries (batch_id, account_id, new_value) VALUES (1, 999, '{}')",
    ] {
        assert_refused(&conn, refused);
    }
    conn.execute_batch(
        "INSERT INTO journal_entries (batch_id, account_id, field, old_value, new_value) VALUES (1, 1, 'closed', 'false', 'true')",
    )
    .unwrap();

    conn.execute_batch(
        "INSERT INTO file_imports (account_id, file_name, format, imported_at) VALUES (1, 'march.ofx', 'ofx', 1)",
    )
    .unwrap();
    for refused in [
        "INSERT INTO journal_entries (batch_id, account_id, file_import_id, new_value) VALUES (1, 1, 1, '{}')",
        "INSERT INTO journal_entries (batch_id, file_import_id, new_value) VALUES (1, 999, '{}')",
    ] {
        assert_refused(&conn, refused);
    }
    conn.execute_batch(
        "INSERT INTO journal_entries (batch_id, file_import_id, field, old_value, new_value) VALUES (1, 1, 'excluded', 'false', 'true')",
    )
    .unwrap();
}

/// An open account with no provider, and a batch: what a file import needs.
fn import_schema() -> (TempDir, Connection) {
    let (dir, conn) = fresh_schema();
    conn.execute_batch(
        "INSERT INTO batches (created_at, actor, operation) VALUES (1, 'owner', 'import_file');
         INSERT INTO accounts (name) VALUES ('Checking');
         INSERT INTO accounts (name, closed) VALUES ('Old card', 1);",
    )
    .unwrap();
    (dir, conn)
}

#[test]
fn a_file_import_names_an_open_account_and_a_format_and_only_its_exclusion_changes() {
    let (_dir, conn) = import_schema();
    for refused in [
        "INSERT INTO file_imports (account_id, file_name, format, imported_at) VALUES (2, 'old.ofx', 'ofx', 1)",
        "INSERT INTO file_imports (account_id, file_name, format, imported_at) VALUES (9, 'gone.ofx', 'ofx', 1)",
        "INSERT INTO file_imports (account_id, file_name, format, imported_at) VALUES (1, 'march.qif', 'qif', 1)",
        "INSERT INTO file_imports (account_id, file_name, format, imported_at) VALUES (1, NULL, 'ofx', 1)",
        "INSERT INTO file_imports (account_id, file_name, format) VALUES (1, 'march.ofx', 'ofx')",
        "INSERT INTO file_imports (account_id, file_name, format, imported_at, excluded) VALUES (1, 'march.ofx', 'ofx', 1, 2)",
    ] {
        assert_refused(&conn, refused);
    }
    conn.execute_batch(
        "INSERT INTO file_imports (account_id, file_name, format, imported_at) VALUES (1, 'march.ofx', 'ofx', 1);
         INSERT INTO file_imports (account_id, file_name, format, imported_at) VALUES (1, 'april.csv', 'csv', 2);
         UPDATE file_imports SET excluded = 1 WHERE id = 1;
         UPDATE file_imports SET excluded = 0 WHERE id = 1;",
    )
    .unwrap();
    for refused in [
        "UPDATE file_imports SET account_id = 2 WHERE id = 1",
        "UPDATE file_imports SET file_name = 'other.ofx' WHERE id = 1",
        "UPDATE file_imports SET format = 'csv' WHERE id = 1",
        "UPDATE file_imports SET imported_at = 5 WHERE id = 1",
        "UPDATE file_imports SET id = 7 WHERE id = 1",
        "DELETE FROM file_imports",
    ] {
        assert_refused(&conn, refused);
    }
}

#[test]
fn a_file_link_names_its_import_with_the_bank_s_identifier_for_ofx_and_none_for_csv() {
    let (_dir, conn) = import_schema();
    conn.execute_batch(
        "INSERT INTO accounts (name) VALUES ('Savings');
         INSERT INTO file_imports (account_id, file_name, format, imported_at) VALUES (1, 'march.ofx', 'ofx', 1);
         INSERT INTO file_imports (account_id, file_name, format, imported_at) VALUES (1, 'april.csv', 'csv', 2);
         INSERT INTO transactions (account_id, amount, posted_date, description, state) VALUES (1, 500, '2026-12-01', 'A', 'posted');
         INSERT INTO transactions (account_id, amount, posted_date, description, state) VALUES (1, 600, '2026-12-01', 'B', 'posted');
         INSERT INTO transactions (account_id, amount, posted_date, description, state) VALUES (3, 700, '2026-12-01', 'C', 'posted');",
    )
    .unwrap();
    conn.execute_batch(
        "INSERT INTO transaction_links (transaction_id, file_import_id, source_identifier) VALUES (1, 1, 'F-1');
         INSERT INTO transaction_links (transaction_id, file_import_id) VALUES (1, 2);
         INSERT INTO transaction_links (transaction_id, file_import_id) VALUES (2, 2);",
    )
    .unwrap();
    for refused in [
        // An OFX link holds the bank's identifier, and a CSV link holds none.
        "INSERT INTO transaction_links (transaction_id, file_import_id) VALUES (2, 1)",
        "INSERT INTO transaction_links (transaction_id, file_import_id, source_identifier) VALUES (2, 2, 'C-1')",
        // An identifier is unique within its import, and a transaction has one link to each import.
        "INSERT INTO transaction_links (transaction_id, file_import_id, source_identifier) VALUES (2, 1, 'F-1')",
        "INSERT INTO transaction_links (transaction_id, file_import_id, source_identifier) VALUES (1, 1, 'F-2')",
        "INSERT INTO transaction_links (transaction_id, file_import_id) VALUES (1, 2)",
        // A link names one source, and a file joins only transactions of its own account.
        "INSERT INTO transaction_links (transaction_id, source_identifier) VALUES (2, 'F-3')",
        "INSERT INTO transaction_links (transaction_id, file_import_id, source_identifier) VALUES (3, 1, 'F-4')",
        "INSERT INTO transaction_links (transaction_id, file_import_id, source_identifier) VALUES (2, 9, 'F-5')",
        // A file never removes what it supplied.
        "INSERT INTO transaction_links (transaction_id, file_import_id, source_identifier, removed_at) VALUES (2, 1, 'F-6', 1)",
        "UPDATE transaction_links SET removed_at = 1 WHERE id = 1",
        "UPDATE transaction_links SET file_import_id = 2, source_identifier = NULL WHERE id = 1",
        "UPDATE transaction_links SET source_identifier = 'F-7' WHERE id = 1",
        "DELETE FROM transaction_links",
    ] {
        assert_refused(&conn, refused);
    }
}

#[test]
fn a_transaction_is_counted_only_while_a_link_to_it_is_live_and_an_excluded_import_s_links_are_not()
{
    let (_dir, conn) = import_schema();
    conn.execute_batch(
        "INSERT INTO file_imports (account_id, file_name, format, imported_at) VALUES (1, 'march.ofx', 'ofx', 1);
         INSERT INTO file_imports (account_id, file_name, format, imported_at) VALUES (1, 'april.csv', 'csv', 2);
         INSERT INTO transactions (account_id, amount, posted_date, description, state) VALUES (1, 500, '2026-12-01', 'Only March', 'posted');
         INSERT INTO transactions (account_id, amount, posted_date, description, state) VALUES (1, 600, '2026-12-02', 'Both', 'posted');
         INSERT INTO transaction_links (transaction_id, file_import_id, source_identifier) VALUES (1, 1, 'F-1');
         INSERT INTO transaction_links (transaction_id, file_import_id, source_identifier) VALUES (2, 1, 'F-2');
         INSERT INTO transaction_links (transaction_id, file_import_id) VALUES (2, 2);",
    )
    .unwrap();
    let counted = |conn: &Connection| -> Vec<i64> {
        conn.prepare("SELECT id FROM counted_transactions ORDER BY id")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    };
    assert_eq!(counted(&conn), [1, 2]);
    conn.execute_batch("UPDATE file_imports SET excluded = 1 WHERE id = 1")
        .unwrap();
    assert_eq!(counted(&conn), [2], "April still supplies the second");
    conn.execute_batch("UPDATE file_imports SET excluded = 1 WHERE id = 2")
        .unwrap();
    assert_eq!(counted(&conn), Vec::<i64>::new());
    conn.execute_batch("UPDATE file_imports SET excluded = 0 WHERE id = 1")
        .unwrap();
    assert_eq!(counted(&conn), [1, 2]);
}

#[test]
fn an_account_holds_a_name_and_whether_it_is_closed_and_is_never_deleted() {
    let (_dir, conn) = fresh_schema();
    for refused in [
        "INSERT INTO accounts (name) VALUES (NULL)",
        "INSERT INTO accounts (name, closed) VALUES ('Checking', 2)",
        "INSERT INTO accounts (name, closed) VALUES ('Checking', NULL)",
    ] {
        assert_refused(&conn, refused);
    }
    conn.execute_batch(
        "INSERT INTO accounts (name) VALUES ('Savings');
         INSERT INTO accounts (name, institution, last_four) VALUES ('Card', 'First Bank', '0042');
         UPDATE accounts SET closed = 1 WHERE id = 2;",
    )
    .unwrap();
    let accounts: Vec<(String, Option<String>, Option<String>, i64)> = conn
        .prepare("SELECT name, institution, last_four, closed FROM accounts ORDER BY id")
        .unwrap()
        .query_map([], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(
        accounts,
        [
            ("Savings".to_owned(), None, None, 0),
            (
                "Card".to_owned(),
                Some("First Bank".to_owned()),
                Some("0042".to_owned()),
                1
            ),
        ]
    );
    assert_refused(&conn, "DELETE FROM accounts");
}

#[test]
fn a_batch_names_its_actor_and_keeps_its_facts() {
    let dir = tempfile::tempdir().unwrap();
    let path = database_path(&dir);
    create_key(&ready(&path), "agent", 1).unwrap();
    let conn = raw(&path);
    for refused in [
        "INSERT INTO batches (created_at, actor, operation) VALUES (1, 'agent', 'create_key')",
        "INSERT INTO batches (created_at, actor, agent_key_id, operation) VALUES (1, 'owner', 1, 'create_key')",
        "INSERT INTO batches (created_at, actor, agent_key_id, operation) VALUES (1, 'engine', 1, 'create_key')",
        "INSERT INTO batches (created_at, actor, operation) VALUES (1, 'robot', 'create_key')",
        "INSERT INTO batches (created_at, actor, agent_key_id, operation) VALUES (1, 'agent', 999, 'create_key')",
        "UPDATE batches SET created_at = 2",
        "UPDATE batches SET operation = 'remove_key'",
        "UPDATE batches SET actor = 'engine'",
        "UPDATE batches SET undone_by_batch_id = 999",
    ] {
        assert_refused(&conn, refused);
    }
    conn.execute_batch(
        "INSERT INTO batches (created_at, actor, agent_key_id, operation) VALUES (2, 'agent', 1, 'create_key');
         UPDATE batches SET undone_by_batch_id = 2 WHERE id = 1;",
    )
    .unwrap();
    assert_refused(
        &conn,
        "UPDATE batches SET undone_by_batch_id = NULL WHERE id = 1",
    );
    assert_refused(
        &conn,
        "UPDATE batches SET undone_by_batch_id = 1 WHERE id = 1",
    );
}

#[test]
fn batch_identifiers_come_from_a_sequence_that_only_grows() {
    let dir = tempfile::tempdir().unwrap();
    let path = database_path(&dir);
    create_key(&ready(&path), "agent", 1).unwrap();
    let conn = raw(&path);
    let sequence: i64 = conn
        .query_row(
            "SELECT seq FROM sqlite_sequence WHERE name = 'batches'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(sequence, 1);
}

#[test]
fn a_category_request_holds_a_known_change_kind_and_state_and_keeps_its_facts() {
    let dir = tempfile::tempdir().unwrap();
    let path = database_path(&dir);
    create_key(&ready(&path), "agent", 1).unwrap();
    let conn = raw(&path);
    let insert = |values: &str| {
        format!(
            "INSERT INTO category_requests (change, name, kind, key_id, state, created_batch_id, answered_by, applied_batch_id) VALUES ({values})"
        )
    };
    for refused in [
        "'rename', 'Coffee', 'spending', 1, 'waiting', 1, NULL, NULL",
        "'create', '', 'spending', 1, 'waiting', 1, NULL, NULL",
        "'create', '12345678901234567890123456789012345678901', 'spending', 1, 'waiting', 1, NULL, NULL",
        "'create', 'Coffee', 'savings', 1, 'waiting', 1, NULL, NULL",
        "'create', 'Coffee', NULL, 1, 'waiting', 1, NULL, NULL",
        "'create', 'Coffee', 'spending', 999, 'waiting', 1, NULL, NULL",
        "'create', 'Coffee', 'spending', 1, 'waiting', 999, NULL, NULL",
        "'create', 'Coffee', 'spending', 1, 'held', 1, NULL, NULL",
        "'create', 'Coffee', 'spending', 1, 'waiting', 1, 'client', NULL",
        "'create', 'Coffee', 'spending', 1, 'approved', 1, NULL, NULL",
        "'create', 'Coffee', 'spending', 1, 'lapsed', 1, 'owner_command', NULL",
        "'create', 'Coffee', 'spending', 1, 'declined', 1, 'robot', NULL",
        "'create', 'Coffee', 'spending', 1, 'declined', 1, 'client', 1",
    ] {
        assert_refused(&conn, &insert(refused));
    }
    conn.execute_batch(&insert(
        "'create', 'Coffee', 'spending', 1, 'waiting', 1, NULL, NULL",
    ))
    .unwrap();
    for refused in [
        "DELETE FROM category_requests",
        "UPDATE category_requests SET name = 'Cafes'",
        "UPDATE category_requests SET kind = 'income'",
        "UPDATE category_requests SET created_batch_id = 1, name = 'Tea'",
    ] {
        assert_refused(&conn, refused);
    }
    conn.execute_batch(
        "UPDATE category_requests SET state = 'approved', answered_by = 'client', applied_batch_id = 1",
    )
    .unwrap();
    assert_refused(
        &conn,
        "UPDATE category_requests SET state = 'declined', applied_batch_id = NULL",
    );
}

#[test]
fn a_category_holds_a_known_kind_and_a_plain_name_unique_ignoring_case_and_is_never_deleted() {
    let (_dir, conn) = fresh_schema();
    let insert = |values: &str| {
        format!(
            "INSERT INTO categories (name, folded_name, kind, merged_into_category_id) VALUES ({values})"
        )
    };
    for refused in [
        "'Tea', 'tea', 'savings', NULL",
        "'Tea', 'tea', NULL, NULL",
        "NULL, 'tea', 'spending', NULL",
        "'Tea', NULL, 'spending', NULL",
        "'', '', 'spending', NULL",
        "'12345678901234567890123456789012345678901', '12345678901234567890123456789012345678901', 'spending', NULL",
        "'GROCERIES', 'groceries', 'spending', NULL",
        "'Tea', 'tea', 'spending', 999",
    ] {
        assert_refused(&conn, &insert(refused));
    }
    conn.execute_batch(&insert("'Tea', 'tea', 'spending', 1"))
        .unwrap();
    assert_refused(&conn, "DELETE FROM categories");
    assert_refused(&conn, "DELETE FROM categories WHERE name = 'Tea'");
}
