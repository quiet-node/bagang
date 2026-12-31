//! What the database holds, read for tests outside this module, which never name rusqlite.

use rusqlite::Connection;
use std::path::Path;

/// A stored batch: its actor and its operation, in the order written.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct StoredBatch {
    pub(crate) actor: String,
    pub(crate) operation: String,
}

/// Every batch in the database at `path`.
pub(crate) fn batches(path: &Path) -> Vec<StoredBatch> {
    let conn = Connection::open(path).unwrap();
    let mut statement = conn
        .prepare("SELECT actor, operation FROM batches ORDER BY id")
        .unwrap();
    statement
        .query_map([], |row| {
            Ok(StoredBatch {
                actor: row.get(0)?,
                operation: row.get(1)?,
            })
        })
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

/// The new value of every journal entry, as stored JSON text or none, in the order written.
pub(crate) fn entry_values(path: &Path) -> Vec<Option<String>> {
    let conn = Connection::open(path).unwrap();
    let mut statement = conn
        .prepare("SELECT new_value FROM journal_entries ORDER BY id")
        .unwrap();
    statement
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

/// The stored hash of every key, in the order created.
pub(crate) fn key_hashes(path: &Path) -> Vec<Vec<u8>> {
    let conn = Connection::open(path).unwrap();
    let mut statement = conn.prepare("SELECT hash FROM keys ORDER BY id").unwrap();
    statement
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

/// The journal mode stored in the database file at `path`, read without changing it.
pub(crate) fn journal_mode(path: &Path) -> String {
    let conn =
        Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    conn.pragma_query_value(None, "journal_mode", |row| row.get(0))
        .unwrap()
}

/// The identifier of every batch in the database at `path`, in order.
pub(crate) fn batch_ids(path: &Path) -> Vec<i64> {
    let conn = Connection::open(path).unwrap();
    let mut statement = conn.prepare("SELECT id FROM batches ORDER BY id").unwrap();
    statement
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

/// Removes every scheduled job's stored run, as a write that failed to record it leaves the state.
pub(crate) fn forget_jobs(path: &Path) {
    let conn = Connection::open(path).unwrap();
    conn.execute("DELETE FROM scheduled_jobs", []).unwrap();
}

/// How many scheduled jobs have a stored run.
pub(crate) fn jobs_run(path: &Path) -> i64 {
    let conn = Connection::open(path).unwrap();
    conn.query_row("SELECT count(*) FROM scheduled_jobs", [], |row| row.get(0))
        .unwrap()
}

/// Marks the provider connection of the item `provider_item` removed, as `bagang bank remove` does.
pub(crate) fn remove_connection(path: &Path, provider_item: &str) {
    let conn = Connection::open(path).unwrap();
    conn.execute(
        "UPDATE provider_connections SET removed_at = 1 WHERE provider_item = ?1",
        [provider_item],
    )
    .unwrap();
}

impl super::Database {
    /// Finishes the repair stored as sign-in `id`, as the watcher that read it does.
    pub(crate) fn finish_repair(
        &self,
        id: super::SignInId,
        now: jiff::Timestamp,
    ) -> super::Reply<Result<super::RepairEnd, super::StorageError>> {
        let conn = Connection::open(self.path()).unwrap();
        let session = super::Reader { conn: &conn }.sign_in(id).unwrap().unwrap();
        self.finish_repair_of(&session, now)
    }
}

/// Every category request's identifier and state, in the order made.
pub(crate) fn category_requests(path: &Path) -> Vec<(i64, String)> {
    let conn = Connection::open(path).unwrap();
    let mut statement = conn
        .prepare("SELECT id, state FROM category_requests ORDER BY id")
        .unwrap();
    statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

/// Sets the schema version of the database at `path`, as a newer or older engine would leave it.
pub(crate) fn set_user_version(path: &Path, version: u32) {
    let conn = Connection::open(path).unwrap();
    conn.pragma_update(None, "user_version", version).unwrap();
}

/// The schema version of the database at `path`.
pub(crate) fn user_version(path: &Path) -> u32 {
    let conn =
        Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    conn.pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap()
}

/// Adds the category `name` of `kind`, as an approved request will.
pub(crate) fn add_category(path: &Path, name: &str, kind: &str) {
    let conn = Connection::open(path).unwrap();
    conn.execute(
        "INSERT INTO categories (name, folded_name, kind) VALUES (?1, ?2, ?3)",
        rusqlite::params![name, super::categories::fold(name), kind],
    )
    .unwrap();
}

/// Marks the category `from` as merged into `into`, as an approved merge will.
pub(crate) fn merge_category(path: &Path, from: i64, into: i64) {
    let conn = Connection::open(path).unwrap();
    conn.execute(
        "UPDATE categories SET merged_into_category_id = ?2 WHERE id = ?1",
        rusqlite::params![from, into],
    )
    .unwrap();
}

/// Every category's identifier, name, and kind, merged ones included, in the order made.
pub(crate) fn categories(path: &Path) -> Vec<(i64, String, String)> {
    let conn = Connection::open(path).unwrap();
    let mut statement = conn
        .prepare("SELECT id, name, kind FROM categories ORDER BY id")
        .unwrap();
    statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

/// Every category's name, folded name, and the category it was merged into, in the order made.
pub(crate) fn folded_names(path: &Path) -> Vec<(String, String, Option<i64>)> {
    let conn = Connection::open(path).unwrap();
    let mut statement = conn
        .prepare("SELECT name, folded_name, merged_into_category_id FROM categories ORDER BY id")
        .unwrap();
    statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

// Connections, accounts and transactions, made and read for tests until the connect command of #31 exists.

/// When a connection of [`add_connection`] was made, in milliseconds: the time the tests of the notices count from.
pub(crate) const CONNECTED_AT: i64 = 1_765_000_000_000;

/// Adds a provider connection in the Sandbox, made by an owner batch of its own, and returns its identifier.
pub(crate) fn add_connection(
    path: &Path,
    provider_item: &str,
    access_token: &str,
) -> super::ConnectionId {
    let conn = Connection::open(path).unwrap();
    conn.execute(
        "INSERT INTO batches (created_at, actor, operation) VALUES (?1, 'owner', 'connect_bank')",
        [CONNECTED_AT],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO provider_connections (environment, provider_item, access_token, created_batch_id)
         VALUES ('sandbox', ?1, ?2, last_insert_rowid())",
        rusqlite::params![provider_item, access_token],
    )
    .unwrap();
    super::ConnectionId(conn.last_insert_rowid())
}

/// Adds a provider connection in the Sandbox, made at `connected_at`, with `accounts` open accounts of `institution`, and returns its identifier.
pub(crate) fn add_bank(
    path: &Path,
    provider_item: &str,
    institution: Option<&str>,
    accounts: usize,
    connected_at: i64,
) -> super::ConnectionId {
    let mut conn = Connection::open(path).unwrap();
    let tx = conn.transaction().unwrap();
    tx.execute(
        "INSERT INTO batches (created_at, actor, operation) VALUES (?1, 'owner', 'connect_bank')",
        [connected_at],
    )
    .unwrap();
    tx.execute(
        "INSERT INTO provider_connections (environment, provider_item, access_token, created_batch_id)
         VALUES ('sandbox', ?1, 'sentinel-access-token', last_insert_rowid())",
        [provider_item],
    )
    .unwrap();
    let connection = tx.last_insert_rowid();
    for number in 0..accounts {
        tx.execute(
            "INSERT INTO accounts (name, institution, provider_account, provider_connection_id)
             VALUES ('Checking', ?1, ?2, ?3)",
            rusqlite::params![institution, format!("{provider_item}-{number}"), connection],
        )
        .unwrap();
    }
    tx.commit().unwrap();
    super::ConnectionId(connection)
}

/// Adds an account of `connection` whose provider identifier is `provider_account`.
pub(crate) fn add_account(
    path: &Path,
    connection: super::ConnectionId,
    provider_account: &str,
) -> super::AccountId {
    let conn = Connection::open(path).unwrap();
    conn.execute(
        "INSERT INTO accounts (name, provider_account, provider_connection_id) VALUES ('Checking', ?1, ?2)",
        rusqlite::params![provider_account, connection.0],
    )
    .unwrap();
    super::AccountId(conn.last_insert_rowid())
}

/// Stores that the lists of `connection` have left out `account` since `since`, and that the newest one came at `answered`.
pub(crate) fn set_left_out(
    path: &Path,
    connection: super::ConnectionId,
    account: super::AccountId,
    since: jiff::Timestamp,
    answered: jiff::Timestamp,
) {
    let conn = Connection::open(path).unwrap();
    for (update, at, id) in [
        (
            "UPDATE accounts SET unlisted_since = ?1 WHERE id = ?2",
            since,
            account.0,
        ),
        (
            "UPDATE provider_connections SET list_answered_at = ?1 WHERE id = ?2",
            answered,
            connection.0,
        ),
    ] {
        assert_eq!(conn.execute(update, [at.as_millisecond(), id]).unwrap(), 1);
    }
}

/// Since when the lists of its bank leave out `account`, and when the newest list came, in milliseconds since the Unix epoch.
pub(crate) fn list_times(path: &Path, account: super::AccountId) -> (Option<i64>, Option<i64>) {
    Connection::open(path)
        .unwrap()
        .query_row(
            "SELECT unlisted_since, list_answered_at FROM accounts
             LEFT JOIN provider_connections ON provider_connections.id = provider_connection_id
             WHERE accounts.id = ?1",
            [account.0],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap()
}

/// Adds a closed account named `name` of `institution` ending in `last_four`, with no connection, as a removed connection or an owner's close leaves one.
pub(crate) fn add_closed_account(
    path: &Path,
    name: &str,
    institution: &str,
    last_four: &str,
) -> super::AccountId {
    let conn = Connection::open(path).unwrap();
    conn.execute(
        "INSERT INTO accounts (name, institution, last_four, closed) VALUES (?1, ?2, ?3, 1)",
        rusqlite::params![name, institution, last_four],
    )
    .unwrap();
    super::AccountId(conn.last_insert_rowid())
}

/// Journals that `account` names the provider's `provider_account` of `connection` as its feed, as a sign-in does. A closed account of a connection that is still there names it no more, as after a correction that took the feed away.
pub(crate) fn journal_feed(
    path: &Path,
    account: super::AccountId,
    connection: super::ConnectionId,
    provider_account: &str,
) {
    let conn = Connection::open(path).unwrap();
    let journal = |connection: serde_json::Value, provider_account: serde_json::Value| {
        conn.execute(
            "INSERT INTO batches (created_at, actor, operation) VALUES (0, 'owner', 'connect_bank')",
            [],
        )
        .unwrap();
        let batch = conn.last_insert_rowid();
        for (field, value) in [
            ("provider_connection", connection),
            ("provider_account", provider_account),
        ] {
            conn.execute(
                "INSERT INTO journal_entries (batch_id, account_id, field, new_value) VALUES (?1, ?2, ?3, ?4)",
                rusqlite::params![batch, account.0, field, value.to_string()],
            )
            .unwrap();
        }
    };
    journal(connection.0.into(), provider_account.into());
    let left: bool = conn
        .query_row(
            "SELECT closed AND EXISTS (SELECT 1 FROM provider_connections WHERE id = ?2 AND removed_at IS NULL)
             FROM accounts WHERE id = ?1",
            [account.0, connection.0],
            |row| row.get(0),
        )
        .unwrap();
    if left {
        journal(serde_json::Value::Null, serde_json::Value::Null);
    }
}

/// Opens the closed `account` again with `provider_account` of a new connection as its feed, as a sign-in does. A test that needs a closed account of a bank removes this connection next and then calls [`name_as`].
pub(crate) fn earlier_connection(
    path: &Path,
    account: super::AccountId,
    provider_account: &str,
) -> super::ConnectionId {
    let item = format!("item-of-{provider_account}");
    let earlier = add_connection(path, &item, "sentinel-access-token-earlier");
    Connection::open(path)
        .unwrap()
        .execute(
            "UPDATE accounts SET closed = 0, provider_connection_id = ?1, provider_account = ?2 WHERE id = ?3",
            rusqlite::params![earlier.0, provider_account, account.0],
        )
        .unwrap();
    journal_feed(path, account, earlier, provider_account);
    earlier
}

/// Gives the removed connection `earlier` the bank of `like`. A bank has one live connection at most, so this comes after the removal.
pub(crate) fn name_as(path: &Path, earlier: super::ConnectionId, like: super::ConnectionId) {
    Connection::open(path)
        .unwrap()
        .execute(
            "UPDATE provider_connections SET provider_institution = (
                 SELECT provider_institution FROM provider_connections WHERE id = ?1
             ) WHERE id = ?2",
            [like.0, earlier.0],
        )
        .unwrap();
}

/// Every sign-in session's state, and whether it holds an access token, in the order made.
pub(crate) fn sign_ins(path: &Path) -> Vec<(String, bool)> {
    let conn = Connection::open(path).unwrap();
    let mut statement = conn
        .prepare("SELECT state, access_token IS NOT NULL FROM sign_in_sessions ORDER BY id")
        .unwrap();
    statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

/// An account's name, institution, last four digits, whether it is closed, and its connection and provider identifier.
pub(crate) type AccountRow = (
    String,
    Option<String>,
    Option<String>,
    bool,
    Option<i64>,
    Option<String>,
);

/// Every account's row, in the order made.
pub(crate) fn account_rows(path: &Path) -> Vec<AccountRow> {
    let conn = Connection::open(path).unwrap();
    let mut statement = conn
        .prepare(
            "SELECT name, institution, last_four, closed, provider_connection_id, provider_account FROM accounts ORDER BY id",
        )
        .unwrap();
    statement
        .query_map([], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
                row.get(5)?,
            ))
        })
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

/// Makes every later attempt to hold a sign-in's connection fail, as a write that fails would.
pub(crate) fn fail_sign_in_answers(path: &Path) {
    Connection::open(path)
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER test_fail_answer BEFORE UPDATE OF state ON sign_in_sessions
             WHEN NEW.state = 'answering'
             BEGIN SELECT RAISE(ABORT, 'injected failure'); END;",
        )
        .unwrap();
}

/// Removes the failure [`fail_sign_in_answers`] made.
pub(crate) fn stop_failing_sign_in_answers(path: &Path) {
    Connection::open(path)
        .unwrap()
        .execute_batch("DROP TRIGGER test_fail_answer")
        .unwrap();
}

/// Makes every later answer to a category request fail, as a write that fails would.
pub(crate) fn fail_category_request_answers(path: &Path) {
    Connection::open(path)
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER test_fail_request_answer BEFORE UPDATE OF state ON category_requests
             BEGIN SELECT RAISE(ABORT, 'injected failure'); END;",
        )
        .unwrap();
}

/// Removes the failure [`fail_category_request_answers`] made.
pub(crate) fn stop_failing_category_request_answers(path: &Path) {
    Connection::open(path)
        .unwrap()
        .execute_batch("DROP TRIGGER test_fail_request_answer")
        .unwrap();
}

/// Adds a spending category and returns its identifier.
pub(crate) fn add_spending_category(path: &Path, name: &str) -> i64 {
    add_category(path, name, "spending");
    let conn = Connection::open(path).unwrap();
    conn.query_row("SELECT id FROM categories WHERE name = ?1", [name], |row| {
        row.get(0)
    })
    .unwrap()
}

/// Gives the transaction `transaction` the category `category` in a batch of its own, as a classify by an agent would, and returns that batch.
pub(crate) fn classify(
    path: &Path,
    transaction: super::TransactionId,
    category: i64,
) -> super::BatchId {
    let conn = Connection::open(path).unwrap();
    conn.execute(
        "INSERT INTO batches (created_at, actor, operation) VALUES (2, 'owner', 'classify')",
        [],
    )
    .unwrap();
    let batch = conn.last_insert_rowid();
    conn.execute(
        "UPDATE transactions SET category_id = ?1, category_set_by_batch_id = ?2 WHERE id = ?3",
        rusqlite::params![category, batch, transaction.0],
    )
    .unwrap();
    super::BatchId(batch)
}

/// A stored transaction, with the provider identifiers of its links.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct StoredTransaction {
    pub(crate) id: super::TransactionId,
    pub(crate) account: super::AccountId,
    pub(crate) amount: i64,
    pub(crate) posted_date: String,
    pub(crate) authorized_date: Option<String>,
    pub(crate) description: String,
    pub(crate) state: String,
    pub(crate) replaced_pending: Option<super::TransactionId>,
    pub(crate) category: Option<i64>,
    pub(crate) category_set_by: Option<super::BatchId>,
    pub(crate) category_set_by_rule: Option<super::RuleId>,
    pub(crate) counted: bool,
}

/// Every transaction, in the order stored.
pub(crate) fn transactions(path: &Path) -> Vec<StoredTransaction> {
    let conn = Connection::open(path).unwrap();
    let mut statement = conn
        .prepare(
            "SELECT id, account_id, amount, posted_date, authorized_date, description, state, replaced_pending_id,
                    category_id, category_set_by_batch_id, category_set_by_rule_id,
                    EXISTS (SELECT 1 FROM counted_transactions WHERE counted_transactions.id = transactions.id)
             FROM transactions ORDER BY id",
        )
        .unwrap();
    statement
        .query_map([], |row| {
            Ok(StoredTransaction {
                id: super::TransactionId(row.get(0)?),
                account: super::AccountId(row.get(1)?),
                amount: row.get(2)?,
                posted_date: row.get(3)?,
                authorized_date: row.get(4)?,
                description: row.get(5)?,
                state: row.get(6)?,
                replaced_pending: row.get::<_, Option<i64>>(7)?.map(super::TransactionId),
                category: row.get(8)?,
                category_set_by: row.get::<_, Option<i64>>(9)?.map(super::BatchId),
                category_set_by_rule: row.get::<_, Option<i64>>(10)?.map(super::RuleId),
                counted: row.get(11)?,
            })
        })
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

/// A stored link: the transaction, the provider identifier, and whether its source removed it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct StoredLink {
    pub(crate) transaction: super::TransactionId,
    pub(crate) connection: super::ConnectionId,
    pub(crate) identifier: String,
    pub(crate) removed: bool,
}

/// Every link, in the order stored.
pub(crate) fn links(path: &Path) -> Vec<StoredLink> {
    let conn = Connection::open(path).unwrap();
    let mut statement = conn
        .prepare(
            "SELECT transaction_id, provider_connection_id, source_identifier, removed_at IS NOT NULL
             FROM transaction_links ORDER BY id",
        )
        .unwrap();
    statement
        .query_map([], |row| {
            Ok(StoredLink {
                transaction: super::TransactionId(row.get(0)?),
                connection: super::ConnectionId(row.get(1)?),
                identifier: row.get(2)?,
                removed: row.get(3)?,
            })
        })
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

/// A stored connection's bookkeeping.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct StoredConnection {
    pub(crate) cursor: String,
    pub(crate) history_complete: bool,
    pub(crate) last_ok_at: Option<i64>,
    pub(crate) last_error: Option<String>,
    pub(crate) removed_at: Option<i64>,
}

pub(crate) fn connection(path: &Path, id: super::ConnectionId) -> StoredConnection {
    let conn = Connection::open(path).unwrap();
    conn.query_row(
        "SELECT cursor, history_complete, last_ok_at, last_error, removed_at FROM provider_connections WHERE id = ?1",
        [id.0],
        |row| {
            Ok(StoredConnection {
                cursor: row.get(0)?,
                history_complete: row.get(1)?,
                last_ok_at: row.get(2)?,
                last_error: row.get(3)?,
                removed_at: row.get(4)?,
            })
        },
    )
    .unwrap()
}

/// A connection's identifier at the provider, and its stored consent end in milliseconds.
pub(crate) fn item_and_consent(path: &Path, id: super::ConnectionId) -> (String, Option<i64>) {
    let conn = Connection::open(path).unwrap();
    conn.query_row(
        "SELECT provider_item, consent_expires_at FROM provider_connections WHERE id = ?1",
        [id.0],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )
    .unwrap()
}

/// When a connection was learned to need repair, and when it was last repaired.
pub(crate) fn repair_times(path: &Path, id: super::ConnectionId) -> (Option<i64>, Option<i64>) {
    let conn = Connection::open(path).unwrap();
    conn.query_row(
        "SELECT repair_needed_at, repaired_at FROM provider_connections WHERE id = ?1",
        [id.0],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )
    .unwrap()
}

/// A connection's access token and Plaid identifier as stored, and how many connections are stored.
pub(crate) fn stored_token(path: &Path, id: super::ConnectionId) -> (String, String, i64) {
    let conn = Connection::open(path).unwrap();
    let (token, item) = conn
        .query_row(
            "SELECT access_token, provider_item FROM provider_connections WHERE id = ?1",
            [id.0],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    let count = conn
        .query_row("SELECT count(*) FROM provider_connections", [], |row| {
            row.get(0)
        })
        .unwrap();
    (token, item, count)
}

/// Whether the account `id` is closed.
pub(crate) fn account_closed(path: &Path, id: super::AccountId) -> bool {
    let conn = Connection::open(path).unwrap();
    conn.query_row("SELECT closed FROM accounts WHERE id = ?1", [id.0], |row| {
        row.get(0)
    })
    .unwrap()
}

/// A stored journal entry: its batch, the column that names its record and the record, its field, and its values as JSON text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct StoredEntry {
    pub(crate) batch: i64,
    pub(crate) record: (&'static str, i64),
    pub(crate) field: Option<String>,
    pub(crate) old: Option<String>,
    pub(crate) new: Option<String>,
}

/// Every journal entry, in the order written.
pub(crate) fn entries(path: &Path) -> Vec<StoredEntry> {
    let conn = Connection::open(path).unwrap();
    let mut statement = conn
        .prepare(
            "SELECT batch_id, key_id, category_request_id, account_id, provider_connection_id, transaction_id,
                    transaction_link_id, file_import_id, rule_id, category_id, refused_transaction_id, field, old_value,
                    new_value
             FROM journal_entries ORDER BY id",
        )
        .unwrap();
    statement
        .query_map([], |row| {
            let columns = [
                "key_id",
                "category_request_id",
                "account_id",
                "provider_connection_id",
                "transaction_id",
                "transaction_link_id",
                "file_import_id",
                "rule_id",
                "category_id",
                "refused_transaction_id",
            ];
            let mut record = None;
            for (index, column) in columns.into_iter().enumerate() {
                if let Some(id) = row.get::<_, Option<i64>>(index + 1)? {
                    record = Some((column, id));
                }
            }
            Ok(StoredEntry {
                batch: row.get(0)?,
                record: record.unwrap(),
                field: row.get(11)?,
                old: row.get(12)?,
                new: row.get(13)?,
            })
        })
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

/// Makes every later attempt to link a transaction whose provider identifier is `identifier` fail, as a write that fails partway through an update would.
pub(crate) fn fail_links_to(path: &Path, identifier: &str) {
    let conn = Connection::open(path).unwrap();
    conn.execute_batch(&format!(
        "CREATE TRIGGER test_fail_link BEFORE INSERT ON transaction_links
         WHEN NEW.source_identifier = '{identifier}'
         BEGIN SELECT RAISE(ABORT, 'injected failure'); END;"
    ))
    .unwrap();
}

/// Removes the failure [`fail_links_to`] made.
pub(crate) fn stop_failing_links(path: &Path) {
    let conn = Connection::open(path).unwrap();
    conn.execute_batch("DROP TRIGGER test_fail_link").unwrap();
}

// Transactions and rules for the work queue and classify, written with no journal entry, as the provider or an earlier batch would leave them.

/// Adds a transaction of 12.34 to `account`, an account of a provider connection, with a live link to that connection, and returns it.
pub(crate) fn add_transaction(
    path: &Path,
    account: super::AccountId,
    posted_date: &str,
    description: &str,
    state: &str,
) -> super::TransactionId {
    let conn = Connection::open(path).unwrap();
    conn.execute(
        "INSERT INTO transactions (account_id, amount, posted_date, description, state) VALUES (?1, 1234, ?2, ?3, ?4)",
        rusqlite::params![account.0, posted_date, description, state],
    )
    .unwrap();
    let id = conn.last_insert_rowid();
    conn.execute(
        "INSERT INTO transaction_links (transaction_id, provider_connection_id, provider_account, source_identifier)
         SELECT ?1, provider_connection_id, provider_account, 'transaction-' || ?1 FROM accounts WHERE id = ?2",
        rusqlite::params![id, account.0],
    )
    .unwrap();
    super::TransactionId(id)
}

/// Adds a transaction of `amount` cents to `account` as [`add_transaction`] does, and returns it.
pub(crate) fn add_amount(
    path: &Path,
    account: super::AccountId,
    amount: i64,
    state: &str,
) -> super::TransactionId {
    let transaction = add_transaction(path, account, "2026-12-01", "Purchase", state);
    let conn = Connection::open(path).unwrap();
    conn.execute(
        "UPDATE transactions SET amount = ?1 WHERE id = ?2",
        rusqlite::params![amount, transaction.0],
    )
    .unwrap();
    transaction
}

/// Gives `transaction` the category of `rule`, set by that rule, as a sweep of the rule would.
pub(crate) fn set_by_rule(path: &Path, transaction: super::TransactionId, rule: super::RuleId) {
    let conn = Connection::open(path).unwrap();
    conn.execute(
        "UPDATE transactions SET category_id = (SELECT category_id FROM rules WHERE id = ?1),
             category_set_by_batch_id = NULL, category_set_by_rule_id = ?1
         WHERE id = ?2",
        rusqlite::params![rule.0, transaction.0],
    )
    .unwrap();
}

/// The counted total in cents of each category that has counted transactions, and of each kind, read through the one counted predicate (ADR-0023 decision 29) as every total is.
pub(crate) fn counted_totals(
    path: &Path,
) -> (
    std::collections::BTreeMap<i64, i64>,
    std::collections::BTreeMap<String, i64>,
) {
    let conn = Connection::open(path).unwrap();
    let by_category = conn
        .prepare(
            "SELECT category_id, sum(amount) FROM counted_transactions
             WHERE category_id IS NOT NULL GROUP BY category_id",
        )
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    let by_kind = conn
        .prepare(
            "SELECT categories.kind, sum(amount) FROM counted_transactions
             JOIN categories ON categories.id = counted_transactions.category_id
             GROUP BY categories.kind",
        )
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    (by_category, by_kind)
}

/// The identifier of every account of a provider connection, in the order made.
pub(crate) fn provider_accounts(path: &Path) -> Vec<super::AccountId> {
    let conn = Connection::open(path).unwrap();
    let mut statement = conn
        .prepare("SELECT id FROM accounts WHERE provider_connection_id IS NOT NULL ORDER BY id")
        .unwrap();
    statement
        .query_map([], |row| row.get(0).map(super::AccountId))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

/// Marks every link of `transaction` removed by its source.
pub(crate) fn end_links(path: &Path, transaction: super::TransactionId) {
    let conn = Connection::open(path).unwrap();
    conn.execute(
        "UPDATE transaction_links SET removed_at = 1 WHERE transaction_id = ?1",
        [transaction.0],
    )
    .unwrap();
}

/// Adds a rule of `text` and `category`, made by a batch of its own, and returns it.
pub(crate) fn add_rule(path: &Path, text: &str, category: i64) -> super::RuleId {
    let conn = Connection::open(path).unwrap();
    conn.execute(
        "INSERT INTO batches (created_at, actor, operation) VALUES (3, 'owner', 'classify')",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO rules (text, folded_text, category_id, created_batch_id) VALUES (?1, ?2, ?3, last_insert_rowid())",
        rusqlite::params![text, crate::bank_text::RuleText::stored(text.to_owned()).folded(), category],
    )
    .unwrap();
    super::RuleId(conn.last_insert_rowid())
}

/// Takes `rule` out of force, as the undo of the batch that made it will.
pub(crate) fn undo_rule(path: &Path, rule: super::RuleId) {
    let conn = Connection::open(path).unwrap();
    conn.execute(
        "INSERT INTO batches (created_at, actor, operation) VALUES (4, 'owner', 'undo')",
        [],
    )
    .unwrap();
    conn.execute(
        "UPDATE rules SET undone_by_batch_id = last_insert_rowid() WHERE id = ?1",
        [rule.0],
    )
    .unwrap();
}

/// A stored rule.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct StoredRule {
    pub(crate) id: super::RuleId,
    pub(crate) text: String,
    pub(crate) folded_text: String,
    pub(crate) category: i64,
    pub(crate) in_force: bool,
}

/// Every rule, in the order made.
pub(crate) fn rules(path: &Path) -> Vec<StoredRule> {
    let conn = Connection::open(path).unwrap();
    let mut statement = conn
        .prepare("SELECT id, text, folded_text, category_id, undone_by_batch_id IS NULL FROM rules ORDER BY id")
        .unwrap();
    statement
        .query_map([], |row| {
            Ok(StoredRule {
                id: super::RuleId(row.get(0)?),
                text: row.get(1)?,
                folded_text: row.get(2)?,
                category: row.get(3)?,
                in_force: row.get(4)?,
            })
        })
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

/// Marks the transaction `transaction` as a duplicate of `of`, as the owner's mark-duplicate command will.
pub(crate) fn mark_duplicate(
    path: &Path,
    transaction: super::TransactionId,
    of: super::TransactionId,
) {
    Connection::open(path)
        .unwrap()
        .execute(
            "UPDATE transactions SET duplicate_of_id = ?1 WHERE id = ?2",
            rusqlite::params![of.0, transaction.0],
        )
        .unwrap();
}

/// The transaction each transaction is marked as a duplicate of, if any, in the order stored.
pub(crate) fn duplicates(path: &Path) -> Vec<Option<super::TransactionId>> {
    let conn = Connection::open(path).unwrap();
    let mut statement = conn
        .prepare("SELECT duplicate_of_id FROM transactions ORDER BY id")
        .unwrap();
    statement
        .query_map([], |row| {
            Ok(row.get::<_, Option<i64>>(0)?.map(super::TransactionId))
        })
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

/// The place in the upgrade steps of the one that ends every duplicate mark.
fn marks_step() -> usize {
    super::upgrade::STEPS
        .iter()
        .position(|step| step.sql.contains("'end_duplicate_marks'"))
        .unwrap()
}

/// Makes a database at `path` as it was before the step that ends every duplicate mark (issue #371), and returns its connection. The journal holds an entry for every mark, separation, exclusion and category its rows show. One account, one file import in force and one the owner's batch 9 excluded. 1 is posted and live. 2 is marked onto 1 and 3 onto 2, both posted and live. 4 is pending, live and marked onto 1. 5 is marked onto 1 and only the excluded import reports it. 6 is marked onto 1, posted, and holds a category the owner's batch 2 set. Batch 3 marked 3 onto 1, batch 4 separated the two, and batches 5 to 8 and 10 made the marks of 3, 2, 4, 5 and 6. Batch 11 separated 6 from 1, and batch 12 undid batch 11.
pub(super) fn marked_folder(path: &Path) -> Connection {
    let mut conn = Connection::open(path).unwrap();
    super::upgrade::run(&mut conn, &super::upgrade::STEPS[..marks_step()]).unwrap();
    conn.execute_batch(
        "INSERT INTO batches (id, created_at, actor, operation) VALUES
             (1, 1, 'owner', 'import_file'), (2, 2, 'owner', 'classify'), (3, 3, 'owner', 'mark_duplicate'),
             (4, 4, 'owner', 'separate_purchases'), (5, 5, 'owner', 'mark_duplicate'),
             (6, 6, 'owner', 'mark_duplicate'), (7, 7, 'owner', 'mark_duplicate'),
             (8, 8, 'owner', 'mark_duplicate'), (9, 9, 'owner', 'exclude_import'),
             (10, 10, 'owner', 'mark_duplicate'), (11, 11, 'owner', 'separate_purchases'),
             (12, 12, 'owner', 'undo');
         UPDATE batches SET undone_by_batch_id = 12 WHERE id = 11;
         INSERT INTO accounts (id, name) VALUES (1, 'Checking');
         INSERT INTO file_imports (id, account_id, file_name, format, imported_at, excluded) VALUES
             (1, 1, 'a.ofx', 'ofx', 1, 0), (2, 1, 'b.ofx', 'ofx', 1, 1);
         INSERT INTO transactions (id, account_id, amount, posted_date, description, state) VALUES
             (1, 1, 450, '2026-12-01', 'A', 'posted'), (2, 1, 450, '2026-12-01', 'A', 'posted'),
             (3, 1, 450, '2026-12-01', 'A', 'posted'), (4, 1, 450, '2026-12-01', 'A', 'pending'),
             (5, 1, 450, '2026-12-01', 'A', 'posted'), (6, 1, 700, '2026-12-02', 'B', 'posted');
         INSERT INTO transaction_links (transaction_id, file_import_id, source_identifier) VALUES
             (1, 1, 'F-1'), (2, 1, 'F-2'), (3, 1, 'F-3'), (4, 1, 'F-4'), (5, 2, 'F-5'), (6, 1, 'F-6');
         UPDATE transactions SET category_id = 1, category_set_by_batch_id = 2 WHERE id = 6;
         UPDATE transactions SET duplicate_of_id = 1 WHERE id IN (2, 4, 5, 6);
         UPDATE transactions SET duplicate_of_id = 2 WHERE id = 3;
         INSERT INTO journal_entries (batch_id, transaction_id, field, old_value, new_value) VALUES
             (2, 6, 'category', NULL, '{\"category\":1,\"set_by\":{\"batch\":2}}'),
             (3, 3, 'duplicate_of', NULL, '1'), (4, 3, 'duplicate_of', '1', NULL),
             (5, 3, 'duplicate_of', NULL, '2'), (6, 2, 'duplicate_of', NULL, '1'),
             (7, 4, 'duplicate_of', NULL, '1'), (8, 5, 'duplicate_of', NULL, '1'),
             (10, 6, 'duplicate_of', NULL, '1'), (11, 6, 'duplicate_of', '1', NULL),
             (12, 6, 'duplicate_of', NULL, '1');
         INSERT INTO journal_entries (batch_id, file_import_id, field, old_value, new_value) VALUES
             (9, 2, 'excluded', 'false', 'true');",
    )
    .unwrap();
    conn
}

/// A stored file import.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct StoredImport {
    pub(crate) id: super::ImportId,
    pub(crate) account: super::AccountId,
    pub(crate) file_name: String,
    pub(crate) format: String,
    pub(crate) imported_at: i64,
    pub(crate) excluded: bool,
}

/// Every file import, in the order made.
pub(crate) fn file_imports(path: &Path) -> Vec<StoredImport> {
    let conn = Connection::open(path).unwrap();
    let mut statement = conn
        .prepare(
            "SELECT id, account_id, file_name, format, imported_at, excluded FROM file_imports ORDER BY id",
        )
        .unwrap();
    statement
        .query_map([], |row| {
            Ok(StoredImport {
                id: super::ImportId(row.get(0)?),
                account: super::AccountId(row.get(1)?),
                file_name: row.get(2)?,
                format: row.get(3)?,
                imported_at: row.get(4)?,
                excluded: row.get(5)?,
            })
        })
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

/// A stored link from a file import: the transaction, the import, and the bank's identifier when the file holds one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct StoredFileLink {
    pub(crate) transaction: super::TransactionId,
    pub(crate) import: super::ImportId,
    pub(crate) identifier: Option<String>,
}

/// Every link from a file import, in the order stored.
pub(crate) fn file_links(path: &Path) -> Vec<StoredFileLink> {
    let conn = Connection::open(path).unwrap();
    let mut statement = conn
        .prepare(
            "SELECT transaction_id, file_import_id, source_identifier FROM transaction_links
             WHERE file_import_id IS NOT NULL ORDER BY id",
        )
        .unwrap();
    statement
        .query_map([], |row| {
            Ok(StoredFileLink {
                transaction: super::TransactionId(row.get(0)?),
                import: super::ImportId(row.get(1)?),
                identifier: row.get(2)?,
            })
        })
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

/// A stored refusal of a provider transaction (ADR-0023 decision 36).
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct StoredRefusal {
    pub(crate) id: i64,
    pub(crate) connection: i64,
    pub(crate) identifier: Option<String>,
    pub(crate) account: Option<String>,
    pub(crate) amount_text: Option<String>,
    pub(crate) posted_date: Option<String>,
    pub(crate) reason: String,
    pub(crate) resolution: Option<String>,
}

/// Every refusal, in the order stored.
pub(crate) fn refusals(path: &Path) -> Vec<StoredRefusal> {
    let conn = Connection::open(path).unwrap();
    let mut statement = conn
        .prepare(
            "SELECT id, provider_connection_id, source_identifier, provider_account, amount_text, posted_date, reason,
                    resolution
             FROM refused_transactions ORDER BY id",
        )
        .unwrap();
    statement
        .query_map([], |row| {
            Ok(StoredRefusal {
                id: row.get(0)?,
                connection: row.get(1)?,
                identifier: row.get(2)?,
                account: row.get(3)?,
                amount_text: row.get(4)?,
                posted_date: row.get(5)?,
                reason: row.get(6)?,
                resolution: row.get(7)?,
            })
        })
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}
