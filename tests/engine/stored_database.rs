//! Makes the stored database of a release: the test data that every file in `tests/upgrades` holds, then one made-up bank connection that the engine reads from the stand-in for Plaid.

use crate::common::{Folders, Server, create_key, point_at, stdout, wait_until};
use crate::stand_in::{Listener, name_stand_in, placeholders, store_keys};
use serde_json::{Value, json};
use std::cell::Cell;
use std::{fs, io::Write};

/// One transaction of the bank: number, account, amount, day of December 2026, bank text, and whether it is pending. A positive amount is money that left the account.
type Row = (u8, &'static str, f64, u8, &'static str, bool);

/// The bank's first update, in two pages. Rows 2 and 3 are two equal purchases, and both count. Row 7 is refused: three decimal places are not exact cents.
const PAGES: [&[Row]; 2] = [
    &[
        (1, "checking", 72.10, 1, "GROCERY STORE 1700", false),
        (2, "checking", 4.75, 2, "COFFEE SHOP", false),
        (3, "checking", 4.75, 2, "COFFEE SHOP", false),
        (4, "checking", 12.00, 5, "PARKING GARAGE", true),
    ],
    &[
        (5, "card", 31.99, 3, "BOOK STORE 22", false),
        (6, "card", -10.00, 4, "BOOK STORE 22", false),
        (7, "card", 9.995, 4, "FUEL STATION 9", false),
    ],
];

/// Plaid's answer with page `page` of the update, counted from 0.
fn sync_page(page: usize) -> String {
    let transaction = |&(number, account, amount, day, name, pending): &Row| {
        let date = format!("2026-12-{day:02}");
        json!({
            "transaction_id": format!("transaction-placeholder-{number}"), "account_id": format!("account-{account}-1"),
            "amount": amount, "iso_currency_code": "USD", "date": date, "authorized_date": date,
            "name": name, "pending": pending,
        })
    };
    json!({
        "accounts": [], "modified": [], "removed": [],
        "added": PAGES[page].iter().map(transaction).collect::<Vec<_>>(),
        "next_cursor": format!("cursor-placeholder-{}", page + 1),
        "has_more": page + 1 < PAGES.len(),
        "transactions_update_status": "HISTORICAL_UPDATE_COMPLETE",
        "request_id": "request-placeholder",
    })
    .to_string()
}

/// Runs one command with `key`, which must succeed, and returns its answer.
fn run(folders: &Folders, key: &str, args: &[&str]) -> Value {
    let mut command = folders.command(args);
    let output = command.env("BAGANG_API_KEY", key).output().unwrap();
    assert!(output.status.success(), "{output:?}");
    serde_json::from_str(&stdout(&output)).unwrap()
}

#[test]
#[ignore = "makes the stored database of a release; run by hand when a release is made"]
fn makes_the_stored_database_of_a_release() {
    let file = std::env::var("BAGANG_STORED_DATABASE").expect("names the file to make");
    let folders = Folders::new();
    let page = Cell::new(0);
    let stand_in = Listener::start(move |path| match path {
        "/transactions/sync" => {
            let body = sync_page(page.replace(page.get() + 1));
            ("200 OK".to_owned(), body)
        }
        _ => placeholders(path),
    });
    let start = || {
        name_stand_in(&folders, &stand_in.address);
        let server = Server::start(&folders);
        point_at(&folders, &server);
        server
    };
    let server = start();

    // The test data that every stored database begins with.
    let sorter = create_key(&folders, "sorter-agent", "sorter");
    let reader = create_key(&folders, "reader-agent", "read-only");
    let full = create_key(&folders, "full-agent", "full");
    let category = create_key(&folders, "category-agent", "full");
    for (name, kind) in [("Coffee shops", "spending"), ("Side gigs", "income")] {
        run(
            &folders,
            &category,
            &["category", "create", name, "--kind", kind],
        );
    }
    assert!(folders.run(&["key", "remove", "2"]).status.success());

    // The bank. The engine looks for a bank to read when it starts, so a restart reads it at once.
    assert!(store_keys(&folders).status.success());
    assert!(folders.run(&["bank", "connect"]).status.success());
    assert!(server.stop().success());
    let server = start();
    let transactions = || run(&folders, &full, &["find"])["data"]["transactions"].take();
    assert!(wait_until(|| transactions().as_array().unwrap().len() == 6));

    // Transaction 1 is the purchase at the grocery store, and category 1 is Groceries.
    run(
        &folders,
        &sorter,
        &["classify", "1", "--category", "1", "--only-this"],
    );
    assert!(server.stop().success());

    // The second page was asked for with the bookmark of the first.
    let mut syncs = stand_in.received();
    syncs.retain(|request| request.path == "/transactions/sync");
    assert_eq!(syncs.len(), 2, "{syncs:?}");
    assert!(syncs[1].text.contains("cursor-placeholder-1"), "{syncs:?}");

    assert!(!folders.data.join("bagang.db-wal").exists());
    let database = fs::read(folders.data.join("bagang.db")).unwrap();
    for secret in [&sorter, &reader, &full, &category, "sentinel"] {
        let mut parts = database.windows(secret.len());
        assert!(
            !parts.any(|part| part == secret.as_bytes()),
            "a secret is in the database"
        );
    }
    // A stored database is never replaced.
    fs::File::create_new(file)
        .unwrap()
        .write_all(&database)
        .unwrap();
}
