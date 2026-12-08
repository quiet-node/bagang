use super::{Outcome, SCHEMA_VERSION, STEPS, Step, run, user_version};
use crate::storage::{NewerDatabase, StorageError};
use rusqlite::Connection;
use std::path::Path;

fn database() -> (tempfile::TempDir, Connection) {
    let dir = tempfile::tempdir().unwrap();
    let conn = Connection::open(dir.path().join("test.db")).unwrap();
    conn.pragma_update(None, "foreign_keys", true).unwrap();
    (dir, conn)
}

fn foreign_keys(conn: &Connection) -> i64 {
    conn.pragma_query_value(None, "foreign_keys", |row| row.get(0))
        .unwrap()
}

fn table_exists(conn: &Connection, name: &str) -> bool {
    conn.query_row(
        "SELECT count(*) FROM sqlite_schema WHERE type = 'table' AND name = ?1",
        [name],
        |row| row.get::<_, i64>(0),
    )
    .unwrap()
        == 1
}

const PARENT_AND_CHILD: Step = Step {
    version: 1,
    sql: "CREATE TABLE parent (id INTEGER PRIMARY KEY) STRICT;
          CREATE TABLE child (parent_id INTEGER REFERENCES parent (id)) STRICT;",
};

#[test]
fn step_numbers_run_from_one_without_a_gap_and_every_step_file_is_listed() {
    let versions: Vec<u32> = STEPS.iter().map(|step| step.version).collect();
    let expected: Vec<u32> = (1..=SCHEMA_VERSION).collect();
    assert_eq!(versions, expected);

    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/storage/upgrade");
    let mut files: Vec<String> = std::fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| name.ends_with(".sql"))
        .collect();
    files.sort_by_key(|name| name.trim_end_matches(".sql").parse::<u32>().unwrap());
    let listed: Vec<String> = versions.iter().map(|v| format!("{v}.sql")).collect();
    assert_eq!(files, listed);
}

#[test]
fn a_new_database_is_brought_to_the_newest_version() {
    let (_dir, mut conn) = database();
    assert_eq!(
        run(&mut conn, STEPS).unwrap(),
        Outcome::Upgraded {
            from: 0,
            to: SCHEMA_VERSION
        }
    );
    assert_eq!(user_version(&conn).unwrap(), SCHEMA_VERSION);
    assert_eq!(foreign_keys(&conn), 1);
}

#[test]
fn a_current_database_is_left_as_it_is() {
    let (_dir, mut conn) = database();
    run(&mut conn, STEPS).unwrap();
    let cookie: i64 = conn
        .pragma_query_value(None, "schema_version", |row| row.get(0))
        .unwrap();
    assert_eq!(run(&mut conn, STEPS).unwrap(), Outcome::Current);
    let after: i64 = conn
        .pragma_query_value(None, "schema_version", |row| row.get(0))
        .unwrap();
    assert_eq!(after, cookie);
}

#[test]
fn every_pending_step_commits_together_or_not_at_all() {
    let steps = [
        Step {
            version: 1,
            sql: "CREATE TABLE a (x INTEGER) STRICT;",
        },
        Step {
            version: 2,
            sql: "CREATE TABLE b (x INTEGER) STRICT;",
        },
        Step {
            version: 3,
            sql: "CREATE TABLE b (x INTEGER) STRICT;",
        },
    ];
    let (_dir, mut conn) = database();
    assert!(run(&mut conn, &steps).is_err());
    assert_eq!(user_version(&conn).unwrap(), 0);
    assert!(!table_exists(&conn, "a"));
    assert!(!table_exists(&conn, "b"));
    assert_eq!(foreign_keys(&conn), 1);

    run(&mut conn, &steps[..1]).unwrap();
    assert!(run(&mut conn, &steps).is_err());
    assert_eq!(user_version(&conn).unwrap(), 1);
    assert!(table_exists(&conn, "a"));
    assert!(!table_exists(&conn, "b"));
}

#[test]
fn only_the_steps_above_the_current_version_run() {
    let steps = [
        Step {
            version: 1,
            sql: "CREATE TABLE a (x INTEGER) STRICT;",
        },
        Step {
            version: 2,
            sql: "CREATE TABLE b (x INTEGER) STRICT;",
        },
    ];
    let (_dir, mut conn) = database();
    run(&mut conn, &steps[..1]).unwrap();
    assert_eq!(
        run(&mut conn, &steps).unwrap(),
        Outcome::Upgraded { from: 1, to: 2 }
    );
    assert!(table_exists(&conn, "b"));
}

#[test]
fn foreign_key_checks_are_off_while_the_steps_run() {
    let steps = [
        PARENT_AND_CHILD,
        Step {
            version: 2,
            sql: "INSERT INTO child (parent_id) VALUES (7);
                  INSERT INTO parent (id) VALUES (7);",
        },
    ];
    let (_dir, mut conn) = database();
    assert_eq!(
        run(&mut conn, &steps).unwrap(),
        Outcome::Upgraded { from: 0, to: 2 }
    );
    assert_eq!(foreign_keys(&conn), 1);
}

#[test]
fn a_foreign_key_violation_cancels_the_upgrade() {
    let steps = [
        PARENT_AND_CHILD,
        Step {
            version: 2,
            sql: "INSERT INTO child (parent_id) VALUES (7);",
        },
    ];
    let (_dir, mut conn) = database();
    assert!(matches!(
        run(&mut conn, &steps),
        Err(StorageError::UpgradeViolation { version: 2 })
    ));
    assert_eq!(user_version(&conn).unwrap(), 0);
    assert!(!table_exists(&conn, "child"));
    assert_eq!(foreign_keys(&conn), 1);
}

#[test]
fn a_newer_database_is_found_inside_the_transaction_and_left_as_it_was() {
    let (_dir, mut conn) = database();
    conn.pragma_update(None, "user_version", 9).unwrap();
    assert_eq!(
        run(&mut conn, STEPS).unwrap(),
        Outcome::Newer(NewerDatabase {
            found: 9,
            known: SCHEMA_VERSION
        })
    );
    assert_eq!(user_version(&conn).unwrap(), 9);
    assert!(!table_exists(&conn, "keys"));
    assert_eq!(foreign_keys(&conn), 1);
}
