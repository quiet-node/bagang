//! Scaling tests (issue #219): each busy storage operation runs on real SQLite at N and at 10N, and its work, counted as SQLite virtual machine steps, must grow by less than 25 times. Linear work grows by 10 times, quadratic by 100. A step count is the same on every machine and every run, so these tests read no clock.
//!
//! The scaling tests are ignored until they have run stable in CI (`cargo test -- --ignored`). The harness test at the end runs every scenario at a small size on each default test run, so the harness cannot rot while they are ignored.

use super::journal::write_batch;
use super::testing::{
    add_account, add_closed_account, add_connection, add_rule, earlier_connection, journal_feed,
    name_as,
};
use super::upgrade;
use super::{
    AccountId, Actor, BatchId, CategoryId, Format, ImportId, ImportedRow, KeyId, Mode, NewBatch,
    Operation, Reader, StorageError, TransactionId, connection, imports,
};
use crate::bank_text::BankText;
use crate::money::Cents;
use crate::plaid::{Changes, History, Removed, Skipped, Transaction};
use jiff::civil::Date;
use rusqlite::{Connection, params};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

/// The most a 10-fold input may grow the steps: a count at 10N must be under this many times the count at N.
const MAX_GROWTH: u64 = 25;

/// A run that was stopped for going over its budget, or the steps it took.
#[derive(Debug, PartialEq, Eq)]
enum Outcome {
    Steps(u64),
    OverBudget,
}

/// A database with one open account and one agent key, on a connection that counts steps.
struct Bench {
    _dir: tempfile::TempDir,
    path: std::path::PathBuf,
    conn: Connection,
    account: AccountId,
    key: KeyId,
}

fn now() -> jiff::Timestamp {
    jiff::Timestamp::from_millisecond(1_765_000_000_000).unwrap()
}

fn batch(actor: Actor, operation: Operation) -> NewBatch {
    NewBatch {
        actor,
        operation,
        now: now(),
    }
}

impl Bench {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(super::DATABASE_FILE);
        let mut conn = connection::open(&path, connection::Role::Writer).unwrap();
        upgrade::run(&mut conn, upgrade::STEPS).unwrap();
        let (_, account) = write_batch(
            &mut conn,
            &batch(Actor::Owner, Operation::CreateAccount),
            Mode::Save,
            |journal| journal.create_account("Checking"),
        )
        .unwrap();
        conn.execute(
            "INSERT INTO batches (created_at, actor, operation) VALUES (1, 'owner', 'create_key')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO keys (name, kind, hash, created_batch_id) VALUES ('claude', 'full', zeroblob(32), last_insert_rowid())",
            [],
        )
        .unwrap();
        let key = KeyId(conn.last_insert_rowid());
        Self {
            _dir: dir,
            path,
            conn,
            account,
            key,
        }
    }

    /// Stores `count` posted transactions of the account, each linked to one live file import, as one earlier import left them, with a distinct amount each: the posted date cycles through 28 days, so amount and date together name one transaction. A row whose number is a multiple of `every` reads like the merchant `NEWMERCHANT` when `every` is above 0; the others read `SHOP`. With `mixed`, every 5th transaction has no category, the others one of the first 20 categories, and every 7th is pending.
    fn seed(&self, count: usize, every: usize, mixed: bool) {
        let count = i64::try_from(count).unwrap();
        let every = i64::try_from(every).unwrap();
        self.conn
            .execute(
                "INSERT INTO batches (created_at, actor, operation) VALUES (2, 'owner', 'import_file')",
                [],
            )
            .unwrap();
        let seed_batch = self.conn.last_insert_rowid();
        self.conn
            .execute(
                "INSERT INTO file_imports (account_id, file_name, format, imported_at) VALUES (?1, 'earlier.csv', 'csv', 1)",
                params![self.account.0],
            )
            .unwrap();
        let import = self.conn.last_insert_rowid();
        self.conn
            .execute(
                "WITH RECURSIVE numbers (n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM numbers WHERE n < ?1)
                 INSERT INTO transactions (account_id, amount, posted_date, description, state, category_id, category_set_by_batch_id)
                 SELECT ?2, n, '2026-01-' || printf('%02d', 1 + n % 28),
                        CASE WHEN ?3 > 0 AND n % ?3 = 0 THEN 'NEWMERCHANT ' || n ELSE 'SHOP ' || n END,
                        CASE WHEN ?4 AND n % 7 = 0 THEN 'pending' ELSE 'posted' END,
                        CASE WHEN ?4 AND n % 5 <> 0 THEN 1 + n % 20 END,
                        CASE WHEN ?4 AND n % 5 <> 0 THEN ?5 END
                 FROM numbers",
                params![count, self.account.0, every, mixed, seed_batch],
            )
            .unwrap();
        self.conn
            .execute(
                "INSERT INTO transaction_links (transaction_id, file_import_id) SELECT id, ?1 FROM transactions",
                params![import],
            )
            .unwrap();
    }

    /// Writes `count` journal entries, in batches of ten, on the transactions 1 to 8 and their links.
    fn seed_later_entries(&self, count: usize) {
        self.conn
            .execute(
                "WITH RECURSIVE numbers (n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM numbers WHERE n < ?1)
                 INSERT INTO batches (id, created_at, actor, operation)
                 SELECT (SELECT max(id) FROM batches) + n, 4, 'engine', 'provider_sync' FROM numbers",
                params![i64::try_from(count.div_ceil(10)).unwrap()],
            )
            .unwrap();
        self.conn
            .execute(
                "WITH RECURSIVE numbers (n) AS (SELECT 0 UNION ALL SELECT n + 1 FROM numbers WHERE n + 1 < ?1)
                 INSERT INTO journal_entries (batch_id, transaction_id, transaction_link_id, field, new_value)
                 SELECT (SELECT max(id) FROM batches) - n / 10,
                        CASE WHEN n % 3 < 2 THEN 1 + n % 8 END,
                        CASE WHEN n % 3 = 2 THEN (SELECT id FROM transaction_links WHERE source_identifier = 'p-' || (1 + n % 8)) END,
                        CASE n % 3 WHEN 0 THEN 'category' WHEN 1 THEN 'description' ELSE 'removed_at' END,
                        CASE n % 3 WHEN 0 THEN NULL WHEN 1 THEN '\"SHOP\"' ELSE '4' END
                 FROM numbers",
                params![i64::try_from(count).unwrap()],
            )
            .unwrap();
    }

    /// Runs `operation` on the connection with a step counter that stops it once it passes `budget` steps.
    fn count<T>(
        &mut self,
        budget: u64,
        operation: impl FnOnce(&mut Connection) -> Result<T, StorageError>,
    ) -> Outcome {
        let steps = Arc::new(AtomicU64::new(0));
        let counter = Arc::clone(&steps);
        // One call for every instruction: a statement of fewer instructions than the period would otherwise never reach it.
        self.conn
            .progress_handler(
                1,
                Some(move || counter.fetch_add(1, Ordering::Relaxed) + 1 > budget),
            )
            .unwrap();
        let result = operation(&mut self.conn);
        self.conn.progress_handler(0, None::<fn() -> bool>).unwrap();
        let steps = steps.load(Ordering::Relaxed);
        if steps > budget {
            return Outcome::OverBudget;
        }
        result.unwrap();
        Outcome::Steps(steps)
    }
}

/// Runs `run` at a tenth of `size`, at `size`, and at ten times `size`, and fails unless the steps grew by less than [`MAX_GROWTH`] times from each run to the next. The pair `size` and ten times `size` is the gate; the run at a tenth of `size` only lets a quadratic operation fail early, because each run is stopped once it passes its limit instead of running on.
fn assert_scales(what: &str, size: usize, run: impl Fn(usize, u64) -> Outcome) {
    let mut previous: Option<(usize, u64)> = None;
    for current in [size / 10, size, size * 10] {
        let limit = previous.map_or(u64::MAX, |(_, steps)| steps * MAX_GROWTH);
        let Outcome::Steps(steps) = run(current, limit) else {
            let (before, base) = previous.unwrap();
            panic!(
                "{what}: {base} steps at {before}, over {limit} (more than {MAX_GROWTH} times) at {current}"
            );
        };
        if let Some((before, base)) = previous {
            assert!(
                steps < limit,
                "{what}: {base} steps at {before}, {steps} at {current}, not under {MAX_GROWTH} times"
            );
            println!(
                "{what}: {before} -> {base} steps, {current} -> {steps} steps, growth {}.{:02} times",
                steps * 100 / base / 100,
                steps * 100 / base % 100,
            );
        }
        previous = Some((current, steps));
    }
}

/// The rows of the file an import stores: half read like a transaction the account holds (the same amount and date, in the order the earlier import stored them), and half are new, with an amount of their own.
fn import_rows(count: usize) -> Vec<ImportedRow> {
    (1..=count)
        .map(|n| {
            let amount = i64::try_from(n).unwrap();
            let day = 1 + amount % 28;
            ImportedRow {
                identifier: None,
                posted: format!("2026-01-{day:02}").parse::<Date>().unwrap(),
                amount: Cents::new(if n % 2 == 0 { amount } else { -amount }),
                description: BankText::new(format!("SHOP {n}")),
            }
        })
        .collect()
}

/// `import_file` of `size` rows into an account that holds `size` transactions.
fn import(size: usize, budget: u64) -> Outcome {
    let mut bench = Bench::new();
    bench.seed(size, 0, false);
    let rows = import_rows(size);
    let account = bench.account;
    bench.count(budget, |conn| {
        write_batch(
            conn,
            &batch(Actor::Owner, Operation::ImportFile),
            Mode::Save,
            |journal| journal.import_file(account, "march.csv", Format::Csv, &rows),
        )
    })
}

/// `sweep_queue` of a queue of `size` transactions, half of which the new rule matches, against 200 rules in force, the new one among them.
fn sweep(size: usize, budget: u64) -> Outcome {
    let mut bench = Bench::new();
    bench.seed(size, 2, false);
    for number in 1..200 {
        add_rule(&bench.path, &format!("STORE {number:03}"), 1 + number % 16);
    }
    let new_rule = add_rule(&bench.path, "NEWMERCHANT", 2);
    let key = bench.key;
    bench.count(budget, |conn| {
        write_batch(
            conn,
            &batch(Actor::Agent(key), Operation::Classify),
            Mode::Save,
            |journal| journal.sweep_queue(&[new_rule]),
        )
    })
}

/// `Reader::overview` over `size` transactions posted in the period asked for.
fn overview(size: usize, budget: u64) -> Outcome {
    let mut bench = Bench::new();
    bench.seed(size, 0, true);
    bench.count(budget, |conn| {
        Reader { conn }.overview(
            "2026-01-01".parse::<Date>().unwrap(),
            "2026-01-31".parse::<Date>().unwrap(),
        )
    })
}

/// `Journal::undo` of an agent's batch that classified `size` transactions.
fn undo(size: usize, budget: u64) -> Outcome {
    let mut bench = Bench::new();
    bench.seed(size, 0, false);
    let key = bench.key;
    let (made, ()) = write_batch(
        &mut bench.conn,
        &batch(Actor::Agent(key), Operation::Classify),
        Mode::Save,
        |journal| {
            for number in 1..=size {
                let transaction = TransactionId(i64::try_from(number).unwrap());
                journal.classify(transaction, CategoryId(1), None)?;
            }
            Ok::<_, StorageError>(())
        },
    )
    .unwrap();
    let target: BatchId = made.unwrap();
    bench.count(budget, |conn| {
        write_batch(
            conn,
            &batch(Actor::Agent(key), Operation::Undo),
            Mode::Save,
            |journal| journal.undo(target),
        )
    })
}

/// `correct_account` of a bank account with `size` purchases: it joins the account of the bank's removed connection, which holds the same purchases, and a second correction separates the two again.
fn correction(size: usize, budget: u64) -> Outcome {
    corrected_twice(size, budget, false)
}

/// As [`correction`], where a file imported into the removed connection's account holds each purchase twice, so no single feed reports every copy.
fn correction_beside_a_file(size: usize, budget: u64) -> Outcome {
    corrected_twice(size, budget, true)
}

/// Joins the account of a second connection to the removed connection's one, and separates the two again. Each holds the same `size` purchases, and `with_file` a file holds each of them twice in the older account.
fn corrected_twice(size: usize, budget: u64, with_file: bool) -> Outcome {
    let mut bench = Bench::new();
    let super::Opened::Ready(database) = super::open(&bench.path).unwrap() else {
        panic!("this version's database is never newer");
    };
    let [(first, old), (second, new)] = ["1", "2"].map(|number| {
        let (item, feed) = (format!("item-{number}"), format!("account-{number}"));
        let connection = add_connection(&bench.path, &item, "sentinel-access-token");
        let account = add_account(&bench.path, connection, &feed);
        journal_feed(&bench.path, account, connection, &feed);
        let added = import_rows(size)
            .into_iter()
            .enumerate()
            .map(|(place, row)| Transaction {
                transaction_id: format!("purchase-{number}-{place}"),
                account_id: feed.clone(),
                amount: row.amount,
                date: row.posted,
                authorized_date: None,
                description: row.description,
                pending: false,
                pending_transaction_id: None,
            })
            .collect();
        let changes = Changes {
            added,
            modified: Vec::new(),
            removed: Vec::new(),
            skipped: Skipped::default(),
            refused: Vec::new(),
            cursor: "1".to_owned(),
            history: History::Complete,
        };
        database
            .apply_changes(connection, item, String::new(), changes, now())
            .blocking_recv()
            .unwrap()
            .unwrap();
        (connection, account)
    });
    if with_file {
        let rows: Vec<ImportedRow> = import_rows(size)
            .into_iter()
            .chain(import_rows(size))
            .collect();
        write_batch(
            &mut bench.conn,
            &batch(Actor::Owner, Operation::ImportFile),
            Mode::Save,
            |journal| journal.import_file(old, "march.csv", Format::Csv, &rows),
        )
        .unwrap();
    }
    database
        .remove_connection(first, now())
        .blocking_recv()
        .unwrap()
        .unwrap();
    bench
        .conn
        .execute(
            "UPDATE provider_connections SET provider_institution = 'bank-1'",
            [],
        )
        .unwrap();
    bench.count(budget, |conn| {
        for (from, to) in [(new, old), (old, new)] {
            write_batch(
                conn,
                &batch(Actor::Owner, Operation::CorrectAccount),
                Mode::Save,
                |journal| journal.correct_account(second, "account-2", from, Some(to)),
            )?;
        }
        Ok::<_, StorageError>(())
    })
}

/// `correct_account` of the first of ten accounts of one connection, there and back. They hold `size` purchases in equal parts, and the bank moved half of each account's to the next one, so the correction says all ten again.
fn correction_along_a_chain(size: usize, budget: u64) -> Outcome {
    let mut bench = Bench::new();
    let super::Opened::Ready(database) = super::open(&bench.path).unwrap() else {
        panic!("this version's database is never newer");
    };
    let bank = add_connection(&bench.path, "item-1", "sentinel-access-token");
    let feeds: Vec<String> = (0..10).map(|place| format!("account-{place}")).collect();
    let accounts: Vec<AccountId> = feeds
        .iter()
        .map(|feed| {
            let account = add_account(&bench.path, bank, feed);
            journal_feed(&bench.path, account, bank, feed);
            account
        })
        .collect();
    bench
        .conn
        .execute(
            "UPDATE provider_connections SET provider_institution = 'bank-1'",
            [],
        )
        .unwrap();
    let new = add_closed_account(&bench.path, "New", "First Bank", "2222");
    let earlier = earlier_connection(&bench.path, new, "account-new");
    database
        .remove_connection(earlier, now())
        .blocking_recv()
        .unwrap()
        .unwrap();
    name_as(&bench.path, earlier, bank);
    for moves in [false, true] {
        let sent = import_rows(size)
            .into_iter()
            .enumerate()
            .filter(|(place, _)| !moves || (place / 10) % 2 == 0 && place % 10 < 9)
            .map(|(place, row)| Transaction {
                transaction_id: format!("purchase-{place}"),
                account_id: feeds[place % 10 + usize::from(moves)].clone(),
                amount: row.amount,
                date: row.posted,
                authorized_date: None,
                description: row.description,
                pending: false,
                pending_transaction_id: None,
            })
            .collect();
        let (added, modified) = if moves {
            (Vec::new(), sent)
        } else {
            (sent, Vec::new())
        };
        let changes = Changes {
            added,
            modified,
            removed: Vec::new(),
            skipped: Skipped::default(),
            refused: Vec::new(),
            cursor: u8::from(moves).to_string(),
            history: History::Complete,
        };
        let from = if moves { "0" } else { "" };
        database
            .apply_changes(bank, "item-1".to_owned(), from.to_owned(), changes, now())
            .blocking_recv()
            .unwrap()
            .unwrap();
    }
    bench.count(budget, |conn| {
        for (from, to) in [(accounts[0], new), (new, accounts[0])] {
            write_batch(
                conn,
                &batch(Actor::Owner, Operation::CorrectAccount),
                Mode::Save,
                |journal| journal.correct_account(bank, "account-0", from, Some(to)),
            )?;
        }
        Ok::<_, StorageError>(())
    })
}

/// One sync that withdraws `size` purchases of a replaced feed. Each had taken the report of the feed before it along to another amount, which goes back.
fn withdrawal_after_a_new_feed(size: usize, budget: u64) -> Outcome {
    withdrawn_after_a_new_feed(size, true, 0, budget)
}

/// As [`withdrawal_after_a_new_feed`], after `entries` more journal entries. Without `moved`, no purchase had another amount, so every earlier report is where the bank left it.
fn withdrawn_after_a_new_feed(size: usize, moved: bool, entries: usize, budget: u64) -> Outcome {
    let mut bench = Bench::new();
    let bank = add_connection(&bench.path, "item-1", "sentinel-access-token");
    let account = add_account(&bench.path, bank, "account-0");
    journal_feed(&bench.path, account, bank, "account-0");
    let sent = |feed: usize, more: i64| -> Vec<Transaction> {
        let rows = import_rows(size).into_iter().enumerate();
        rows.map(|(place, row)| Transaction {
            transaction_id: format!("purchase-{feed}-{place}"),
            account_id: format!("account-{feed}"),
            amount: Cents::new(row.amount.count() + more),
            date: row.posted,
            authorized_date: None,
            description: row.description,
            pending: false,
            pending_transaction_id: None,
        })
        .collect()
    };
    let changes = |added, modified, removed| Changes {
        added,
        modified,
        removed,
        skipped: Skipped::default(),
        refused: Vec::new(),
        cursor: String::new(),
        history: History::Complete,
    };
    let apply = |conn: &mut Connection, changes: Changes| {
        let batch = batch(Actor::Engine, Operation::ProviderSync);
        write_batch(conn, &batch, Mode::Save, |journal| {
            journal.apply(bank, changes.into())
        })
    };
    let replace = |feed: &str| {
        let conn = Connection::open(&bench.path).unwrap();
        conn.execute(
            "UPDATE accounts SET provider_account = ?1 WHERE id = ?2",
            params![feed, account.0],
        )
        .unwrap();
        journal_feed(&bench.path, account, bank, feed);
    };
    apply(&mut bench.conn, changes(sent(0, 0), vec![], vec![])).unwrap();
    replace("account-1");
    apply(&mut bench.conn, changes(sent(1, 0), vec![], vec![])).unwrap();
    if moved {
        let changed = changes(vec![], sent(1, 10_000_000), vec![]);
        apply(&mut bench.conn, changed).unwrap();
    }
    bench
        .conn
        .execute(
            "WITH RECURSIVE numbers (n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM numbers WHERE n < ?1)
             INSERT INTO journal_entries (batch_id, transaction_id, field, old_value, new_value)
             SELECT (SELECT max(id) FROM batches), 1, 'description', '\"SHOP\"', '\"SHOP\"' FROM numbers WHERE ?1 > 0",
            [i64::try_from(entries).unwrap()],
        )
        .unwrap();
    replace("account-2");
    let removed = sent(1, 0)
        .into_iter()
        .map(|purchase| Removed {
            transaction_id: purchase.transaction_id,
        })
        .collect();
    let outcome = bench.count(budget, |conn| apply(conn, changes(vec![], vec![], removed)));
    let first: i64 = bench
        .conn
        .query_row(
            "SELECT count(*) FROM transaction_links WHERE removed_at IS NULL AND transaction_id <= ?1",
            [i64::try_from(size).unwrap()],
            |row| row.get(0),
        )
        .unwrap();
    assert!(outcome == Outcome::OverBudget || first == i64::try_from(size).unwrap());
    outcome
}

/// Seeds `size` transactions that one import reports, nine in ten of them reported by one provider account too. Every 10th is one of two copies of a purchase that import reports, and a second import and the provider each report another of the two, so excluding the first import, which is returned, moves the provider's link.
fn seed_shared(bench: &Bench, size: usize) -> ImportId {
    bench.seed(size, 0, false);
    bench
        .conn
        .execute_batch(
            "INSERT INTO batches (created_at, actor, operation) VALUES (3, 'owner', 'connect_bank');
             INSERT INTO provider_connections (environment, provider_item, access_token, created_batch_id) VALUES ('sandbox', 'item-1', 'token', last_insert_rowid());
             INSERT INTO file_imports (account_id, file_name, format, imported_at) SELECT account_id, 'later.csv', 'csv', 2 FROM file_imports;
             UPDATE transactions SET amount = amount - 1, posted_date = (SELECT posted_date FROM transactions AS other WHERE other.id = transactions.id - 1) WHERE id % 10 = 0;
             INSERT INTO transaction_links (transaction_id, provider_connection_id, provider_account, source_identifier)
             SELECT id, 1, 'acct-1', 'p-' || id FROM transactions WHERE id % 10 <> 9;
             INSERT INTO transaction_links (transaction_id, file_import_id) SELECT id, 2 FROM transactions WHERE id % 10 = 9;",
        )
        .unwrap();
    ImportId(1)
}

/// `exclude_import` of an import of `size` rows, nine in ten of them reported by a provider too.
fn exclude(size: usize, budget: u64) -> Outcome {
    let mut bench = Bench::new();
    let import = seed_shared(&bench, size);
    bench.count(budget, |conn| {
        write_batch(
            conn,
            &batch(Actor::Owner, Operation::ExcludeImport),
            Mode::Save,
            |journal| journal.exclude_import(import),
        )
        .inspect(|(_, excluded)| assert!(*excluded))
    })
}

/// `owner_undo` of the exclusion of an import of `size` rows.
fn include(size: usize, budget: u64) -> Outcome {
    undo_exclusion(size, 0, budget)
}

/// `owner_undo` of the exclusion of an import of 100 rows, with `size` journal entries written since: a third each are a category, a bank fact and the end of a feed's link, all of purchases whose link the exclusion left.
fn include_later(size: usize, budget: u64) -> Outcome {
    undo_exclusion(100, size, budget)
}

/// `owner_undo` of the exclusion of an import of `size` rows, with `size` journal entries written since, as [`include_later`] writes them: work that reads those entries once for each row grows with both.
fn include_old(size: usize, budget: u64) -> Outcome {
    undo_exclusion(size, size, budget)
}

/// `owner_undo` of the exclusion of an import of `rows` rows, with `entries` journal entries written since.
fn undo_exclusion(rows: usize, entries: usize, budget: u64) -> Outcome {
    let mut bench = Bench::new();
    let import = seed_shared(&bench, rows);
    let (made, _) = write_batch(
        &mut bench.conn,
        &batch(Actor::Owner, Operation::ExcludeImport),
        Mode::Save,
        |journal| journal.exclude_import(import),
    )
    .unwrap();
    let target: BatchId = made.unwrap();
    if entries > 0 {
        bench.seed_later_entries(entries);
    }
    bench.count(budget, |conn| {
        write_batch(
            conn,
            &batch(Actor::Owner, Operation::Undo),
            Mode::Save,
            |journal| journal.owner_undo(target),
        )
        .inspect(|(_, undone)| assert_eq!((undone.restored, undone.left.len()), (1, 0)))
    })
}

#[test]
#[ignore = "advisory until stable"]
fn importing_a_file_scales_linearly_with_the_rows_held_and_imported() {
    assert_scales("import_file", 10_000, import);
}

#[test]
#[ignore = "advisory until stable"]
fn sweeping_the_queue_scales_linearly_with_the_queue() {
    assert_scales("sweep_queue", 1_000, sweep);
}

#[test]
#[ignore = "advisory until stable"]
fn the_overview_scales_linearly_with_the_transactions_in_range() {
    assert_scales("overview", 10_000, overview);
}

#[test]
#[ignore = "advisory until stable"]
fn excluding_an_import_scales_linearly_with_its_rows() {
    assert_scales("exclude_import", 1_000, exclude);
}

#[test]
#[ignore = "advisory until stable"]
fn undoing_an_exclusion_scales_linearly_with_the_rows_of_its_import() {
    assert_scales("undo of exclude_import", 1_000, include);
}

#[test]
#[ignore = "advisory until stable"]
fn undoing_an_old_exclusion_scales_linearly_with_the_journal_written_since() {
    assert_scales("undo of an old exclude_import", 1_000, include_later);
}

#[test]
#[ignore = "advisory until stable"]
fn undoing_an_old_exclusion_scales_linearly_when_rows_and_journal_grow_together() {
    assert_scales(
        "undo of an old and large exclude_import",
        1_000,
        include_old,
    );
}

#[test]
#[ignore = "advisory until stable"]
fn an_undo_scales_linearly_with_the_changes_of_its_batch() {
    assert_scales("undo", 1_000, undo);
}

#[test]
#[ignore = "advisory until stable"]
fn correcting_a_bank_account_scales_linearly_with_its_purchases() {
    assert_scales("correct_account", 200, correction);
}

#[test]
#[ignore = "advisory until stable"]
fn correcting_a_bank_account_beside_a_file_scales_linearly_with_its_purchases() {
    assert_scales(
        "correct_account beside a file",
        200,
        correction_beside_a_file,
    );
}

#[test]
#[ignore = "advisory until stable"]
fn correcting_a_bank_account_along_a_chain_scales_linearly_with_its_purchases() {
    assert_scales(
        "correct_account along a chain",
        200,
        correction_along_a_chain,
    );
}

#[test]
#[ignore = "advisory until stable"]
fn withdrawing_the_purchases_of_a_replaced_feed_scales_linearly() {
    assert_scales(
        "withdrawal after a new feed",
        200,
        withdrawal_after_a_new_feed,
    );
}

#[test]
#[ignore = "advisory until stable"]
fn the_import_match_query_reads_an_index_and_scans_no_transactions() {
    let bench = Bench::new();
    let plan: Vec<String> = bench
        .conn
        .prepare(&format!("EXPLAIN QUERY PLAN {}", imports::MATCH))
        .unwrap()
        .query_map(params![bench.account.0, 645, "2026-12-01", 1], |row| {
            row.get(3)
        })
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert!(
        plan.iter()
            .any(|step| step.contains("INDEX transactions_by_match")),
        "{plan:?}"
    );
    assert!(
        plan.iter().all(|step| {
            let mut words = step.split_whitespace();
            (words.next(), words.next()) != (Some("SCAN"), Some("transactions"))
        }),
        "{plan:?}"
    );
}

/// Every scenario runs at a small size on each default test run: the steps are counted, and a run over its budget is stopped.
/// The journal has no index by transaction, so a look for the entries of one reads all of it.
#[test]
fn a_withdrawal_reads_the_journal_only_when_an_earlier_name_had_moved() {
    let steps = |moved, entries| {
        let Outcome::Steps(steps) = withdrawn_after_a_new_feed(3, moved, entries, u64::MAX) else {
            panic!("no budget was set");
        };
        steps
    };
    assert_eq!(steps(false, 10), steps(false, 1_000));
    assert!(steps(true, 10) + 1_000 < steps(true, 1_000));
}

#[test]
fn every_scenario_counts_steps_at_a_small_size_and_stops_over_budget() {
    for (what, run) in [
        ("import", import as fn(usize, u64) -> Outcome),
        ("sweep", sweep),
        ("overview", overview),
        ("undo", undo),
        ("correction", correction),
        ("correction beside a file", correction_beside_a_file),
        ("correction along a chain", correction_along_a_chain),
        ("withdrawal after a new feed", withdrawal_after_a_new_feed),
        ("exclude", exclude),
        ("include", include),
        ("include_later", include_later),
        ("include_old", include_old),
    ] {
        let Outcome::Steps(steps) = run(20, u64::MAX) else {
            panic!("{what}: stopped without a budget");
        };
        assert!(steps > 0, "{what}");
        assert_eq!(run(20, 1), Outcome::OverBudget, "{what}");
    }
}
