//! Temporary: prints what random histories without a correction leave, to compare two versions of the engine.
use super::*;
use std::fmt::Write as _;
use std::io::Write as _;

struct Random(u64);
impl Random {
    fn below(&mut self, limit: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from((self.0 >> 11) % u64::try_from(limit).unwrap()).unwrap()
    }
}

#[test]
fn trace_histories_without_a_correction() {
    let Ok(out) = std::env::var("TRACE_OUT") else {
        return;
    };
    let number = |name: &str| std::env::var(name).unwrap().parse::<u64>().unwrap();
    let mut file = std::fs::File::create(out).unwrap();
    for seed in number("TRACE_FROM")..number("TRACE_TO") {
        writeln!(file, "{}", trace(seed)).unwrap();
    }
}

fn trace(seed: u64) -> String {
    let mut random = Random(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    for _ in 0..8 {
        random.below(2);
    }
    let setup = setup();
    let accounts = [
        setup.account,
        add_account(&setup.path, setup.connection, "f-0-1"),
    ];
    let connections = [
        setup.connection,
        super::add_connection(&setup.path, "item-2", "token-2"),
        super::add_connection(&setup.path, "item-3", "token-3"),
    ];
    // The connection and feed that each account names.
    let mut named: [Option<(usize, usize)>; 2] = [Some((0, 0)), Some((0, 1))];
    // The account that each feed was given to first.
    let mut held = std::collections::BTreeMap::from([((0, 0), 0), ((0, 1), 1)]);
    let name = |feed: (usize, usize)| {
        if feed == (0, 0) {
            FIRST_FEED.to_owned()
        } else {
            format!("f-{}-{}", feed.0, feed.1)
        }
    };
    let mut removed = [false; 3];
    let mut imported = [false; 2];
    let mut said: Vec<(usize, usize, usize)> = Vec::new();
    let mut line = format!("{seed}:");
    for step in 0..14_i64 {
        let what = random.below(20);
        let account = random.below(2);
        match what {
            0..=10 => {
                let Some(feed) = named[account].filter(|feed| !removed[feed.0]) else {
                    continue;
                };
                let purchase = random.below(3);
                let id = if purchase == 2 {
                    format!("shared-{}", feed.0)
                } else {
                    format!("p-{}-{}-{purchase}", feed.0, feed.1)
                };
                let amount = [500, 500, 500, 900][random.below(4)];
                let mut sent = sent_by(&name(feed), &id, amount);
                sent.pending = random.below(8) == 0;
                said.push((feed.0, feed.1, purchase));
                let _ = write!(
                    line,
                    " say{feed:?}{id}={amount}{}",
                    if sent.pending { "p" } else { "" }
                );
                send(
                    &setup,
                    connections[feed.0],
                    feed.0,
                    update(vec![sent], vec![], &[], &format!("c{step}")),
                    step,
                );
            }
            11..=14 => {
                if said.is_empty() {
                    continue;
                }
                let (connection, feed, purchase) = said[random.below(said.len())];
                if removed[connection] {
                    continue;
                }
                let id = if purchase == 2 {
                    format!("shared-{connection}")
                } else {
                    format!("p-{connection}-{feed}-{purchase}")
                };
                let _ = write!(line, " gone-{id}");
                send(
                    &setup,
                    connections[connection],
                    connection,
                    update(vec![], vec![], &[&id], &format!("c{step}")),
                    step,
                );
            }
            15..=17 => {
                let feed = (random.below(3), random.below(3));
                // The bank never gives an identifier of one account to another one.
                if removed[feed.0] || held.get(&feed).is_some_and(|held| *held != account) {
                    continue;
                }
                if named.contains(&Some(feed)) {
                    continue;
                }
                held.insert(feed, account);
                let _ = write!(line, " name{account}{feed:?}");
                setup.raw().execute(
                    "UPDATE accounts SET closed = 0, provider_connection_id = ?1, provider_account = ?2 WHERE id = ?3",
                    rusqlite::params![connections[feed.0].0, name(feed), accounts[account].0],
                ).unwrap();
                named[account] = Some(feed);
            }
            18 => {
                let place = random.below(3);
                if removed[place] || step < 5 {
                    continue;
                }
                let _ = write!(line, " remove{place}");
                setup
                    .database
                    .remove_connection(connections[place], now(step))
                    .blocking_recv()
                    .unwrap()
                    .unwrap();
                removed[place] = true;
            }
            _ => {
                if named[account].is_none_or(|feed| removed[feed.0]) || imported[account] {
                    continue;
                }
                imported[account] = true;
                let _ = write!(line, " import{account}");
                setup.import_into(accounts[account], &[500]);
            }
        }
        let mut rows: Vec<_> = transactions(&setup.path)
            .into_iter()
            .filter(|row| row.counted)
            .map(|row| (row.account, row.amount))
            .collect();
        rows.sort_unstable();
        let _ = write!(line, " {rows:?};");
    }
    line
}

fn send(setup: &Setup, connection: ConnectionId, place: usize, changes: Changes, minute: i64) {
    let from = super::connection(&setup.path, connection).cursor;
    setup
        .database
        .apply_changes(
            connection,
            format!("item-{}", place + 1),
            from,
            changes,
            now(minute),
        )
        .blocking_recv()
        .unwrap()
        .unwrap();
}
