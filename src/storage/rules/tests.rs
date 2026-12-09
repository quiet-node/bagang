use crate::storage::testing::{add_rule, rules, undo_rule};
use crate::storage::{DATABASE_FILE, Opened, open};
use rusqlite::Connection;

fn refused(conn: &Connection, sql: &str) {
    assert!(conn.execute_batch(sql).is_err(), "accepted: {sql}");
}

fn schema() -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(DATABASE_FILE);
    let Opened::Ready(database) = open(&path).unwrap() else {
        panic!("a new database is never newer");
    };
    drop(database);
    (dir, path)
}

#[test]
fn two_rules_in_force_never_hold_the_same_text_and_an_undone_one_frees_it() {
    let (_dir, path) = schema();
    let first = add_rule(&path, "Starbucks", 2);
    let conn = Connection::open(&path).unwrap();
    refused(
        &conn,
        "INSERT INTO rules (text, folded_text, category_id, created_batch_id) VALUES ('STARBUCKS', 'starbucks', 1, 1)",
    );
    undo_rule(&path, first);
    let second = add_rule(&path, "STARBUCKS", 1);
    let stored = rules(&path);
    assert_eq!(
        stored
            .iter()
            .map(|rule| (rule.id, rule.folded_text.as_str(), rule.in_force))
            .collect::<Vec<_>>(),
        [(first, "starbucks", false), (second, "starbucks", true)]
    );
}

#[test]
fn a_rule_is_kept_with_its_text_and_batch_and_its_undo_is_recorded_once() {
    let (_dir, path) = schema();
    let rule = add_rule(&path, "Starbucks", 2);
    let conn = Connection::open(&path).unwrap();
    refused(&conn, "DELETE FROM rules");
    refused(&conn, "UPDATE rules SET text = 'Costa'");
    refused(&conn, "UPDATE rules SET folded_text = 'costa'");
    refused(&conn, "UPDATE rules SET created_batch_id = 2");
    refused(
        &conn,
        "INSERT INTO rules (text, folded_text, category_id, created_batch_id) VALUES ('ab', 'ab', 1, 1)",
    );
    conn.execute_batch("UPDATE rules SET category_id = 1")
        .unwrap();
    undo_rule(&path, rule);
    refused(&conn, "UPDATE rules SET undone_by_batch_id = NULL");
    refused(&conn, "UPDATE rules SET undone_by_batch_id = 1");
}
