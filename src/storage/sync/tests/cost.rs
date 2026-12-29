//! What the withdrawal of purchases by a later feed costs, in the instructions that SQLite runs (issue #534). A step count is the same on every machine, so it needs no clock.
use super::*;
use crate::storage::journal::write_batch;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

/// The steps of one sync that withdraws `size` purchases of a replaced feed, after `entries` more journal entries. When they `moved`, each had taken the report of the feed before it along to another amount, and every report goes back. Otherwise every earlier report is where the bank left it.
fn withdrawal(size: usize, moved: bool, entries: usize) -> u64 {
    let mut sender = Sender::named();
    let names = |feed: usize| -> Vec<String> {
        let places = 0..size;
        places.map(|place| format!("t-{feed}-{place}")).collect()
    };
    let (first, second) = (names(0), names(1));
    let at = |names: &'_ [String], more: i64| -> Vec<(String, i64)> {
        let amounts = (500..).map(|amount| amount + more);
        names.iter().cloned().zip(amounts).collect()
    };
    let mut send = |sender: &mut Sender, purchases: Vec<(String, i64)>| {
        let purchases: Vec<(&str, i64)> = purchases
            .iter()
            .map(|(id, amount)| (id.as_str(), *amount))
            .collect();
        sender.send(&purchases, &[]);
    };
    send(&mut sender, at(&first, 0));
    sender.replace_feed();
    sender.name_feed();
    send(&mut sender, at(&second, 0));
    if moved {
        send(&mut sender, at(&second, 10_000_000));
    }
    sender.replace_feed();
    sender.name_feed();
    let mut conn = sender.setup.raw();
    conn.execute(
        "WITH RECURSIVE numbers (n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM numbers WHERE n < ?1)
         INSERT INTO journal_entries (batch_id, transaction_id, field, old_value, new_value)
         SELECT (SELECT max(id) FROM batches), 1, 'description', '\"SHOP\"', '\"SHOP\"' FROM numbers",
        [i64::try_from(entries).unwrap()],
    )
    .unwrap();
    let withdrawn: Vec<&str> = second.iter().map(String::as_str).collect();
    let changes = update(vec![], vec![], &withdrawn, "last");
    let batch = NewBatch {
        actor: Actor::Engine,
        operation: Operation::ProviderSync,
        now: now(sender.minute + 1),
    };
    let steps = Arc::new(AtomicU64::new(0));
    let counter = Arc::clone(&steps);
    let count = move || {
        counter.fetch_add(1, Ordering::Relaxed);
        false
    };
    conn.progress_handler(1, Some(count)).unwrap();
    write_batch(&mut conn, &batch, Mode::Save, |journal| {
        journal.apply(sender.setup.connection, changes.into())
    })
    .unwrap();
    conn.progress_handler(0, None::<fn() -> bool>).unwrap();
    assert_eq!(sender.amounts().len(), size, "each earlier report stays");
    steps.load(Ordering::Relaxed)
}

/// The journal has no index by transaction, so a look for the entries of one reads all of it.
#[test]
fn a_withdrawal_reads_the_journal_only_when_an_earlier_name_had_moved() {
    assert_eq!(withdrawal(3, false, 10), withdrawal(3, false, 1_000));
    assert!(withdrawal(3, true, 10) + 1_000 < withdrawal(3, true, 1_000));
}

/// Ten times the purchases take about ten times the steps. A look through every report for each purchase would take about a hundred times as many.
#[test]
fn a_withdrawal_takes_steps_in_proportion_to_the_names_that_had_moved() {
    let (few, many) = (withdrawal(20, true, 1), withdrawal(200, true, 1));
    assert!(many < 15 * few, "{few} steps for 20 names, {many} for 200");
}
