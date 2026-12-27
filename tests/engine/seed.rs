//! Puts an account made by hand and a file import into a data folder, as an engine stored them before version one took everything from Plaid. No command makes them now, so the rows are written straight into the database that `bagang serve` made, each with its batch and its journal entry.

use crate::common::Folders;
use rusqlite::{Connection, Transaction, TransactionBehavior, params};
use serde_json::{Value, json};

/// A purchase or a deposit of a file: its posted date, its amount in cents, positive when money left the account, and its description.
pub type Row<'a> = (&'a str, i64, &'a str);

/// Stores an open account named `name`, and returns its identifier as a command takes it.
pub fn account(folders: &Folders, name: &str) -> String {
    in_batch(folders, "create_account", |tx, batch, _| {
        tx.execute("INSERT INTO accounts (name) VALUES (?1)", params![name])
            .unwrap();
        let account = tx.last_insert_rowid();
        let made = json!({"name": name, "institution": null, "last_four": null, "closed": false});
        tx.execute(
            "INSERT INTO journal_entries (batch_id, account_id, new_value) VALUES (?1, ?2, ?3)",
            params![batch, account, made.to_string()],
        )
        .unwrap();
        account.to_string()
    })
}

/// Stores a provider connection in the Sandbox, removed when `removed`, and two accounts of `institution` that it supplies, and returns the connection's identifier as a command takes it.
pub fn bank(folders: &Folders, institution: Option<&str>, removed: bool) -> String {
    in_batch(folders, "connect_bank", |tx, batch, now| {
        let item = format!("item-{batch}");
        tx.execute(
            "INSERT INTO provider_connections (environment, provider_item, access_token, created_batch_id, removed_at) VALUES ('sandbox', ?1, ?2, ?3, ?4)",
            params![item, format!("sentinel-token-{batch}"), batch, removed.then_some(now)],
        )
        .unwrap();
        let connection = tx.last_insert_rowid();
        for name in ["Checking", "Savings"] {
            tx.execute(
                "INSERT INTO accounts (name, institution, closed, provider_connection_id, provider_account) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![name, institution, removed, connection, format!("{name}-{batch}")],
            )
            .unwrap();
        }
        connection.to_string()
    })
}

/// Records that the connection `bank` sent its whole history and that its last successful sync is of this moment.
pub fn synced(folders: &Folders, bank: &str) {
    let conn = Connection::open(folders.data.join("bagang.db")).unwrap();
    let changed = conn
        .execute(
            "UPDATE provider_connections SET history_complete = 1, last_ok_at = (SELECT created_at FROM batches WHERE batches.id = created_batch_id) WHERE id = ?1",
            params![bank],
        )
        .unwrap();
    assert_eq!(changed, 1);
}

/// Stores an open refusal of a purchase that the connection `bank` sent for an account the engine does not know.
pub fn refusal(folders: &Folders, bank: &str) {
    let bank: i64 = bank.parse().unwrap();
    in_batch(folders, "provider_sync", |tx, batch, _| {
        let refused = json!({
            "connection": bank,
            "source_identifier": format!("SENTINEL-{batch}"),
            "provider_account": "SENTINEL-ACCOUNT",
            "amount_text": "12.34",
            "posted_date": "2026-03-02",
            "reason": "unknown_account",
        });
        tx.execute(
            "INSERT INTO refused_transactions (provider_connection_id, source_identifier, provider_account, amount_text, posted_date, reason, refused_batch_id) VALUES (?1, ?2, 'SENTINEL-ACCOUNT', '12.34', '2026-03-02', 'unknown_account', ?3)",
            params![bank, format!("SENTINEL-{batch}"), batch],
        )
        .unwrap();
        tx.execute(
            "INSERT INTO journal_entries (batch_id, refused_transaction_id, new_value) VALUES (?1, ?2, ?3)",
            params![batch, tx.last_insert_rowid(), refused.to_string()],
        )
        .unwrap();
    });
}

/// Stores a file import into `account` that added a transaction for each of `added` and reported again each transaction of `linked`, and returns its identifier as a command takes it.
pub fn import(folders: &Folders, account: &str, added: &[Row], linked: &[i64]) -> String {
    let account: i64 = account.parse().unwrap();
    in_batch(folders, "import_file", |tx, batch, now| {
        tx.execute(
            "INSERT INTO file_imports (account_id, file_name, format, imported_at) VALUES (?1, 'december.csv', 'csv', ?2)",
            params![account, now],
        )
        .unwrap();
        let import = tx.last_insert_rowid();
        let made = json!({
            "account": account,
            "file_name": "december.csv",
            "format": "csv",
            "imported_at": now,
            "excluded": false,
        });
        tx.execute(
            "INSERT INTO journal_entries (batch_id, file_import_id, new_value) VALUES (?1, ?2, ?3)",
            params![batch, import, made.to_string()],
        )
        .unwrap();
        for row in added {
            let transaction = add(tx, batch, account, row);
            link(tx, batch, import, transaction);
        }
        for transaction in linked {
            link(tx, batch, import, *transaction);
        }
        import.to_string()
    })
}

/// Runs `change` in one database transaction with a new owner batch of `operation`, giving it the batch and the time in milliseconds.
fn in_batch<T>(
    folders: &Folders,
    operation: &str,
    change: impl FnOnce(&Transaction, i64, i64) -> T,
) -> T {
    let mut conn = Connection::open(folders.data.join("bagang.db")).unwrap();
    conn.pragma_update(None, "foreign_keys", true).unwrap();
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap();
    let now = i64::try_from(now.as_millis()).unwrap();
    tx.execute(
        "INSERT INTO batches (created_at, actor, operation) VALUES (?1, 'owner', ?2)",
        params![now, operation],
    )
    .unwrap();
    let batch = tx.last_insert_rowid();
    let changed = change(&tx, batch, now);
    tx.commit().unwrap();
    changed
}

/// Stores a posted transaction of `account` and returns its identifier.
fn add(tx: &Transaction, batch: i64, account: i64, row: &Row) -> i64 {
    let (posted_date, amount, description) = row;
    tx.execute(
        "INSERT INTO transactions (account_id, amount, posted_date, description, state) VALUES (?1, ?2, ?3, ?4, 'posted')",
        params![account, amount, posted_date, description],
    )
    .unwrap();
    let transaction = tx.last_insert_rowid();
    let made = json!({
        "account": account,
        "amount": amount,
        "posted_date": posted_date,
        "authorized_date": null,
        "description": description,
        "state": "posted",
    });
    tx.execute(
        "INSERT INTO journal_entries (batch_id, transaction_id, new_value) VALUES (?1, ?2, ?3)",
        params![batch, transaction, made.to_string()],
    )
    .unwrap();
    transaction
}

/// Links `transaction` to `import`. A CSV row has no identifier of its own.
fn link(tx: &Transaction, batch: i64, import: i64, transaction: i64) {
    tx.execute(
        "INSERT INTO transaction_links (transaction_id, file_import_id) VALUES (?1, ?2)",
        params![transaction, import],
    )
    .unwrap();
    let link = tx.last_insert_rowid();
    let made = json!({"transaction": transaction, "file_import": import, "source_identifier": Value::Null});
    tx.execute(
        "INSERT INTO journal_entries (batch_id, transaction_link_id, new_value) VALUES (?1, ?2, ?3)",
        params![batch, link, made.to_string()],
    )
    .unwrap();
}
