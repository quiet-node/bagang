use super::{Outcome, SCHEMA_VERSION, STEPS, Step, run, user_version};
use crate::storage::testing::marked_folder;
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
    let newer = SCHEMA_VERSION + 1;
    conn.pragma_update(None, "user_version", newer).unwrap();
    assert_eq!(
        run(&mut conn, STEPS).unwrap(),
        Outcome::Newer(NewerDatabase {
            found: newer,
            known: SCHEMA_VERSION
        })
    );
    assert_eq!(user_version(&conn).unwrap(), newer);
    assert!(!table_exists(&conn, "keys"));
    assert_eq!(foreign_keys(&conn), 1);
}

#[test]
fn a_later_step_adds_a_kind_of_record_to_the_journal_without_rebuilding_it() {
    let later = Step {
        version: SCHEMA_VERSION + 1,
        sql: "CREATE TABLE things (id INTEGER PRIMARY KEY) STRICT;
              ALTER TABLE journal_entries ADD COLUMN thing_id INTEGER REFERENCES things (id);
              DROP TRIGGER journal_entries_name_one_record;
              CREATE TRIGGER journal_entries_name_one_record
              BEFORE INSERT ON journal_entries
              WHEN (NEW.key_id IS NOT NULL) + (NEW.thing_id IS NOT NULL) <> 1
              BEGIN
                  SELECT RAISE(ABORT, 'a journal entry names exactly one record');
              END;",
    };
    let (_dir, mut conn) = database();
    run(&mut conn, STEPS).unwrap();
    conn.execute_batch(
        "INSERT INTO batches (created_at, actor, operation) VALUES (1, 'owner', 'create_key');
         INSERT INTO keys (name, kind, hash, created_batch_id) VALUES ('agent', 'full', zeroblob(32), 1);
         INSERT INTO journal_entries (batch_id, key_id, new_value) VALUES (1, 1, '{}');",
    )
    .unwrap();
    let steps: Vec<Step> = STEPS
        .iter()
        .map(|step| Step {
            version: step.version,
            sql: step.sql,
        })
        .chain([later])
        .collect();
    assert_eq!(
        run(&mut conn, &steps).unwrap(),
        Outcome::Upgraded {
            from: SCHEMA_VERSION,
            to: SCHEMA_VERSION + 1
        }
    );
    let kept: i64 = conn
        .query_row(
            "SELECT count(*) FROM journal_entries WHERE key_id = 1",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(kept, 1);
    conn.execute_batch(
        "INSERT INTO things (id) VALUES (1);
         INSERT INTO journal_entries (batch_id, thing_id, new_value) VALUES (1, 1, '{}');",
    )
    .unwrap();
    for refused in [
        "INSERT INTO journal_entries (batch_id, key_id, thing_id, new_value) VALUES (1, 1, 1, '{}')",
        "INSERT INTO journal_entries (batch_id, new_value) VALUES (1, '{}')",
        "INSERT INTO journal_entries (batch_id, thing_id, new_value) VALUES (1, 2, '{}')",
    ] {
        assert!(conn.execute_batch(refused).is_err(), "{refused}");
    }
}

/// Step 4 joins an account to its provider connection (ADR-0023 decision 1) with nullable columns added by `ALTER TABLE`, so the accounts table of step 2 is never rebuilt and an account with no provider keeps its row.
#[test]
fn step_4_joins_accounts_to_provider_connections_without_rebuilding_the_table() {
    let before: Vec<Step> = STEPS
        .iter()
        .filter(|step| step.version < 4)
        .map(|step| Step {
            version: step.version,
            sql: step.sql,
        })
        .collect();
    let (_dir, mut conn) = database();
    run(&mut conn, &before).unwrap();
    conn.execute_batch("INSERT INTO accounts (name) VALUES ('Imported')")
        .unwrap();
    assert_eq!(
        run(&mut conn, STEPS).unwrap(),
        Outcome::Upgraded {
            from: 3,
            to: SCHEMA_VERSION
        }
    );
    let (name, connection): (String, Option<i64>) = conn
        .query_row(
            "SELECT name, provider_connection_id FROM accounts WHERE id = 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!((name.as_str(), connection), ("Imported", None));
    conn.execute_batch(
        "INSERT INTO batches (id, created_at, actor, operation) VALUES (1, 1, 'owner', 'connect_bank');
         INSERT INTO provider_connections (id, environment, provider_item, access_token, created_batch_id)
             VALUES (1, 'sandbox', 'item-1', 'token', 1);
         INSERT INTO accounts (name, provider_connection_id, provider_account) VALUES ('Checking', 1, 'acc-1');",
    )
    .unwrap();
    for refused in [
        "INSERT INTO accounts (name, provider_connection_id, provider_account) VALUES ('Other', 2, 'acc-2')",
        "INSERT INTO accounts (name, provider_connection_id, provider_account) VALUES ('Again', 1, 'acc-1')",
        "INSERT INTO accounts (name, provider_connection_id) VALUES ('Half', 1)",
        "INSERT INTO accounts (name, provider_account) VALUES ('Half', 'acc-3')",
    ] {
        assert!(conn.execute_batch(refused).is_err(), "{refused}");
    }
}

#[test]
fn the_rules_step_keeps_a_classified_transaction_counted_and_out_of_the_queue() {
    let (_dir, mut conn) = database();
    let rules_step = STEPS
        .iter()
        .position(|step| step.sql.contains("CREATE TABLE rules"))
        .unwrap();
    run(&mut conn, &STEPS[..rules_step]).unwrap();
    conn.execute_batch(
        "INSERT INTO batches (created_at, actor, operation) VALUES (1, 'owner', 'connect_bank');
         INSERT INTO provider_connections (environment, provider_item, access_token, created_batch_id)
             VALUES ('sandbox', 'item-1', 'token', 1);
         INSERT INTO accounts (name, provider_connection_id, provider_account) VALUES ('Checking', 1, 'a-1');
         INSERT INTO transactions (account_id, amount, posted_date, description, state) VALUES (1, 500, '2026-12-01', 'SHOP', 'posted');
         INSERT INTO transactions (account_id, amount, posted_date, description, state) VALUES (1, 700, '2026-12-02', 'CAFE', 'posted');
         INSERT INTO transaction_links (transaction_id, provider_connection_id, source_identifier) VALUES (1, 1, 't-1');
         INSERT INTO transaction_links (transaction_id, provider_connection_id, source_identifier) VALUES (2, 1, 't-2');
         UPDATE transactions SET category_id = 1, category_set_by_batch_id = 1 WHERE id = 1;",
    )
    .unwrap();
    run(&mut conn, STEPS).unwrap();
    let row: (Option<i64>, Option<i64>, Option<i64>) = conn
        .query_row(
            "SELECT category_id, category_set_by_batch_id, category_set_by_rule_id FROM transactions WHERE id = 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!(row, (Some(1), Some(1), None));
    let ids = |sql: &str| -> Vec<i64> {
        let mut statement = conn.prepare(sql).unwrap();
        statement
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    };
    assert_eq!(
        ids("SELECT id FROM counted_transactions ORDER BY id"),
        [1, 2]
    );
    assert_eq!(ids("SELECT id FROM work_queue ORDER BY id"), [2]);
    conn.execute_batch("UPDATE transactions SET amount = 510 WHERE id = 1")
        .unwrap();
}

/// Step 5 adds file imports as a second kind of source without rebuilding `transaction_links`: a transaction a provider supplied keeps its link and stays counted.
#[test]
fn step_5_adds_file_imports_and_a_provider_s_transaction_stays_counted() {
    let before: Vec<Step> = STEPS
        .iter()
        .filter(|step| step.version < 5)
        .map(|step| Step {
            version: step.version,
            sql: step.sql,
        })
        .collect();
    let (_dir, mut conn) = database();
    run(&mut conn, &before).unwrap();
    conn.execute_batch(
        "INSERT INTO batches (id, created_at, actor, operation) VALUES (1, 1, 'owner', 'connect_bank');
         INSERT INTO provider_connections (id, environment, provider_item, access_token, created_batch_id)
             VALUES (1, 'sandbox', 'item-1', 'token', 1);
         INSERT INTO accounts (name, provider_connection_id, provider_account) VALUES ('Checking', 1, 'acc-1');
         INSERT INTO transactions (account_id, amount, posted_date, description, state) VALUES (1, 500, '2026-12-01', 'A', 'posted');
         INSERT INTO transaction_links (transaction_id, provider_connection_id, source_identifier) VALUES (1, 1, 't-1');",
    )
    .unwrap();
    assert_eq!(
        run(&mut conn, STEPS).unwrap(),
        Outcome::Upgraded {
            from: 4,
            to: SCHEMA_VERSION
        }
    );
    let counted: i64 = conn
        .query_row("SELECT count(*) FROM counted_transactions", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(counted, 1);
    conn.execute_batch(
        "INSERT INTO file_imports (account_id, file_name, format, imported_at) VALUES (1, 'march.ofx', 'ofx', 2);
         INSERT INTO transaction_links (transaction_id, file_import_id, source_identifier) VALUES (1, 1, 'F-1');",
    )
    .unwrap();
}

#[test]
fn step_8_indexes_transactions_for_matching_across_sources_and_keeps_every_row() {
    let before: Vec<Step> = STEPS
        .iter()
        .filter(|step| step.version < 8)
        .map(|step| Step {
            version: step.version,
            sql: step.sql,
        })
        .collect();
    let (_dir, mut conn) = database();
    run(&mut conn, &before).unwrap();
    conn.execute_batch(
        "INSERT INTO accounts (name) VALUES ('Checking');
         INSERT INTO transactions (account_id, amount, posted_date, description, state) VALUES (1, 500, '2026-12-01', 'A', 'posted');",
    )
    .unwrap();
    assert_eq!(
        run(&mut conn, STEPS).unwrap(),
        Outcome::Upgraded {
            from: 7,
            to: SCHEMA_VERSION
        }
    );
    let columns: Vec<String> = conn
        .prepare("SELECT name FROM pragma_index_info('transactions_by_match') ORDER BY seqno")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(columns, ["account_id", "posted_date", "amount"]);
    let kept: i64 = conn
        .query_row("SELECT count(*) FROM transactions", [], |row| row.get(0))
        .unwrap();
    assert_eq!(kept, 1);
}

fn before_step(version: u32) -> Vec<Step> {
    STEPS
        .iter()
        .filter(|step| step.version < version)
        .map(|step| Step {
            version: step.version,
            sql: step.sql,
        })
        .collect()
}

/// Step 9 writes each rule's matching form as the engine now folds it: a capital sharp S folds to "ss", as its lower-case spelling already did (issue #133).
#[test]
fn step_9_refolds_the_matching_form_of_rules_that_hold_a_capital_sharp_s() {
    let (_dir, mut conn) = database();
    run(&mut conn, &before_step(9)).unwrap();
    let prior = user_version(&conn).unwrap();
    conn.execute_batch(
        "INSERT INTO batches (id, created_at, actor, operation) VALUES (1, 1, 'owner', 'classify');
         INSERT INTO batches (id, created_at, actor, operation) VALUES (2, 2, 'owner', 'undo');
         INSERT INTO rules (text, folded_text, category_id, created_batch_id) VALUES ('STRA\u{1e9e}E', 'stra\u{df}e', 1, 1);
         INSERT INTO rules (text, folded_text, category_id, created_batch_id) VALUES ('Cafe  Roma', 'cafe roma', 1, 1);
         INSERT INTO rules (text, folded_text, category_id, created_batch_id, undone_by_batch_id) VALUES ('B\u{c4}\u{1e9e}', 'b\u{e4}\u{df}', 1, 1, 2);",
    )
    .unwrap();
    assert_eq!(
        run(&mut conn, STEPS).unwrap(),
        Outcome::Upgraded {
            from: prior,
            to: SCHEMA_VERSION
        }
    );
    let mut statement = conn
        .prepare("SELECT text, folded_text FROM rules ORDER BY id")
        .unwrap();
    let rows: Vec<(String, String)> = statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    let folded: Vec<&str> = rows.iter().map(|(_, folded)| folded.as_str()).collect();
    assert_eq!(folded, ["strasse", "cafe roma", "b\u{e4}ss"]);
    for (text, folded) in &rows {
        assert_eq!(
            crate::bank_text::RuleText::stored(text.clone()).folded(),
            folded
        );
    }
    assert!(
        conn.execute_batch("UPDATE rules SET folded_text = 'other' WHERE id = 2")
            .is_err()
    );
    assert!(
        conn.execute_batch(
            "INSERT INTO rules (text, folded_text, category_id, created_batch_id) VALUES ('STRASSE', 'strasse', 1, 1)"
        )
        .is_err()
    );
}

/// Two rules in force whose matching forms become equal stop the upgrade, and the database stays as it was.
#[test]
fn step_9_cancels_the_upgrade_when_two_rules_in_force_would_share_a_matching_form() {
    let (_dir, mut conn) = database();
    run(&mut conn, &before_step(9)).unwrap();
    let prior = user_version(&conn).unwrap();
    conn.execute_batch(
        "INSERT INTO batches (id, created_at, actor, operation) VALUES (1, 1, 'owner', 'classify');
         INSERT INTO rules (text, folded_text, category_id, created_batch_id) VALUES ('STRA\u{1e9e}E', 'stra\u{df}e', 1, 1);
         INSERT INTO rules (text, folded_text, category_id, created_batch_id) VALUES ('strasse', 'strasse', 1, 1);",
    )
    .unwrap();
    assert!(run(&mut conn, STEPS).is_err());
    assert_eq!(user_version(&conn).unwrap(), prior);
    let folded: String = conn
        .query_row("SELECT folded_text FROM rules WHERE id = 1", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(folded, "stra\u{df}e");
}

/// Step 12 makes a provider link unique among the links not removed, and indexes links by their transaction (issue #144).
#[test]
fn step_12_indexes_links_by_transaction_and_keeps_each_link_unique_among_those_not_ended() {
    let (_dir, mut conn) = database();
    run(&mut conn, &before_step(12)).unwrap();
    conn.execute_batch(
        "INSERT INTO accounts (name) VALUES ('Checking');
         INSERT INTO transactions (account_id, amount, posted_date, description, state) VALUES (1, 500, '2026-12-01', 'A', 'posted');
         INSERT INTO batches (id, created_at, actor, operation) VALUES (1, 1, 'owner', 'connect_bank');
         INSERT INTO provider_connections (id, environment, provider_item, access_token, created_batch_id)
             VALUES (1, 'sandbox', 'item-1', 'token', 1);
         INSERT INTO transaction_links (transaction_id, provider_connection_id, source_identifier, removed_at) VALUES (1, 1, 't-1', 5);",
    )
    .unwrap();
    run(&mut conn, &before_step(13)).unwrap();
    let columns: Vec<String> = conn
        .prepare(
            "SELECT name FROM pragma_index_info('transaction_links_by_transaction') ORDER BY seqno",
        )
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(columns, ["transaction_id"]);
    conn.execute(
        "INSERT INTO transaction_links (transaction_id, provider_connection_id, source_identifier) VALUES (1, 1, 't-1')",
        [],
    )
    .unwrap();
    assert!(
        conn.execute(
            "INSERT INTO transaction_links (transaction_id, provider_connection_id, source_identifier) VALUES (1, 1, 't-2')",
            [],
        )
        .is_err()
    );
    let kept: i64 = conn
        .query_row("SELECT count(*) FROM transaction_links", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(kept, 2);
}

/// Step 10 lets the journal name a category, so an approved category request journals the category it creates. Entries written before it are kept, and an entry still names exactly one record.
#[test]
fn step_10_lets_the_journal_name_a_category_and_keeps_every_entry() {
    let before: Vec<Step> = STEPS
        .iter()
        .filter(|step| step.version < 10)
        .map(|step| Step {
            version: step.version,
            sql: step.sql,
        })
        .collect();
    let (_dir, mut conn) = database();
    run(&mut conn, &before).unwrap();
    conn.execute_batch(
        "INSERT INTO batches (id, created_at, actor, operation) VALUES (1, 1, 'owner', 'create_key');
         INSERT INTO keys (id, name, kind, hash, created_batch_id) VALUES (1, 'agent', 'full', zeroblob(32), 1);
         INSERT INTO journal_entries (batch_id, key_id, new_value) VALUES (1, 1, '{}');",
    )
    .unwrap();
    assert_eq!(
        run(&mut conn, STEPS).unwrap(),
        Outcome::Upgraded {
            from: 9,
            to: SCHEMA_VERSION
        }
    );
    let kept: i64 = conn
        .query_row(
            "SELECT count(*) FROM journal_entries WHERE key_id = 1",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(kept, 1);
    conn.execute_batch(
        "INSERT INTO journal_entries (batch_id, category_id, new_value) VALUES (1, 1, '{}');",
    )
    .unwrap();
    for refused in [
        "INSERT INTO journal_entries (batch_id, key_id, category_id, new_value) VALUES (1, 1, 1, '{}')",
        "INSERT INTO journal_entries (batch_id, rule_id, category_id, new_value) VALUES (1, 1, 1, '{}')",
        "INSERT INTO journal_entries (batch_id, category_id, new_value) VALUES (1, 999, '{}')",
    ] {
        assert!(conn.execute_batch(refused).is_err(), "{refused}");
    }
}

/// The fold that steps 3 to 10 stored: the whole name in upper case, then in lower case.
fn earlier_fold(name: &str) -> String {
    name.to_uppercase().to_lowercase()
}

fn insert_category(conn: &Connection, name: &str) {
    conn.execute(
        "INSERT INTO categories (name, folded_name, kind) VALUES (?1, ?2, 'spending')",
        rusqlite::params![name, earlier_fold(name)],
    )
    .unwrap();
}

/// Step 11 writes each category's folded name as the engine now folds it: a capital sharp S folds to "ss", and a final sigma to σ (issue #140).
#[test]
fn step_11_refolds_the_folded_name_of_every_category() {
    let (_dir, mut conn) = database();
    run(&mut conn, &before_step(11)).unwrap();
    let prior = user_version(&conn).unwrap();
    for name in ["Stra\u{1e9e}e", "ΟΔΟΣ ΔΥΟ", "Café"] {
        insert_category(&conn, name);
    }
    assert_eq!(
        run(&mut conn, STEPS).unwrap(),
        Outcome::Upgraded {
            from: prior,
            to: SCHEMA_VERSION
        }
    );
    let mut statement = conn
        .prepare("SELECT name, folded_name FROM categories ORDER BY id")
        .unwrap();
    let rows: Vec<(String, String)> = statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert!(rows.contains(&("Stra\u{1e9e}e".to_owned(), "strasse".to_owned())));
    assert!(rows.contains(&("ΟΔΟΣ ΔΥΟ".to_owned(), "οδοσ δυο".to_owned())));
    assert!(rows.contains(&("Café".to_owned(), "café".to_owned())));
    for (name, folded) in &rows {
        assert_eq!(&crate::storage::categories::fold(name), folded, "{name:?}");
    }
}

/// Each character in the names the step 11 tests fold: alone and after a cased letter, then next to a sigma.
fn names_around(c: char) -> [String; 4] {
    [
        c.to_string(),
        format!("Α{c}"),
        format!("Α{c}Σ"),
        format!("ΑΣ{c}"),
    ]
}

/// The characters whose earlier fold differs from the current fold in a name without a sigma: the ones step 11 rewrites.
const REFOLDED: [char; 4] = ['Σ', 'ς', 'σ', '\u{1e9e}'];

/// For every character, alone and around a sigma, replacing ß with ss and ς with σ in the earlier fold gives the current fold, and only the characters in `REFOLDED` fold differently in a name without a sigma.
#[test]
fn replacing_sharp_s_and_final_sigma_turns_every_earlier_fold_into_the_current_fold() {
    let mut refolded_characters = Vec::new();
    for c in (0..=0x10_ffff_u32).filter_map(char::from_u32) {
        for (i, name) in names_around(c).iter().enumerate() {
            let earlier = earlier_fold(name);
            let current = crate::storage::categories::fold(name);
            if earlier == current {
                continue;
            }
            if i < 2 && refolded_characters.last() != Some(&c) {
                refolded_characters.push(c);
            }
            let refolded = earlier.replace('ß', "ss").replace('ς', "σ");
            assert_eq!(refolded, current, "{name:?}");
        }
    }
    assert_eq!(refolded_characters, REFOLDED);
}

/// Step 11 turns what the earlier fold stored into the current fold for each character it rewrites, and leaves other names as they were.
#[test]
fn step_11_turns_every_earlier_fold_into_the_current_fold() {
    let (_dir, mut conn) = database();
    conn.execute_batch(
        "CREATE TABLE categories (name TEXT NOT NULL, folded_name TEXT NOT NULL) STRICT;",
    )
    .unwrap();
    let tx = conn.transaction().unwrap();
    let controls = ['a', 'Z', '7', ' ', 'ß', '\u{130}', '\u{fb00}', 'É'];
    {
        let mut insert = tx
            .prepare("INSERT INTO categories (name, folded_name) VALUES (?1, ?2)")
            .unwrap();
        for c in REFOLDED.into_iter().chain(controls) {
            for name in names_around(c) {
                insert.execute([&name, &earlier_fold(&name)]).unwrap();
            }
        }
    }
    let step = STEPS.iter().find(|step| step.version == 11).unwrap();
    tx.execute_batch(step.sql).unwrap();
    let mut statement = tx
        .prepare("SELECT name, folded_name FROM categories")
        .unwrap();
    let mut rows = statement.query([]).unwrap();
    while let Some(row) = rows.next().unwrap() {
        let name: String = row.get(0).unwrap();
        let folded: String = row.get(1).unwrap();
        assert_eq!(folded, crate::storage::categories::fold(&name), "{name:?}");
    }
}

/// Two categories whose folded names become equal stop the upgrade, and the database stays as it was.
#[test]
fn step_11_cancels_the_upgrade_when_two_categories_would_share_a_folded_name() {
    let (_dir, mut conn) = database();
    run(&mut conn, &before_step(11)).unwrap();
    let prior = user_version(&conn).unwrap();
    for name in ["Stra\u{1e9e}e", "Strasse"] {
        insert_category(&conn, name);
    }
    assert!(run(&mut conn, STEPS).is_err());
    assert_eq!(user_version(&conn).unwrap(), prior);
    let folded: String = conn
        .query_row(
            "SELECT folded_name FROM categories WHERE name = ?1",
            ["Stra\u{1e9e}e"],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(folded, "stra\u{df}e");
}

/// The identifiers `sql` answers.
fn ids(conn: &Connection, sql: &str) -> Vec<i64> {
    let mut statement = conn.prepare(sql).unwrap();
    statement
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

/// Step 13 writes the counted predicate's shared part once, as `live_transactions`, and builds the counted set and the overview's pending set on it: the counted set holds the same transactions as before, and the two sets share none.
#[test]
fn step_13_keeps_the_counted_set_and_reads_the_pending_line_from_the_same_predicate() {
    let (_dir, mut conn) = database();
    run(&mut conn, &before_step(13)).unwrap();
    // 1 posted and live; 2 a duplicate of 1; 3 pending and live; 4 posted, its only link removed; 5 posted, its only link from an excluded import; 6 posted, its provider link removed and a file link live; 7 pending and a duplicate of 3; 8 pending, its only link removed.
    conn.execute_batch(
        "INSERT INTO batches (id, created_at, actor, operation) VALUES (1, 1, 'owner', 'connect_bank');
         INSERT INTO provider_connections (id, environment, provider_item, access_token, created_batch_id)
             VALUES (1, 'sandbox', 'item-1', 'token', 1);
         INSERT INTO accounts (id, name, provider_connection_id, provider_account) VALUES (1, 'Checking', 1, 'acc-1');
         INSERT INTO file_imports (id, account_id, file_name, format, imported_at) VALUES (1, 1, 'a.ofx', 'ofx', 2);
         INSERT INTO file_imports (id, account_id, file_name, format, imported_at, excluded) VALUES (2, 1, 'b.ofx', 'ofx', 2, 1);
         INSERT INTO transactions (id, account_id, amount, posted_date, description, state) VALUES
             (1, 1, 100, '2026-12-01', 'A', 'posted'),
             (2, 1, 100, '2026-12-01', 'A', 'posted'),
             (3, 1, 300, '2026-12-01', 'C', 'pending'),
             (4, 1, 400, '2026-12-01', 'D', 'posted'),
             (5, 1, 500, '2026-12-01', 'E', 'posted'),
             (6, 1, 600, '2026-12-01', 'F', 'posted'),
             (7, 1, 300, '2026-12-01', 'C', 'pending'),
             (8, 1, 800, '2026-12-01', 'H', 'pending');
         UPDATE transactions SET duplicate_of_id = 1 WHERE id = 2;
         UPDATE transactions SET duplicate_of_id = 3 WHERE id = 7;
         INSERT INTO transaction_links (transaction_id, provider_connection_id, source_identifier, removed_at) VALUES
             (1, 1, 't-1', NULL), (2, 1, 't-2', NULL), (3, 1, 't-3', NULL), (4, 1, 't-4', 5),
             (6, 1, 't-6', 5), (7, 1, 't-7', NULL), (8, 1, 't-8', 5);
         INSERT INTO transaction_links (transaction_id, file_import_id, source_identifier) VALUES
             (5, 2, 'F-5'), (6, 1, 'F-6');",
    )
    .unwrap();
    let before = ids(&conn, "SELECT id FROM counted_transactions ORDER BY id");
    assert_eq!(before, [1, 6]);
    run(&mut conn, &before_step(14)).unwrap();
    assert_eq!(
        ids(&conn, "SELECT id FROM counted_transactions ORDER BY id"),
        before
    );
    assert_eq!(
        ids(
            &conn,
            "SELECT id FROM live_pending_transactions ORDER BY id"
        ),
        [3]
    );
    assert_eq!(
        ids(&conn, "SELECT id FROM live_transactions ORDER BY id"),
        [1, 3, 6]
    );
    assert_eq!(
        ids(
            &conn,
            "SELECT id FROM counted_transactions JOIN live_pending_transactions USING (id)"
        ),
        Vec::<i64>::new()
    );
}

/// Every category request's row, in the order made: its identifier, change, categories, name, kind, state, and the batch that applied it.
type RequestRow = (
    i64,
    String,
    Option<i64>,
    Option<i64>,
    Option<String>,
    Option<String>,
    String,
    Option<i64>,
);

fn request_rows(conn: &Connection) -> Vec<RequestRow> {
    conn.prepare(
        "SELECT id, change, category_id, into_category_id, name, kind, state, applied_batch_id
         FROM category_requests ORDER BY id",
    )
    .unwrap()
    .query_map([], |row| {
        Ok((
            row.get(0)?,
            row.get(1)?,
            row.get(2)?,
            row.get(3)?,
            row.get(4)?,
            row.get(5)?,
            row.get(6)?,
            row.get(7)?,
        ))
    })
    .unwrap()
    .collect::<Result<_, _>>()
    .unwrap()
}

/// Step 14 lets a category request rename or merge a category or change its kind (ADR-0023 decision 11). The table is rebuilt, because its checks cannot be widened in place: every request keeps its identifier and facts, the journal still names it, and a request still keeps its facts and is never deleted.
#[test]
fn step_14_holds_rename_merge_and_change_of_kind_requests_and_keeps_every_request() {
    let (_dir, mut conn) = database();
    run(&mut conn, &before_step(14)).unwrap();
    let prior = user_version(&conn).unwrap();
    conn.execute_batch(
        "INSERT INTO batches (id, created_at, actor, operation) VALUES (1, 1, 'owner', 'create_key');
         INSERT INTO keys (id, name, kind, hash, created_batch_id) VALUES (1, 'agent', 'full', zeroblob(32), 1);
         INSERT INTO batches (id, created_at, actor, agent_key_id, operation) VALUES (2, 2, 'agent', 1, 'edit_categories');
         INSERT INTO category_requests (id, change, name, kind, key_id, state, created_batch_id) VALUES (4, 'create', 'Coffee', 'spending', 1, 'waiting', 2);
         INSERT INTO journal_entries (batch_id, category_request_id, new_value) VALUES (2, 4, '{}');
         INSERT INTO batches (id, created_at, actor, agent_key_id, operation) VALUES (3, 3, 'agent', 1, 'edit_categories');
         INSERT INTO category_requests (id, change, name, kind, key_id, state, created_batch_id) VALUES (7, 'create', 'Rent', 'spending', 1, 'waiting', 3);
         INSERT INTO batches (id, created_at, actor, operation) VALUES (4, 4, 'owner', 'approve_category_request');
         UPDATE category_requests SET state = 'approved', answered_by = 'owner_command', applied_batch_id = 4 WHERE id = 7;
         INSERT INTO journal_entries (batch_id, category_request_id, field, old_value, new_value) VALUES (4, 7, 'state', '\"waiting\"', '\"approved\"');",
    )
    .unwrap();
    assert_eq!(
        run(&mut conn, STEPS).unwrap(),
        Outcome::Upgraded {
            from: prior,
            to: SCHEMA_VERSION
        }
    );
    assert_eq!(
        request_rows(&conn),
        [
            (
                4,
                "create".to_owned(),
                None,
                None,
                Some("Coffee".to_owned()),
                Some("spending".to_owned()),
                "waiting".to_owned(),
                None
            ),
            (
                7,
                "create".to_owned(),
                None,
                None,
                Some("Rent".to_owned()),
                Some("spending".to_owned()),
                "approved".to_owned(),
                Some(4)
            ),
        ]
    );
    let named: Vec<i64> = conn
        .prepare("SELECT category_request_id FROM journal_entries WHERE category_request_id IS NOT NULL ORDER BY id")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(named, [4, 7]);

    conn.execute_batch(
        "INSERT INTO category_requests (change, category_id, name, key_id, state, created_batch_id) VALUES ('rename', 1, 'Food', 1, 'waiting', 2);
         INSERT INTO category_requests (change, category_id, into_category_id, key_id, state, created_batch_id) VALUES ('merge', 2, 1, 1, 'waiting', 2);
         INSERT INTO category_requests (change, category_id, kind, key_id, state, created_batch_id) VALUES ('change_kind', 16, 'transfer', 1, 'waiting', 2);",
    )
    .unwrap();
    for refused in [
        "INSERT INTO category_requests (change, name, key_id, state, created_batch_id) VALUES ('create', 'Tea', 1, 'waiting', 2)",
        "INSERT INTO category_requests (change, category_id, name, kind, key_id, state, created_batch_id) VALUES ('create', 1, 'Tea', 'spending', 1, 'waiting', 2)",
        "INSERT INTO category_requests (change, name, key_id, state, created_batch_id) VALUES ('rename', 'Food', 1, 'waiting', 2)",
        "INSERT INTO category_requests (change, category_id, key_id, state, created_batch_id) VALUES ('rename', 1, 1, 'waiting', 2)",
        "INSERT INTO category_requests (change, category_id, name, kind, key_id, state, created_batch_id) VALUES ('rename', 1, 'Food', 'income', 1, 'waiting', 2)",
        "INSERT INTO category_requests (change, category_id, key_id, state, created_batch_id) VALUES ('merge', 2, 1, 'waiting', 2)",
        "INSERT INTO category_requests (change, category_id, into_category_id, key_id, state, created_batch_id) VALUES ('merge', 2, 2, 1, 'waiting', 2)",
        "INSERT INTO category_requests (change, category_id, into_category_id, name, key_id, state, created_batch_id) VALUES ('merge', 2, 1, 'Food', 1, 'waiting', 2)",
        "INSERT INTO category_requests (change, category_id, key_id, state, created_batch_id) VALUES ('change_kind', 16, 1, 'waiting', 2)",
        "INSERT INTO category_requests (change, category_id, kind, key_id, state, created_batch_id) VALUES ('change_kind', 16, 'savings', 1, 'waiting', 2)",
        "INSERT INTO category_requests (change, category_id, into_category_id, kind, key_id, state, created_batch_id) VALUES ('change_kind', 16, 1, 'transfer', 1, 'waiting', 2)",
        "INSERT INTO category_requests (change, category_id, name, key_id, state, created_batch_id) VALUES ('delete', 1, 'Food', 1, 'waiting', 2)",
        "INSERT INTO category_requests (change, category_id, name, key_id, state, created_batch_id) VALUES ('rename', 999, 'Food', 1, 'waiting', 2)",
        "INSERT INTO category_requests (change, category_id, into_category_id, key_id, state, created_batch_id) VALUES ('merge', 2, 999, 1, 'waiting', 2)",
        "UPDATE category_requests SET category_id = 3 WHERE change = 'rename'",
        "UPDATE category_requests SET into_category_id = 3 WHERE change = 'merge'",
        "UPDATE category_requests SET name = 'Tea' WHERE id = 4",
        "UPDATE category_requests SET state = 'declined', answered_by = 'owner_command' WHERE id = 7",
        "DELETE FROM category_requests WHERE id = 4",
    ] {
        assert!(conn.execute_batch(refused).is_err(), "{refused}");
    }
    conn.execute_batch(
        "UPDATE category_requests SET state = 'declined', answered_by = 'owner_command' WHERE change = 'merge'",
    )
    .unwrap();
}

/// Step 15 keeps each Plaid transaction the engine refuses as a refusal that is never deleted, whose received fields are frozen, and whose resolution is set once (ADR-0023 decision 36). It holds no description, and the schema refuses an amount that is not written as a number and a date that is not YYYY-MM-DD.
#[test]
fn step_15_keeps_refused_provider_transactions_frozen_and_journaled() {
    let (_dir, mut conn) = database();
    run(&mut conn, &before_step(15)).unwrap();
    let prior = user_version(&conn).unwrap();
    conn.execute_batch(
        "INSERT INTO batches (id, created_at, actor, operation) VALUES (1, 1, 'owner', 'connect_bank');
         INSERT INTO provider_connections (id, environment, provider_item, access_token, created_batch_id)
             VALUES (1, 'sandbox', 'item-1', 'token', 1);
         INSERT INTO batches (id, created_at, actor, operation) VALUES (2, 2, 'engine', 'provider_sync');",
    )
    .unwrap();
    assert_eq!(
        run(&mut conn, STEPS).unwrap(),
        Outcome::Upgraded {
            from: prior,
            to: SCHEMA_VERSION
        }
    );
    conn.execute_batch(
        "INSERT INTO refused_transactions (id, provider_connection_id, source_identifier, provider_account, amount_text, posted_date, reason, refused_batch_id)
             VALUES (1, 1, 'transaction-1', 'account-1', '12.345', '2026-12-01', 'more_than_two_decimals', 2);
         INSERT INTO refused_transactions (id, provider_connection_id, reason, refused_batch_id) VALUES (2, 1, 'unreadable', 2);
         INSERT INTO refused_transactions (id, provider_connection_id, source_identifier, amount_text, reason, refused_batch_id)
             VALUES (3, 1, 'transaction-3', '-1.5E2', 'unknown_account', 2);
         INSERT INTO journal_entries (batch_id, refused_transaction_id, new_value) VALUES (2, 1, '{}');
         INSERT INTO batches (id, created_at, actor, operation) VALUES (3, 3, 'engine', 'provider_sync');
         UPDATE refused_transactions SET resolution = 'readable', resolved_batch_id = 3 WHERE id = 1;
         INSERT INTO journal_entries (batch_id, refused_transaction_id, field, new_value) VALUES (3, 1, 'resolution', '\"readable\"');
         INSERT INTO refused_transactions (provider_connection_id, source_identifier, reason, refused_batch_id) VALUES (1, 'transaction-1', 'unreadable', 3);
         INSERT INTO refused_transactions (provider_connection_id, reason, refused_batch_id) VALUES (1, 'unreadable', 3);",
    )
    .unwrap();
    for refused in [
        "INSERT INTO refused_transactions (provider_connection_id, source_identifier, reason, refused_batch_id) VALUES (1, 'transaction-3', 'unreadable', 3)",
        "INSERT INTO refused_transactions (provider_connection_id, reason, refused_batch_id) VALUES (1, 'other', 3)",
        "INSERT INTO refused_transactions (provider_connection_id, amount_text, reason, refused_batch_id) VALUES (1, 'SHOP 12', 'unreadable', 3)",
        "INSERT INTO refused_transactions (provider_connection_id, amount_text, reason, refused_batch_id) VALUES (1, '', 'unreadable', 3)",
        "INSERT INTO refused_transactions (provider_connection_id, amount_text, reason, refused_batch_id) VALUES (1, '---', 'unreadable', 3)",
        "INSERT INTO refused_transactions (provider_connection_id, amount_text, reason, refused_batch_id) VALUES (1, 'e-+.', 'unreadable', 3)",
        "INSERT INTO refused_transactions (provider_connection_id, amount_text, reason, refused_batch_id) VALUES (1, '1.2.3', 'unreadable', 3)",
        "INSERT INTO refused_transactions (provider_connection_id, amount_text, reason, refused_batch_id) VALUES (1, ' 1', 'unreadable', 3)",
        "INSERT INTO refused_transactions (provider_connection_id, amount_text, reason, refused_batch_id) VALUES (1, char(10) || '12' || char(13) || char(10), 'unreadable', 3)",
        "INSERT INTO refused_transactions (provider_connection_id, amount_text, reason, refused_batch_id) VALUES (1, '1234567890123456789012345678901234567890.5', 'unreadable', 3)",
        "INSERT INTO refused_transactions (provider_connection_id, posted_date, reason, refused_batch_id) VALUES (1, '01/12/2026', 'unreadable', 3)",
        "INSERT INTO refused_transactions (provider_connection_id, source_identifier, reason, refused_batch_id) VALUES (1, '', 'unreadable', 3)",
        "INSERT INTO refused_transactions (provider_connection_id, reason, refused_batch_id) VALUES (9, 'unreadable', 3)",
        "INSERT INTO refused_transactions (provider_connection_id, reason, refused_batch_id, resolution) VALUES (1, 'unreadable', 3, 'readable')",
        "INSERT INTO refused_transactions (provider_connection_id, reason, refused_batch_id, resolution, resolved_batch_id) VALUES (1, 'unreadable', 3, 'readable', 3)",
        "UPDATE refused_transactions SET resolution = 'removed', resolved_batch_id = 3 WHERE id = 1",
        "UPDATE refused_transactions SET amount_text = '12.34' WHERE id = 3",
        "UPDATE refused_transactions SET source_identifier = 'transaction-9' WHERE id = 3",
        "UPDATE refused_transactions SET reason = 'unreadable' WHERE id = 3",
        "UPDATE refused_transactions SET refused_batch_id = 3 WHERE id = 3",
        "UPDATE refused_transactions SET resolution = 'gone', resolved_batch_id = 3 WHERE id = 3",
        "UPDATE refused_transactions SET resolution = 'removed' WHERE id = 3",
        "DELETE FROM refused_transactions WHERE id = 2",
        "INSERT INTO journal_entries (batch_id, refused_transaction_id, transaction_id, new_value) VALUES (3, 3, 1, '{}')",
        "INSERT INTO journal_entries (batch_id, refused_transaction_id, new_value) VALUES (3, 99, '{}')",
    ] {
        assert!(conn.execute_batch(refused).is_err(), "{refused}");
    }
    conn.execute_batch(
        "UPDATE refused_transactions SET resolution = 'refused_again', resolved_batch_id = 3 WHERE id = 3",
    )
    .unwrap();
    let columns: Vec<String> = conn
        .prepare("SELECT name FROM pragma_table_info('refused_transactions') ORDER BY cid")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(
        columns,
        [
            "id",
            "provider_connection_id",
            "source_identifier",
            "provider_account",
            "amount_text",
            "posted_date",
            "reason",
            "refused_batch_id",
            "resolution",
            "resolved_batch_id"
        ]
    );
}

/// Step 16 gives each provider connection the time its own last sync failed (ADR-0013 decision 8). A connection stored before the step has none, and keeps every other value.
#[test]
fn step_16_adds_when_a_connection_s_sync_last_failed_and_keeps_every_connection() {
    let (_dir, mut conn) = database();
    run(&mut conn, &before_step(16)).unwrap();
    let prior = user_version(&conn).unwrap();
    conn.execute_batch(
        "INSERT INTO batches (id, created_at, actor, operation) VALUES (1, 1, 'owner', 'connect_bank');
         INSERT INTO provider_connections (id, environment, provider_item, access_token, cursor, last_ok_at, last_error, created_batch_id)
             VALUES (1, 'sandbox', 'item-1', 'token', 'c1', 5, 'the bank failed', 1);",
    )
    .unwrap();
    assert_eq!(
        run(&mut conn, STEPS).unwrap(),
        Outcome::Upgraded {
            from: prior,
            to: SCHEMA_VERSION
        }
    );
    let row: (String, String, Option<i64>, Option<String>, Option<i64>) = conn
        .query_row(
            "SELECT provider_item, cursor, last_ok_at, last_error, last_failed_at FROM provider_connections WHERE id = 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)),
        )
        .unwrap();
    assert_eq!(
        row,
        (
            "item-1".to_owned(),
            "c1".to_owned(),
            Some(5),
            Some("the bank failed".to_owned()),
            None
        )
    );
    conn.execute(
        "UPDATE provider_connections SET last_failed_at = 9 WHERE id = 1",
        [],
    )
    .unwrap();
}

/// Step 17 keeps the access token of a connection until Plaid removed it, and marks each cancelled connect Plaid needs to be asked nothing more about (ADR-0013 decision 5). One cancelled before the step is marked as set aside, as the engine never learned what became of it.
#[test]
fn step_17_keeps_connections_to_remove_and_settles_the_sign_ins_cancelled_before_it() {
    let (_dir, mut conn) = database();
    run(&mut conn, &before_step(17)).unwrap();
    let prior = user_version(&conn).unwrap();
    conn.execute_batch(
        "INSERT INTO sign_in_sessions (id, kind, link_token, url, created_at, expires_at, state, ended_at)
             VALUES (1, 'connect', 'link-1', 'url-1', 1, 9, 'cancelled', 2), (2, 'connect', 'link-2', 'url-2', 1, 9, 'expired', 2);
         INSERT INTO sign_in_sessions (id, kind, link_token, url, created_at, expires_at, state)
             VALUES (3, 'connect', 'link-3', 'url-3', 1, 9, 'waiting');",
    )
    .unwrap();
    assert_eq!(
        run(&mut conn, STEPS).unwrap(),
        Outcome::Upgraded {
            from: prior,
            to: SCHEMA_VERSION
        }
    );
    let settled: Vec<(i64, i64)> = conn
        .prepare("SELECT id, settled FROM sign_in_sessions ORDER BY id")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(settled, [(1, 2), (2, 0), (3, 0)]);
    conn.execute_batch(
        "INSERT INTO connections_to_remove (access_token, environment) VALUES ('token-1', 'sandbox'), ('token-2', 'production')",
    )
    .unwrap();
    for refused in [
        "INSERT INTO connections_to_remove (access_token, environment) VALUES ('token-1', 'sandbox')",
        "INSERT INTO connections_to_remove (access_token, environment) VALUES ('', 'sandbox')",
        "INSERT INTO connections_to_remove (access_token, environment) VALUES (NULL, 'sandbox')",
        "INSERT INTO connections_to_remove (access_token) VALUES ('token-3')",
        "INSERT INTO connections_to_remove (access_token, environment) VALUES ('token-3', 'development')",
        "UPDATE sign_in_sessions SET settled = 3",
        "UPDATE sign_in_sessions SET settled = NULL",
    ] {
        assert!(conn.execute_batch(refused).is_err(), "{refused}");
    }
}

/// Step 18 adds the time a bank consent ends to each connection. A connection stored before it is kept and has no such time until the next sync reads one.
#[test]
fn step_18_adds_an_empty_consent_end_and_keeps_every_connection() {
    let (_dir, mut conn) = database();
    run(&mut conn, &before_step(18)).unwrap();
    conn.execute_batch(
        "INSERT INTO batches (id, created_at, actor, operation) VALUES (1, 1, 'owner', 'connect_bank');
         INSERT INTO provider_connections (id, environment, provider_item, access_token, created_batch_id)
             VALUES (1, 'sandbox', 'item-1', 'token', 1);",
    )
    .unwrap();
    run(&mut conn, STEPS).unwrap();
    let (item, consent): (String, Option<i64>) = conn
        .query_row(
            "SELECT provider_item, consent_expires_at FROM provider_connections WHERE id = 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(item, "item-1");
    assert_eq!(consent, None);
    conn.execute(
        "UPDATE provider_connections SET consent_expires_at = 7 WHERE id = 1",
        [],
    )
    .unwrap();
}

#[test]
fn step_19_stores_one_live_connection_per_institution_and_what_a_refused_sign_in_names() {
    let (_dir, mut conn) = database();
    run(&mut conn, &before_step(19)).unwrap();
    let prior = user_version(&conn).unwrap();
    conn.execute_batch(
        "INSERT INTO batches (id, created_at, actor, operation) VALUES (1, 1, 'owner', 'connect_bank');
         INSERT INTO provider_connections (id, environment, provider_item, access_token, created_batch_id)
             VALUES (1, 'sandbox', 'item-1', 'token-1', 1), (2, 'sandbox', 'item-2', 'token-2', 1);
         INSERT INTO sign_in_sessions (id, kind, link_token, url, created_at, expires_at, state, ended_at)
             VALUES (1, 'connect', 'link-1', 'url-1', 1, 9, 'expired', 2), (2, 'connect', 'link-2', 'url-2', 1, 9, 'cancelled', 2);
         INSERT INTO sign_in_sessions (id, kind, link_token, url, created_at, expires_at, state)
             VALUES (3, 'connect', 'link-3', 'url-3', 1, 9, 'waiting');",
    )
    .unwrap();
    assert_eq!(
        run(&mut conn, STEPS).unwrap(),
        Outcome::Upgraded {
            from: prior,
            to: SCHEMA_VERSION
        }
    );
    // What an earlier step stored names no institution, and nothing is made up for it.
    let unnamed: i64 = conn
        .query_row(
            "SELECT count(*) FROM provider_connections WHERE provider_institution IS NULL",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(unnamed, 2);
    conn.execute_batch(
        "INSERT INTO provider_connections (id, environment, provider_item, access_token, created_batch_id, provider_institution)
             VALUES (3, 'sandbox', 'item-3', 'token-3', 1, 'bank-1'), (4, 'production', 'item-4', 'token-4', 1, 'bank-1'), (5, 'sandbox', 'item-5', 'token-5', 1, 'bank-2');
         UPDATE provider_connections SET provider_institution = 'bank-7' WHERE id = 1;
         UPDATE sign_in_sessions SET provider_institution = 'bank-3' WHERE id = 3;
         UPDATE sign_in_sessions SET refused_for = 3 WHERE id = 1;",
    )
    .unwrap();
    for refused in [
        "INSERT INTO provider_connections (environment, provider_item, access_token, created_batch_id, provider_institution) VALUES ('sandbox', 'item-6', 'token-6', 1, 'bank-1')",
        "INSERT INTO provider_connections (environment, provider_item, access_token, created_batch_id, provider_institution) VALUES ('sandbox', 'item-6', 'token-6', 1, '')",
        "UPDATE provider_connections SET provider_institution = 'bank-9' WHERE id = 1",
        "UPDATE provider_connections SET provider_institution = 'bank-9' WHERE id = 3",
        "UPDATE provider_connections SET provider_institution = NULL WHERE id = 3",
        "UPDATE provider_connections SET provider_item = 'item-9' WHERE id = 3",
        "DELETE FROM provider_connections WHERE id = 3",
        "UPDATE sign_in_sessions SET provider_institution = '' WHERE id = 3",
        "UPDATE sign_in_sessions SET refused_for = 99 WHERE id = 1",
        "UPDATE sign_in_sessions SET refused_for = 3 WHERE id = 2",
        "UPDATE sign_in_sessions SET refused_for = 3 WHERE id = 3",
    ] {
        assert!(conn.execute_batch(refused).is_err(), "{refused}");
    }
    // A removed connection leaves its place free, and its removal is still recorded once.
    conn.execute_batch(
        "UPDATE provider_connections SET removed_at = 5 WHERE id = 3;
         INSERT INTO provider_connections (id, environment, provider_item, access_token, created_batch_id, provider_institution)
             VALUES (6, 'sandbox', 'item-6', 'token-6', 1, 'bank-1');",
    )
    .unwrap();
    assert!(
        conn.execute_batch("UPDATE provider_connections SET removed_at = NULL WHERE id = 3")
            .is_err()
    );
}

/// The place in `STEPS` of the step that gives each provider link its feed.
fn feed_step() -> usize {
    STEPS
        .iter()
        .position(|step| {
            step.sql
                .contains("ALTER TABLE transaction_links ADD COLUMN provider_account")
        })
        .unwrap()
}

/// A database just before the feed step: account 1 of connection 1, with one live and one ended link, and a file link.
fn before_feed_step() -> (tempfile::TempDir, Connection) {
    let (dir, mut conn) = database();
    run(&mut conn, &STEPS[..feed_step()]).unwrap();
    conn.execute_batch(
        "INSERT INTO batches (id, created_at, actor, operation) VALUES (1, 1, 'owner', 'connect_bank');
         INSERT INTO provider_connections (id, environment, provider_item, access_token, created_batch_id) VALUES
             (1, 'sandbox', 'item-1', 'token', 1), (2, 'sandbox', 'item-2', 'token', 1), (3, 'sandbox', 'item-3', 'token', 1);
         INSERT INTO accounts (id, name, provider_connection_id, provider_account) VALUES (1, 'Checking', 1, 'acc-1');
         INSERT INTO file_imports (id, account_id, file_name, format, imported_at) VALUES (1, 1, 'a.ofx', 'ofx', 2);
         INSERT INTO transactions (id, account_id, amount, posted_date, description, state) VALUES
             (1, 1, 500, '2026-12-01', 'A', 'posted'), (2, 1, 600, '2026-12-01', 'B', 'posted');
         INSERT INTO transaction_links (transaction_id, provider_connection_id, source_identifier, removed_at) VALUES
             (1, 1, 't-1', NULL), (2, 1, 't-2', 5);
         INSERT INTO transaction_links (transaction_id, file_import_id, source_identifier) VALUES (1, 1, 'F-1');",
    )
    .unwrap();
    (dir, conn)
}

/// Every link's feed, as the provider's identifier for its account, in the order stored.
fn link_feeds(conn: &Connection) -> Vec<Option<String>> {
    conn.prepare("SELECT provider_account FROM transaction_links ORDER BY id")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

/// Reopens the account `row` onto connection `to` as `account`, with the journal entries a sign-in writes in `batch`.
fn reopen(conn: &Connection, batch: i64, row: i64, to: i64, account: &str) {
    for sql in [
        "INSERT INTO batches (id, created_at, actor, operation) VALUES (?1, 2, 'owner', 'connect_bank') RETURNING ?2, ?3, ?4",
        "INSERT INTO journal_entries (batch_id, account_id, field, old_value, new_value)
         SELECT ?1, id, 'provider_connection', json_quote(provider_connection_id), json_quote(?2) FROM accounts WHERE id = ?4 RETURNING ?3",
        "INSERT INTO journal_entries (batch_id, account_id, field, old_value, new_value)
         SELECT ?1, id, 'provider_account', json_quote(provider_account), json_quote(?3) FROM accounts WHERE id = ?4 RETURNING ?2",
        "UPDATE accounts SET provider_connection_id = ?2, provider_account = ?3 WHERE id = ?4 RETURNING ?1",
    ] {
        conn.query_row(sql, rusqlite::params![batch, to, account, row], |_| Ok(()))
            .unwrap();
    }
}

/// The feed step gives each provider link, live or ended, the provider's identifier of the account its transaction belongs to, and a file link none.
#[test]
fn the_feed_step_fills_each_provider_link_from_its_account_row() {
    let (_dir, mut conn) = before_feed_step();
    run(&mut conn, STEPS).unwrap();
    let feed = Some("acc-1".to_owned());
    assert_eq!(link_feeds(&conn), [feed.clone(), feed, None]);
}

/// A row reopened onto a later connection names that connection's feed, so a link of an earlier connection takes the feed the journal says the row had then.
#[test]
fn the_feed_step_fills_a_link_of_a_reopened_row_from_the_journal() {
    let (_dir, mut conn) = before_feed_step();
    reopen(&conn, 2, 1, 2, "acc-2");
    conn.execute_batch(
        "INSERT INTO transaction_links (transaction_id, provider_connection_id, source_identifier) VALUES (1, 2, 'u-1');",
    )
    .unwrap();
    reopen(&conn, 3, 1, 3, "acc-3");
    run(&mut conn, STEPS).unwrap();
    assert_eq!(
        link_feeds(&conn),
        [
            Some("acc-1".to_owned()),
            Some("acc-1".to_owned()),
            None,
            Some("acc-2".to_owned())
        ]
    );
}

/// A bank can move a purchase to another account of the connection. A link names the feed of the account its transaction belonged to while the link's connection reported it, whatever account a later connection moved it to.
#[test]
fn the_feed_step_fills_a_link_of_a_purchase_that_moved_to_another_account() {
    let (_dir, mut conn) = before_feed_step();
    let moved = |batch: i64, transaction: i64, from: i64, to: i64| {
        conn.execute(
            "INSERT INTO journal_entries (batch_id, transaction_id, field, old_value, new_value)
             VALUES (?1, ?2, 'account', json_quote(?3), json_quote(?4))",
            [batch, transaction, from, to],
        )
        .unwrap();
        conn.execute(
            "UPDATE transactions SET account_id = ?2 WHERE id = ?1",
            [transaction, to],
        )
        .unwrap();
    };
    conn.execute_batch(
        "INSERT INTO accounts (id, name, provider_connection_id, provider_account) VALUES (2, 'Savings', 1, 'savings-1');",
    )
    .unwrap();
    moved(1, 2, 1, 2);
    conn.execute_batch(
        "UPDATE provider_connections SET removed_at = 6 WHERE id = 1;
         INSERT INTO journal_entries (batch_id, provider_connection_id, field, new_value) VALUES (1, 1, 'removed_at', '6');",
    )
    .unwrap();
    reopen(&conn, 2, 1, 2, "acc-2");
    reopen(&conn, 3, 2, 2, "savings-2");
    conn.execute_batch(
        "INSERT INTO accounts (id, name, provider_connection_id, provider_account) VALUES (3, 'Travel', 2, 'travel-2');
         INSERT INTO transaction_links (transaction_id, provider_connection_id, source_identifier) VALUES (1, 2, 'u-1'), (2, 2, 'u-2');",
    )
    .unwrap();
    moved(3, 1, 1, 3);
    moved(3, 2, 2, 1);
    moved(3, 1, 3, 2);
    run(&mut conn, STEPS).unwrap();
    assert_eq!(
        link_feeds(&conn),
        [
            Some("acc-1".to_owned()),
            Some("savings-1".to_owned()),
            None,
            Some("savings-2".to_owned()),
            Some("acc-2".to_owned())
        ]
    );
}

/// A link whose feed neither its account row nor the journal names stops the upgrade, and the database stays as it was.
#[test]
fn the_feed_step_cancels_the_upgrade_when_it_cannot_fill_a_link() {
    let (_dir, mut conn) = before_feed_step();
    conn.execute_batch(
        "INSERT INTO transaction_links (transaction_id, provider_connection_id, source_identifier) VALUES (1, 2, 'u-1');",
    )
    .unwrap();
    let prior = user_version(&conn).unwrap();
    let error = run(&mut conn, STEPS).unwrap_err();
    assert!(format!("{error:?}").contains("names its feed"), "{error:?}");
    assert_eq!(user_version(&conn).unwrap(), prior);
    assert!(
        conn.prepare("SELECT provider_account FROM transaction_links")
            .is_err()
    );
    let links: i64 = conn
        .query_row("SELECT count(*) FROM transaction_links", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(links, 4);
}

/// The database steps the feed step takes to fill `size` links of a reopened row, with as many unrelated journal entries after the reopening.
fn feed_step_cost(size: i64) -> u64 {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};

    let (_dir, mut conn) = before_feed_step();
    reopen(&conn, 2, 1, 2, "acc-2");
    conn.execute(
        "INSERT INTO transaction_links (transaction_id, provider_connection_id, source_identifier, removed_at)
         WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < ?1)
         SELECT 1, 1, 'old-' || i, 5 FROM n",
        [size],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO journal_entries (batch_id, transaction_id, field, old_value, new_value)
         WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < ?1)
         SELECT 1, 1, 'category', NULL, '1' FROM n",
        [size],
    )
    .unwrap();
    let steps = Arc::new(AtomicU64::new(0));
    let counter = Arc::clone(&steps);
    conn.progress_handler(
        1,
        Some(move || {
            counter.fetch_add(1, Ordering::Relaxed);
            false
        }),
    )
    .unwrap();
    run(&mut conn, &STEPS[..=feed_step()]).unwrap();
    steps.load(Ordering::Relaxed)
}

/// Ten times the links and journal entries cost about ten times the work, not a hundred times.
#[test]
fn the_feed_step_s_cost_grows_with_the_size_of_the_database() {
    let (small, large) = (feed_step_cost(100), feed_step_cost(1_000));
    assert!(large < small * 20, "{small} steps, then {large}");
}

/// Two feeds of one connection can each hold an identifier live, and one feed holds it once.
#[test]
fn an_identifier_is_unique_among_the_live_links_of_its_feed() {
    let (_dir, mut conn) = before_feed_step();
    run(&mut conn, STEPS).unwrap();
    let insert = |feed: &str| {
        conn.execute(
            "INSERT INTO transaction_links (transaction_id, provider_connection_id, provider_account, source_identifier)
             VALUES (2, 1, ?1, 't-1')",
            [feed],
        )
    };
    insert("acc-1").unwrap_err();
    insert("acc-2").unwrap();
}

/// A database that holds duplicate marks, just before the step that ends them.
fn marked() -> (tempfile::TempDir, Connection) {
    let dir = tempfile::tempdir().unwrap();
    let conn = marked_folder(&dir.path().join("test.db"));
    (dir, conn)
}

/// Every row `sql` answers.
fn rows(conn: &Connection, sql: &str) -> Vec<Vec<rusqlite::types::Value>> {
    let mut statement = conn.prepare(sql).unwrap();
    let columns = statement.column_count();
    statement
        .query_map([], |row| {
            (0..columns).map(|column| row.get(column)).collect()
        })
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

#[test]
fn the_marks_step_counts_every_marked_transaction_again_by_its_live_links() {
    let (_dir, mut conn) = marked();
    assert_eq!(
        ids(&conn, "SELECT id FROM counted_transactions ORDER BY id"),
        [1]
    );
    run(&mut conn, STEPS).unwrap();
    assert_eq!(
        ids(
            &conn,
            "SELECT id FROM transactions WHERE duplicate_of_id IS NOT NULL"
        ),
        Vec::<i64>::new()
    );
    assert_eq!(
        ids(&conn, "SELECT id FROM counted_transactions ORDER BY id"),
        [1, 2, 3, 6]
    );
    assert_eq!(
        ids(
            &conn,
            "SELECT id FROM live_pending_transactions ORDER BY id"
        ),
        [4]
    );
    assert_eq!(
        ids(&conn, "SELECT id FROM work_queue ORDER BY id"),
        [1, 2, 3, 4]
    );
}

/// Nothing but the mark changes: every other column of every transaction, every link, and every earlier batch and journal entry.
#[test]
fn the_marks_step_keeps_every_purchase_category_link_and_history_entry() {
    let kept = [
        "SELECT id, account_id, amount, posted_date, authorized_date, description, state, replaced_pending_id, category_id, category_set_by_rule_id, category_set_by_batch_id FROM transactions ORDER BY id",
        "SELECT id, transaction_id, file_import_id, provider_connection_id, provider_account, source_identifier, removed_at FROM transaction_links ORDER BY id",
        "SELECT * FROM batches WHERE id <= 12 ORDER BY id",
        "SELECT * FROM journal_entries WHERE batch_id <= 12 ORDER BY id",
    ];
    let (_dir, mut conn) = marked();
    let before = kept.map(|sql| rows(&conn, sql));
    run(&mut conn, STEPS).unwrap();
    assert_eq!(kept.map(|sql| rows(&conn, sql)), before);
}

#[test]
fn the_marks_step_journals_each_mark_it_ends_in_one_engine_batch() {
    let (_dir, mut conn) = marked();
    run(&mut conn, STEPS).unwrap();
    let batches: Vec<(i64, String, String, bool)> = conn
        .prepare(
            "SELECT id, actor, operation, created_at > 1700000000000 FROM batches WHERE id > 12",
        )
        .unwrap()
        .query_map([], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(
        batches,
        [(
            13,
            "engine".to_owned(),
            "end_duplicate_marks".to_owned(),
            true
        )]
    );
    let entries: Vec<String> = conn
        .prepare(
            "SELECT json_array(batch_id, transaction_id, field, old_value, new_value)
             FROM journal_entries WHERE batch_id > 12 ORDER BY id",
        )
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(
        entries,
        [
            r#"[13,2,"duplicate_of","1",null]"#,
            r#"[13,3,"duplicate_of","2",null]"#,
            r#"[13,4,"duplicate_of","1",null]"#,
            r#"[13,5,"duplicate_of","1",null]"#,
            r#"[13,6,"duplicate_of","1",null]"#
        ]
    );
}

#[test]
fn the_marks_step_writes_no_batch_when_no_mark_stands() {
    let (_dir, mut conn) = marked();
    conn.execute("UPDATE transactions SET duplicate_of_id = NULL", [])
        .unwrap();
    run(&mut conn, STEPS).unwrap();
    assert_eq!(
        ids(&conn, "SELECT id FROM batches WHERE id > 12"),
        Vec::<i64>::new()
    );
    assert_eq!(
        ids(&conn, "SELECT id FROM journal_entries WHERE batch_id > 12"),
        Vec::<i64>::new()
    );
}

/// Step 22 stores the error code of a sign-in that failed at Plaid (issue #286). Every sign-in already stored keeps its facts and has no code, and only a cancelled one may hold a code.
#[test]
fn step_22_lets_only_a_cancelled_sign_in_hold_an_error_code_and_keeps_every_sign_in() {
    let (_dir, mut conn) = database();
    run(&mut conn, &before_step(22)).unwrap();
    conn.execute_batch(
        "INSERT INTO sign_in_sessions (id, kind, link_token, url, created_at, expires_at, state, ended_at) VALUES
             (1, 'connect', 'sentinel-link-token-1', 'https://hosted.plaid.example/1', 1, 9, 'expired', 5),
             (2, 'connect', 'sentinel-link-token-2', 'https://hosted.plaid.example/2', 2, 9, 'cancelled', 6),
             (3, 'connect', 'sentinel-link-token-3', 'https://hosted.plaid.example/3', 3, 9, 'waiting', NULL);",
    )
    .unwrap();
    run(&mut conn, STEPS).unwrap();
    let kept: Vec<String> = conn
        .prepare("SELECT json_array(id, link_token, created_at, state, ended_at, error_code) FROM sign_in_sessions ORDER BY id")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(
        kept,
        [
            r#"[1,"sentinel-link-token-1",1,"expired",5,null]"#,
            r#"[2,"sentinel-link-token-2",2,"cancelled",6,null]"#,
            r#"[3,"sentinel-link-token-3",3,"waiting",null,null]"#,
        ]
    );
    conn.execute_batch("UPDATE sign_in_sessions SET error_code = 'INSTITUTION_DOWN' WHERE id = 2")
        .unwrap();
    for id in [1, 3] {
        assert!(
            conn.execute(
                "UPDATE sign_in_sessions SET error_code = 'INSTITUTION_DOWN' WHERE id = ?1",
                [id]
            )
            .is_err(),
            "{id}"
        );
    }
}

/// The step adds the time Plaid last reached a connection's bank. A connection stored before it is kept and has no such time until the next sync reads one.
#[test]
fn the_reached_time_step_adds_an_empty_time_and_keeps_every_connection() {
    let (_dir, mut conn) = database();
    run(&mut conn, &before_step(23)).unwrap();
    conn.execute_batch(
        "INSERT INTO batches (id, created_at, actor, operation) VALUES (1, 1, 'owner', 'connect_bank');
         INSERT INTO provider_connections (id, environment, provider_item, access_token, created_batch_id, last_ok_at, consent_expires_at)
             VALUES (1, 'sandbox', 'item-1', 'token', 1, 5, 6);",
    )
    .unwrap();
    run(&mut conn, STEPS).unwrap();
    let stored = |conn: &Connection| -> (String, i64, i64, Option<i64>) {
        conn.query_row(
            "SELECT provider_item, last_ok_at, consent_expires_at, provider_reached_at FROM provider_connections WHERE id = 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .unwrap()
    };
    assert_eq!(stored(&conn), ("item-1".to_owned(), 5, 6, None));
    conn.execute(
        "UPDATE provider_connections SET provider_reached_at = 7 WHERE id = 1",
        [],
    )
    .unwrap();
    assert_eq!(stored(&conn), ("item-1".to_owned(), 5, 6, Some(7)));
}

/// Step 24 adds the withdrawn link that ended a provider link. A link that ended before it is kept and names none, and only an ended link can name one.
#[test]
fn step_24_adds_an_empty_ending_link_and_keeps_every_link() {
    let (_dir, mut conn) = before_feed_step();
    run(&mut conn, &before_step(24)).unwrap();
    let links = |conn: &Connection| -> Vec<String> {
        let kept = "SELECT json_array(id, transaction_id, provider_connection_id, provider_account, file_import_id, source_identifier, removed_at)
             FROM transaction_links ORDER BY id";
        conn.prepare(kept)
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    };
    let before = links(&conn);
    assert_eq!(before.len(), 3);
    run(&mut conn, STEPS).unwrap();
    assert_eq!(links(&conn), before);
    let empty: i64 = conn
        .query_row(
            "SELECT count(*) FROM transaction_links WHERE ended_by_link_id IS NULL",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(empty, 3);

    conn.execute_batch("UPDATE transaction_links SET ended_by_link_id = 2 WHERE id = 2")
        .unwrap();
    for refused in [
        "UPDATE transaction_links SET ended_by_link_id = 2 WHERE id = 1",
        "UPDATE transaction_links SET ended_by_link_id = 9 WHERE id = 2",
        "UPDATE transaction_links SET removed_at = NULL WHERE id = 2",
    ] {
        assert!(conn.execute_batch(refused).is_err(), "{refused}");
    }
}

/// Step 25 adds the name Plaid gives a connection's bank. A connection stored before it is kept and has no such name until the next sync reads one.
#[test]
fn step_25_adds_an_empty_bank_name_and_keeps_every_connection_and_account() {
    let (_dir, mut conn) = database();
    run(&mut conn, &before_step(25)).unwrap();
    conn.execute_batch(
        "INSERT INTO batches (id, created_at, actor, operation) VALUES (1, 1, 'owner', 'connect_bank');
         INSERT INTO provider_connections (id, environment, provider_item, access_token, created_batch_id, provider_institution, consent_expires_at, provider_reached_at)
             VALUES (1, 'sandbox', 'item-1', 'token', 1, 'bank-1', 6, 7);
         INSERT INTO accounts (name, institution, provider_connection_id, provider_account) VALUES ('Checking', 'Old Bank', 1, 'account-1');",
    )
    .unwrap();
    let kept = |conn: &Connection| -> String {
        conn.query_row(
            "SELECT json_array(provider_item, access_token, provider_institution, consent_expires_at, provider_reached_at, accounts.institution, accounts.provider_account)
             FROM provider_connections JOIN accounts ON accounts.provider_connection_id = provider_connections.id",
            [],
            |row| row.get(0),
        )
        .unwrap()
    };
    let before = kept(&conn);
    run(&mut conn, STEPS).unwrap();
    assert_eq!(kept(&conn), before);
    let name = |conn: &Connection| -> Option<String> {
        conn.query_row("SELECT bank_name FROM provider_connections", [], |row| {
            row.get(0)
        })
        .unwrap()
    };
    assert_eq!(name(&conn), None);
    conn.execute("UPDATE provider_connections SET bank_name = 'New Bank'", [])
        .unwrap();
    assert_eq!(name(&conn).as_deref(), Some("New Bank"));
}

/// Step 26 lets a refusal say that its transaction is not in US dollars, which keeps no amount and no account (ADR-0023 decision 36). The table is rebuilt, because its checks cannot be widened in place: every refusal keeps its identifier and facts, the journal still names it, a refusal still keeps its facts, and none is ever deleted.
#[test]
fn step_26_keeps_every_refusal_and_its_journal_entries() {
    let (_dir, mut conn) = database();
    run(&mut conn, &before_step(26)).unwrap();
    conn.execute_batch(
        "INSERT INTO batches (id, created_at, actor, operation) VALUES (1, 1, 'owner', 'connect_bank');
         INSERT INTO provider_connections (id, environment, provider_item, access_token, created_batch_id)
             VALUES (1, 'sandbox', 'item-1', 'token', 1);
         INSERT INTO batches (id, created_at, actor, operation) VALUES (2, 2, 'engine', 'provider_sync');
         INSERT INTO refused_transactions (id, provider_connection_id, source_identifier, provider_account, amount_text, posted_date, reason, refused_batch_id)
             VALUES (4, 1, 'transaction-1', 'account-1', '12.345', '2026-12-01', 'more_than_two_decimals', 2);
         INSERT INTO refused_transactions (id, provider_connection_id, reason, refused_batch_id) VALUES (7, 1, 'unreadable', 2);
         INSERT INTO journal_entries (batch_id, refused_transaction_id, new_value) VALUES (2, 4, '{}');
         INSERT INTO journal_entries (batch_id, refused_transaction_id, new_value) VALUES (2, 7, '{}');
         INSERT INTO batches (id, created_at, actor, operation) VALUES (3, 3, 'engine', 'provider_sync');
         UPDATE refused_transactions SET resolution = 'refused_again', resolved_batch_id = 3 WHERE id = 4;
         INSERT INTO journal_entries (batch_id, refused_transaction_id, field, new_value) VALUES (3, 4, 'resolution', '\"refused_again\"');
         INSERT INTO refused_transactions (id, provider_connection_id, source_identifier, provider_account, amount_text, posted_date, reason, refused_batch_id)
             VALUES (9, 1, 'transaction-1', 'account-9', '1.00', '2026-12-02', 'unknown_account', 3);
         INSERT INTO journal_entries (batch_id, refused_transaction_id, new_value) VALUES (3, 9, '{}');",
    )
    .unwrap();
    let kept = |conn: &Connection| {
        [
            rows(conn, "SELECT * FROM refused_transactions ORDER BY id"),
            rows(conn, "SELECT * FROM journal_entries ORDER BY id"),
        ]
    };
    let schema = |conn: &Connection| {
        rows(
            conn,
            "SELECT name, sql FROM sqlite_schema WHERE sql IS NOT NULL AND name <> 'refused_transactions' ORDER BY name",
        )
    };
    let columns = |conn: &Connection| {
        rows(
            conn,
            "SELECT * FROM pragma_table_info('refused_transactions') ORDER BY cid",
        )
    };
    let before = (kept(&conn), schema(&conn), columns(&conn));
    assert_eq!((before.0[0].len(), before.0[1].len()), (3, 4));
    run(&mut conn, &before_step(27)).unwrap();
    assert_eq!((kept(&conn), schema(&conn), columns(&conn)), before);
    run(&mut conn, STEPS).unwrap();

    conn.execute_batch(
        "INSERT INTO refused_transactions (provider_connection_id, source_identifier, posted_date, reason, refused_batch_id)
             VALUES (1, 'transaction-2', '2026-12-03', 'not_usd', 3);
         INSERT INTO refused_transactions (provider_connection_id, reason, refused_batch_id) VALUES (1, 'not_usd', 3);",
    )
    .unwrap();
    for refused in [
        "INSERT INTO refused_transactions (provider_connection_id, amount_text, reason, refused_batch_id) VALUES (1, '80.00', 'not_usd', 3)",
        "INSERT INTO refused_transactions (provider_connection_id, provider_account, reason, refused_batch_id) VALUES (1, 'account-1', 'not_usd', 3)",
        "INSERT INTO refused_transactions (provider_connection_id, reason, refused_batch_id) VALUES (1, 'other', 3)",
        "INSERT INTO refused_transactions (provider_connection_id, source_identifier, reason, refused_batch_id) VALUES (1, 'transaction-1', 'not_usd', 3)",
        "INSERT INTO refused_transactions (provider_connection_id, reason, refused_batch_id, resolution, resolved_batch_id) VALUES (1, 'not_usd', 3, 'removed', 3)",
        "INSERT INTO journal_entries (batch_id, refused_transaction_id, new_value) VALUES (3, 99, '{}')",
        "UPDATE refused_transactions SET posted_date = '2026-12-04' WHERE id = 9",
        "UPDATE refused_transactions SET resolution = 'removed', resolved_batch_id = 3 WHERE id = 4",
        "DELETE FROM refused_transactions WHERE id = 7",
    ] {
        assert!(conn.execute_batch(refused).is_err(), "{refused}");
    }
}

/// Step 27 adds when the bank's list last named an account. An account of a connection starts at the connection's last successful sync, or at the upgrade before the first one, so an upgrade alone never warns about it; an account with no connection has no such time.
#[test]
fn step_27_fills_last_listed_at_from_the_last_successful_sync() {
    let (_dir, mut conn) = database();
    run(&mut conn, &before_step(27)).unwrap();
    conn.execute_batch(
        "INSERT INTO batches (id, created_at, actor, operation) VALUES (1, 1, 'owner', 'connect_bank');
         INSERT INTO provider_connections (id, environment, provider_item, access_token, created_batch_id, last_ok_at)
             VALUES (1, 'sandbox', 'item-1', 'token', 1, 5), (2, 'sandbox', 'item-2', 'token', 1, NULL);
         INSERT INTO accounts (id, name, closed, provider_connection_id, provider_account)
             VALUES (1, 'Checking', 0, 1, 'account-1'), (2, 'Card', 1, 1, 'account-2'), (3, 'Savings', 0, 2, 'account-1'), (4, 'Cash', 0, NULL, NULL);",
    )
    .unwrap();
    let kept = |conn: &Connection| {
        rows(
            conn,
            "SELECT id, name, closed, provider_connection_id, provider_account FROM accounts ORDER BY id",
        )
    };
    let before = kept(&conn);
    let start = jiff::Timestamp::now().as_second() * 1000;
    run(&mut conn, STEPS).unwrap();
    let end = jiff::Timestamp::now().as_millisecond();
    assert_eq!(kept(&conn), before);
    let listed: Vec<Option<i64>> = conn
        .prepare("SELECT last_listed_at FROM accounts ORDER BY id")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!((listed[0], listed[1], listed[3]), (Some(5), Some(5), None));
    let unsynced = listed[2].unwrap();
    assert!((start..=end).contains(&unsynced), "{unsynced}");
    assert_eq!(
        conn.query_row(
            "SELECT count(*) FROM provider_connections WHERE list_tried_at IS NOT NULL",
            [],
            |row| row.get::<_, i64>(0),
        )
        .unwrap(),
        0,
        "no list was tried yet"
    );
}
