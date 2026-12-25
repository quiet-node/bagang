//! Temporary: replays the histories of a model, and compares every total with the one the model says.
use super::*;
use std::collections::BTreeSet;

fn name_bank(path: &Path, connection: ConnectionId, bank: &str) {
    Connection::open(path)
        .unwrap()
        .execute(
            "UPDATE provider_connections SET provider_institution = ?1 WHERE id = ?2",
            rusqlite::params![bank, connection.0],
        )
        .unwrap();
}

/// Adds an open account that `feed` of `connection` feeds.
fn add_account(path: &Path, connection: ConnectionId, feed: &str) -> AccountId {
    let account = super::add_account(path, connection, feed);
    // ONLY NEW
    crate::storage::testing::journal_feed(path, account, connection, feed);
    // END NEW
    account
}

/// Opens `account` again as the one `feed` of `connection` feeds.
fn continue_account(path: &Path, account: AccountId, connection: ConnectionId, feed: &str) {
    Connection::open(path)
        .unwrap()
        .execute(
            "UPDATE accounts SET closed = 0, provider_connection_id = ?1, provider_account = ?2 WHERE id = ?3",
            rusqlite::params![connection.0, feed, account.0],
        )
        .unwrap();
    // ONLY NEW
    crate::storage::testing::journal_feed(path, account, connection, feed);
    // END NEW
}

/// `date`, `days` days later.
fn later(date: &Date, days: i64) -> Date {
    date.checked_add(jiff::Span::new().days(days)).unwrap()
}

/// Replays the histories of the model in the file `MODEL_HISTORIES` names, and compares the total of every account after every step. A check made once, not a test to keep.
#[test]
fn the_engine_counts_what_the_model_counts() {
    let text = std::fs::read_to_string(std::env::var("MODEL_HISTORIES").unwrap()).unwrap();
    let mut different = Vec::new();
    let mut histories = 0;
    let mut compared = 0;
    for history in text
        .split("\n\n")
        .filter(|history| !history.trim().is_empty())
        .enumerate()
        .filter(|(at, _)| {
            at % 2
                == std::env::var("MODEL_PART")
                    .unwrap()
                    .parse::<usize>()
                    .unwrap()
        })
        .map(|(_, history)| history)
    {
        histories += 1;
        match replay_of_the_model(history) {
            Ok(checks) => compared += checks,
            Err(reason) => different.push(format!("{reason}\n{history}\n")),
        }
    }
    println!(
        "histories {histories}, totals compared {compared}, different {}",
        different.len()
    );
    assert!(different.is_empty(), "{}", different.concat());
}

/// Runs one history: the number of totals compared, or the first difference.
fn replay_of_the_model(history: &str) -> Result<usize, String> {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(DATABASE_FILE);
    let Opened::Ready(database) = open(&path).unwrap() else {
        panic!("a new database is never newer");
    };
    let setup = Setup {
        _dir: dir,
        path: path.clone(),
        database,
        connection: ConnectionId(1),
        account: AccountId(1),
    };
    let mut connections: BTreeMap<&str, ConnectionId> = BTreeMap::new();
    let mut accounts: Vec<AccountId> = Vec::new();
    let mut last_import: Option<ImportId> = None;
    let mut exclusion: Option<BatchId> = None;
    let mut sent: BTreeSet<&str> = BTreeSet::new();
    let mut compared = 0;
    for (step, line) in history.lines().enumerate() {
        let minute = i64::try_from(step).unwrap();
        let words: Vec<&str> = line.split(' ').collect();
        match words[0] {
            "#" => {}
            "connection" => {
                let item = format!("item-{}", words[1]);
                connections.insert(words[1], super::add_connection(&path, &item, &item));
            }
            "name" => name_bank(&path, connections[words[1]], "bank-1"),
            "unname" => {
                Connection::open(&path)
                    .unwrap()
                    .execute(
                        "UPDATE provider_connections SET provider_institution = NULL WHERE id = ?1",
                        [connections[words[1]].0],
                    )
                    .unwrap();
            }
            "new" => accounts.push(add_account(&path, connections[words[1]], words[2])),
            "open" => {
                let account = accounts[words[1].parse::<usize>().unwrap()];
                let connection = connections[words[2]];
                continue_account(&path, account, connection, words[3]);
            }
            "remove" => setup
                .database
                .remove_connection(connections[words[1]], now(minute))
                .blocking_recv()
                .unwrap()
                .map(|_| ())
                .map_err(|error| format!("line {step}: {line}: {error:?}"))?,
            "sync" => {
                let connection = connections[words[1]];
                let (mut added, mut modified, mut removed) = (Vec::new(), Vec::new(), Vec::new());
                for word in &words[2..] {
                    if let Some(identifier) = word.strip_prefix('-') {
                        removed.push(identifier);
                        sent.remove(identifier);
                    } else {
                        let parts: Vec<&str> = word.split('/').collect();
                        let (rest, replaces) = parts[2]
                            .split_once('~')
                            .map_or((parts[2], None), |(rest, id)| (rest, Some(id)));
                        let (rest, day) = rest
                            .split_once('@')
                            .map_or((rest, None), |(rest, day)| (rest, Some(day)));
                        let mut transaction = sent_by(
                            parts[0],
                            parts[1],
                            rest.trim_end_matches('?').parse().unwrap(),
                        );
                        transaction.pending = rest.ends_with('?');
                        transaction.pending_transaction_id = replaces.map(Into::into);
                        if let Some(day) = day {
                            transaction.date = later(&transaction.date, day.parse().unwrap());
                        }
                        if sent.insert(parts[1]) {
                            added.push(transaction);
                        } else {
                            modified.push(transaction);
                        }
                    }
                }
                let changes = update(added, modified, &removed, &format!("c{step}"));
                let from = super::connection(&path, connection).cursor;
                setup
                    .database
                    .apply_changes(
                        connection,
                        format!("item-{}", words[1]),
                        from,
                        changes,
                        now(minute),
                    )
                    .blocking_recv()
                    .unwrap()
                    .map_err(|error| format!("line {step}: {line}: {error:?}"))?;
            }
            // ONLY NEW
            "correct" => {
                let feed = words[2].to_owned();
                let (connection, from) = (
                    connections[words[1]],
                    accounts[words[3].parse::<usize>().unwrap()],
                );
                let to = (words[4] != "new").then(|| accounts[words[4].parse::<usize>().unwrap()]);
                let corrected = setup
                    .owner(Operation::CorrectAccount, move |journal| {
                        journal.correct_account(connection, &feed, from, to)
                    })
                    .map_err(|error| format!("line {step}: {line}: {error:?}: {error}"))?;
                // An answer that changes nothing names the account the bank account already has. The recorded histories count it as a place of its own.
                if to.is_none()
                    && (std::env::var("MODEL_ALIAS").is_ok()
                        || !accounts.contains(&corrected.1.account))
                {
                    accounts.push(corrected.1.account);
                }
            }
            // END NEW
            "import" => {
                let account = accounts[words[1].parse::<usize>().unwrap()];
                let rows: Vec<ImportedRow> = words[2..]
                    .iter()
                    .map(|amount| ImportedRow {
                        identifier: None,
                        posted: day("2026-12-01"),
                        amount: Cents::new(amount.parse().unwrap()),
                        description: BankText::new("SHOP".to_owned()),
                    })
                    .collect();
                // The engine takes a file only for an open account. The account of a removed bank is opened for the moment of the import.
                let closed = |to: i64, from: i64| {
                    Connection::open(&path)
                        .unwrap()
                        .execute(
                            "UPDATE accounts SET closed = ?1 WHERE id = ?2 AND closed = ?3",
                            [to, account.0, from],
                        )
                        .unwrap()
                };
                let opened = closed(0, 1);
                let file = format!("file-{step}.csv");
                let (_, imported) = setup
                    .owner(Operation::ImportFile, move |journal| {
                        journal.import_file(account, &file, Format::Csv, &rows)
                    })
                    .map_err(|error| format!("line {step}: {line}: {error:?}"))?;
                last_import = Some(imported.import);
                if opened == 1 {
                    closed(1, 0);
                }
            }
            // The owner excludes the file taken in last, and takes that back with an undo.
            "exclude" => {
                let import = last_import.unwrap();
                let (batch, _) = setup
                    .owner(Operation::ExcludeImport, move |journal| {
                        journal.exclude_import(import)
                    })
                    .map_err(|error| format!("line {step}: {line}: {error:?}"))?;
                exclusion = batch;
            }
            "include" => {
                let batch = exclusion.take().unwrap();
                setup
                    .owner(Operation::Undo, move |journal| {
                        journal.owner_undo(batch).map(|_| ())
                    })
                    .map_err(|error| format!("line {step}: {line}: {error:?}"))?;
            }
            "=" => {
                let rows = transactions(&path);
                let real: Vec<i64> = accounts
                    .iter()
                    .map(|account| {
                        rows.iter()
                            .filter(|row| row.counted && row.account == *account)
                            .map(|row| row.amount)
                            .sum()
                    })
                    .collect();
                let model: Vec<i64> = words[1..]
                    .iter()
                    .map(|word| word.parse().unwrap())
                    .collect();
                if real != model {
                    return Err(format!(
                        "line {step}: engine {real:?}, model {model:?}, after {compared} right totals"
                    ));
                }
                compared += real.len();
            }
            // Says the totals without judging them, for the comparison of two programs.
            "?" => {
                let rows = transactions(&path);
                let totals = accounts.iter().map(|account| {
                    rows.iter()
                        .filter(|row| row.counted && row.account == *account)
                        .map(|row| row.amount)
                        .sum::<i64>()
                });
                println!("total {} {:?}", words[1], totals.collect::<Vec<_>>());
            }
            other => return Err(format!("line {step}: unknown step {other}")),
        }
        if std::env::var("MODEL_STEPS").is_ok() {
            let conn = Connection::open(&path).unwrap();
            let mut statement = conn
                .prepare(
                    "SELECT format('purchase %d in account %d: %d %s%s, links %s', id, account_id, amount, state,
                         iif(id IN (SELECT id FROM counted_transactions), ' COUNTED', ''),
                         (SELECT group_concat(format('%s %s%s', coalesce(provider_account, 'file'), coalesce(source_identifier, '-'),
                                 iif(removed_at IS NULL, '', ' ended')), ' + ')
                          FROM transaction_links WHERE transaction_id = transactions.id))
                     FROM transactions ORDER BY id",
                )
                .unwrap();
            let rows = statement
                .query_map([], |row| row.get::<_, String>(0))
                .unwrap()
                .collect::<Result<Vec<_>, _>>()
                .unwrap();
            let numbers: Vec<i64> = accounts.iter().map(|account| account.0).collect();
            println!("STEP {line} | accounts by place {numbers:?}");
            for row in rows {
                println!("STEP     {row}");
            }
        }
    }
    Ok(compared)
}
