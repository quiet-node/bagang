use super::{CategorySpending, Line, Totals};
use crate::money::Cents;
use crate::storage::testing::{add_account, add_connection};
use crate::storage::{
    CategoryId, DATABASE_FILE, Database, Notices, Opened, Reader, StorageError, TransactionId, open,
};
use jiff::civil::Date;
use proptest::prelude::*;
use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
use rusqlite::{Connection, params};

const GROCERIES: i64 = 1;
const DINING: i64 = 2;
const PAYCHECK: i64 = 17;
const CARD_PAYMENT: i64 = 20;

/// Which sources supply a transaction (ADR-0023 decision 5).
#[derive(Clone, Copy, Debug)]
enum Sources {
    /// One provider link, live.
    Live,
    /// One provider link, removed by the provider.
    Removed,
    /// One link from an import that is excluded.
    Excluded,
    /// A provider link that the provider removed, and a live link from an import.
    RemovedAndLive,
}

/// A database with one connection, one of its accounts, an import that stays included, and an import that is excluded.
struct Setup {
    _dir: tempfile::TempDir,
    database: Database,
    conn: Connection,
}

fn setup() -> Setup {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(DATABASE_FILE);
    let Opened::Ready(database) = open(&path).unwrap() else {
        panic!("a new database is never newer");
    };
    let connection = add_connection(&path, "item-1", "sentinel-access-token");
    let account = add_account(&path, connection, "checking");
    let conn = Connection::open(&path).unwrap();
    conn.execute_batch(&format!(
        "INSERT INTO file_imports (id, account_id, file_name, format, imported_at) VALUES (1, {0}, 'kept.ofx', 'ofx', 2);
         INSERT INTO file_imports (id, account_id, file_name, format, imported_at, excluded) VALUES (2, {0}, 'excluded.ofx', 'ofx', 2, 1);
         INSERT INTO batches (id, created_at, actor, operation) VALUES (100, 3, 'owner', 'classify');",
        account.0
    ))
    .unwrap();
    Setup {
        _dir: dir,
        database,
        conn,
    }
}

impl Setup {
    /// Stores a transaction of `amount` cents posted on `date`, in `state`, with `category`, supplied by `sources`, and returns its identifier.
    fn add(
        &self,
        amount: i64,
        date: &str,
        state: &str,
        category: Option<i64>,
        sources: Sources,
    ) -> i64 {
        self.conn
            .execute(
                "INSERT INTO transactions (account_id, amount, posted_date, description, state, category_id, category_set_by_batch_id)
                 VALUES (1, ?1, ?2, 'SENTINEL BANK TEXT', ?3, ?4, CASE WHEN ?4 IS NULL THEN NULL ELSE 100 END)",
                params![amount, date, state, category],
            )
            .unwrap();
        let id = self.conn.last_insert_rowid();
        let provider = |removed: Option<i64>| {
            self.conn
                .execute(
                    "INSERT INTO transaction_links (transaction_id, provider_connection_id, provider_account, source_identifier, removed_at)
                     VALUES (?1, 1, 'account-1', 't-' || ?1, ?2)",
                    params![id, removed],
                )
                .unwrap();
        };
        let file = |import: i64| {
            self.conn
                .execute(
                    "INSERT INTO transaction_links (transaction_id, file_import_id, source_identifier) VALUES (?1, ?2, 'F-' || ?1)",
                    params![id, import],
                )
                .unwrap();
        };
        match sources {
            Sources::Live => provider(None),
            Sources::Removed => provider(Some(5)),
            Sources::Excluded => file(2),
            Sources::RemovedAndLive => {
                provider(Some(5));
                file(1);
            }
        }
        id
    }

    /// Stores a live transaction of `amount` cents and marks it a duplicate of `of`.
    fn duplicate(&self, of: i64, amount: i64, date: &str, state: &str, category: Option<i64>) {
        let id = self.add(amount, date, state, category, Sources::Live);
        self.conn
            .execute(
                "UPDATE transactions SET duplicate_of_id = ?1 WHERE id = ?2",
                params![of, id],
            )
            .unwrap();
    }

    fn overview(&self, from: &str, to: &str) -> Result<Totals, StorageError> {
        let (from, to): (Date, Date) = (from.parse().unwrap(), to.parse().unwrap());
        self.database
            .read(move |reader| reader.overview(from, to))
            .blocking_recv()
            .unwrap()
    }

    fn category_name(&self, category: i64) -> String {
        self.conn
            .query_row(
                "SELECT name FROM categories WHERE id = ?1",
                [category],
                |row| row.get(0),
            )
            .unwrap()
    }
}

fn line(total: i64, count: u64) -> Line {
    Line {
        total: Cents::new(total),
        count,
    }
}

/// Stores, for `category` (none for uncategorized), one transaction that each line must count and one of each kind it must leave out, all posted on `date`: a live one of `counted`, one whose provider removed it while a live import still reports it of `also`, and, of 90000 each, a duplicate of the first, one whose only source removed it, and one whose only source is an excluded import. It also stores the same category's pending transaction of 70000, which only the pending line counts. Returns the first transaction.
fn each_case(setup: &Setup, category: Option<i64>, counted: i64, also: i64, date: &str) -> i64 {
    let first = setup.add(counted, date, "posted", category, Sources::Live);
    setup.add(also, date, "posted", category, Sources::RemovedAndLive);
    setup.duplicate(first, 90000, date, "posted", category);
    setup.add(90000, date, "posted", category, Sources::Removed);
    setup.add(90000, date, "posted", category, Sources::Excluded);
    setup.add(70000, date, "pending", category, Sources::Live);
    first
}

#[test]
fn each_line_counts_only_the_counted_set_and_the_pending_line_its_pending_part() {
    let setup = setup();
    each_case(&setup, Some(GROCERIES), 1000, 2000, "2026-03-01");
    // A refund is a negative amount and reduces its category (ADR-0023 decision 22).
    setup.add(-300, "2026-03-31", "posted", Some(GROCERIES), Sources::Live);
    each_case(&setup, Some(PAYCHECK), -250000, -1000, "2026-03-15");
    // A credit card payment, from the checking side and the card side (ADR-0023 decision 22).
    each_case(&setup, Some(CARD_PAYMENT), 50000, 7000, "2026-03-15");
    setup.add(
        -50000,
        "2026-03-15",
        "posted",
        Some(CARD_PAYMENT),
        Sources::Live,
    );
    each_case(&setup, None, 111, 222, "2026-03-31");
    // A spending category whose transactions are all left out has no line.
    setup.add(
        90000,
        "2026-03-15",
        "posted",
        Some(DINING),
        Sources::Removed,
    );
    setup.add(
        90000,
        "2026-03-15",
        "posted",
        Some(DINING),
        Sources::Excluded,
    );
    // The pending line leaves out a pending transaction that is a duplicate or has no live link, and counts one that another live source still reports.
    let pending = setup.add(5, "2026-03-15", "pending", None, Sources::Live);
    setup.duplicate(pending, 90000, "2026-03-15", "pending", None);
    setup.add(90000, "2026-03-15", "pending", None, Sources::Removed);
    setup.add(90000, "2026-03-15", "pending", None, Sources::Excluded);
    setup.add(6, "2026-03-15", "pending", None, Sources::RemovedAndLive);
    // Outside the period, by the posted date.
    setup.add(
        90000,
        "2026-02-28",
        "posted",
        Some(GROCERIES),
        Sources::Live,
    );
    setup.add(90000, "2026-04-01", "posted", None, Sources::Live);
    setup.add(90000, "2026-04-01", "pending", None, Sources::Live);

    let totals = setup.overview("2026-03-01", "2026-03-31").unwrap();
    assert_eq!(
        totals,
        Totals {
            spending: vec![CategorySpending {
                category: CategoryId(GROCERIES),
                name: "Groceries".to_owned(),
                total: Cents::new(2700),
            }],
            income: Cents::new(-251000),
            transfers: line(7000, 3),
            pending: line(4 * 70000 + 5 + 6, 6),
            uncategorized: line(333, 2),
        }
    );
}

/// The bank's readable copy of a refused purchase is stored while the overview is read: after the totals, and before the refusals. The read answers as before that change, in full: never the totals without the purchase and no refusal beside them.
#[test]
fn a_refusal_that_is_resolved_during_the_read_is_still_listed_beside_the_totals_without_its_purchase()
 {
    let setup = setup();
    setup.add(2000, "2026-03-02", "posted", None, Sources::Live);
    setup
        .conn
        .execute(
            "INSERT INTO refused_transactions (provider_connection_id, source_identifier, reason, refused_batch_id)
             VALUES (1, 'r-1', 'unreadable', 100)",
            [],
        )
        .unwrap();
    let read = |conn: &Connection| -> (Totals, Notices) {
        let day = |text: &str| text.parse::<Date>().unwrap();
        Reader { conn }
            .overview_and_notices(
                day("2026-03-01"),
                day("2026-03-31"),
                true,
                jiff::Timestamp::UNIX_EPOCH,
            )
            .unwrap()
    };
    let mut reading = Connection::open(setup.database.path()).unwrap();
    let before = read(&reading);
    let writing = Connection::open(setup.database.path()).unwrap();
    let mut stored = false;
    // The hook runs while the statement that reads the refusals is prepared.
    let store = move |context: AuthContext<'_>| {
        let refusals = matches!(
            context.action,
            AuthAction::Read {
                table_name: "refused_transactions",
                ..
            }
        );
        if refusals && !stored {
            stored = true;
            writing
                .execute_batch(
                    "BEGIN IMMEDIATE;
                     INSERT INTO transactions (id, account_id, amount, posted_date, description, state)
                     VALUES (900, 1, 1234, '2026-03-03', 'SENTINEL BANK TEXT', 'posted');
                     INSERT INTO transaction_links (transaction_id, provider_connection_id, provider_account, source_identifier)
                     VALUES (900, 1, 'account-1', 'r-1');
                     UPDATE refused_transactions SET resolution = 'readable', resolved_batch_id = 100;
                     COMMIT;",
                )
                .unwrap();
        }
        Authorization::Allow
    };
    reading.authorizer(Some(store)).unwrap();
    assert_eq!(read(&reading), before);
    let after = read(&reading);
    assert_eq!(before.0.uncategorized, line(2000, 1));
    assert_eq!(after.0.uncategorized, line(3234, 2));
    assert_ne!(after.1, before.1);
}

#[test]
fn a_period_with_no_transaction_has_every_line_at_zero() {
    let setup = setup();
    setup.add(1000, "2026-03-01", "posted", Some(GROCERIES), Sources::Live);
    let totals = setup.overview("2026-04-01", "2026-04-30").unwrap();
    assert_eq!(
        totals,
        Totals {
            spending: Vec::new(),
            income: Cents::ZERO,
            transfers: line(0, 0),
            pending: line(0, 0),
            uncategorized: line(0, 0),
        }
    );
}

#[test]
fn a_copy_the_owner_marks_as_a_duplicate_leaves_its_line() {
    let setup = setup();
    let kept = setup.add(1234, "2026-03-01", "posted", Some(DINING), Sources::Live);
    let copy = setup.add(1234, "2026-03-03", "posted", Some(DINING), Sources::Live);
    setup.add(500, "2026-03-04", "pending", None, Sources::Live);
    let before = setup.overview("2026-03-01", "2026-03-31").unwrap();
    assert_eq!(before.spending[0].total, Cents::new(2468));
    let batch = crate::storage::NewBatch {
        actor: crate::storage::Actor::Owner,
        operation: crate::storage::Operation::MarkDuplicate,
        now: jiff::Timestamp::from_millisecond(1_765_000_000_000).unwrap(),
    };
    let (_, marked) = setup
        .database
        .write(batch, crate::storage::Mode::Save, move |journal| {
            journal.mark_duplicate(TransactionId(copy), TransactionId(kept))
        })
        .blocking_recv()
        .unwrap()
        .unwrap();
    assert!(marked);
    let after = setup.overview("2026-03-01", "2026-03-31").unwrap();
    assert_eq!(
        after,
        Totals {
            spending: vec![CategorySpending {
                category: CategoryId(DINING),
                name: "Dining out".to_owned(),
                total: Cents::new(1234),
            }],
            ..before
        }
    );
}

#[test]
fn a_category_whose_refunds_cancel_its_purchases_keeps_its_line_at_zero() {
    let setup = setup();
    setup.add(1234, "2026-03-01", "posted", Some(DINING), Sources::Live);
    setup.add(-1234, "2026-03-02", "posted", Some(DINING), Sources::Live);
    let totals = setup.overview("2026-03-01", "2026-03-31").unwrap();
    assert_eq!(
        totals.spending,
        [CategorySpending {
            category: CategoryId(DINING),
            name: "Dining out".to_owned(),
            total: Cents::ZERO,
        }]
    );
}

#[test]
fn a_total_beyond_the_range_of_cents_is_an_error_and_never_wraps() {
    let setup = setup();
    setup.add(
        i64::MAX,
        "2026-03-01",
        "posted",
        Some(GROCERIES),
        Sources::Live,
    );
    setup.add(1, "2026-03-02", "posted", Some(GROCERIES), Sources::Live);
    assert!(matches!(
        setup.overview("2026-03-01", "2026-03-31"),
        Err(StorageError::Internal(_))
    ));
}

/// One generated transaction: amount, day of March, pending, a duplicate of the anchor, its sources, and its category.
type Generated = (i64, i8, bool, bool, u8, Option<i64>);

fn sources(index: u8) -> Sources {
    match index % 4 {
        0 => Sources::Live,
        1 => Sources::Removed,
        2 => Sources::Excluded,
        _ => Sources::RemovedAndLive,
    }
}

proptest! {
    #![proptest_config(crate::proptest_cases::config(32))]

    /// Every line equals the same total worked out from the generated transactions with the predicate of ADR-0023 decision 29, for any period.
    #[test]
    fn every_line_matches_the_predicate_applied_to_each_transaction(
        generated in prop::collection::vec(
            (
                -1_000_000i64..1_000_000,
                1i8..=31,
                any::<bool>(),
                any::<bool>(),
                any::<u8>(),
                prop::option::of(prop::sample::select(vec![GROCERIES, DINING, PAYCHECK, CARD_PAYMENT])),
            ),
            0..40,
        ),
        first in 1i8..=31,
        length in 0i8..31,
    ) {
        let setup = setup();
        // The anchor every duplicate is marked against: counted, and outside every period.
        let anchor = setup.add(1, "2026-02-01", "posted", None, Sources::Live);
        let last = first.saturating_add(length).min(31);
        let mut spending: std::collections::BTreeMap<i64, i64> = std::collections::BTreeMap::new();
        let mut income = 0i64;
        let (mut transfers, mut pending, mut uncategorized) = ((0i64, 0u64), (0i64, 0u64), (0i64, 0u64));
        let generated: Vec<Generated> = generated;
        for (amount, day, is_pending, is_duplicate, source, category) in generated {
            let date = format!("2026-03-{day:02}");
            let state = if is_pending { "pending" } else { "posted" };
            let sources = sources(source);
            if is_duplicate {
                setup.duplicate(anchor, amount, &date, state, category);
            } else {
                setup.add(amount, &date, state, category, sources);
            }
            let live = !is_duplicate && !matches!(sources, Sources::Removed | Sources::Excluded);
            if !live || day < first || day > last {
                continue;
            }
            let add = |line: &mut (i64, u64)| {
                line.0 += amount;
                line.1 += 1;
            };
            if is_pending {
                add(&mut pending);
                continue;
            }
            match category {
                None => add(&mut uncategorized),
                Some(PAYCHECK) => income += amount,
                Some(CARD_PAYMENT) => add(&mut transfers),
                Some(category) => *spending.entry(category).or_insert(0) += amount,
            }
        }
        let totals = setup
            .overview(&format!("2026-03-{first:02}"), &format!("2026-03-{last:02}"))
            .unwrap();
        let expected = Totals {
            spending: spending
                .into_iter()
                .map(|(category, total)| CategorySpending {
                    category: CategoryId(category),
                    name: setup.category_name(category),
                    total: Cents::new(total),
                })
                .collect(),
            income: Cents::new(income),
            transfers: line(transfers.0, transfers.1),
            pending: line(pending.0, pending.1),
            uncategorized: line(uncategorized.0, uncategorized.1),
        };
        prop_assert_eq!(totals, expected);
    }
}
