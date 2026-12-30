//! The owner's corrections after everything the product itself can do (issue #329). Accounts change here only through the real operations: a sign-in, its repair, a removal, a sync, a file, an exclusion, a close, an undo and a correction.
use super::*;
use crate::plaid::Environment;
use crate::secret::Secret;
use crate::storage::{HeldConnection, NewAccount, NewSignIn, RepairEnd, SignInId, SignInKind};
use crate::testing::exempt_until_fixed;
use proptest::test_runner::TestCaseError;
use std::collections::BTreeSet;
use std::sync::Mutex;

mod one_connection;

/// The amounts the bank can report for each of its purchases. Some are equal, as two real purchases can be.
const PURCHASES: [[i64; 2]; 4] = [[500, 510], [500, 600], [500, 500], [600, 610]];

/// What a sync says of one purchase.
#[derive(Clone, Debug)]
enum Word {
    /// Reported in one of the bank's two accounts, with one of its amounts, posted or pending.
    Report(usize, usize, usize, bool),
    /// Withdrawn.
    Withdraw(usize),
    /// Reported as in `Report` and withdrawn in the same update.
    ReportAndWithdraw(usize, usize, usize, bool),
    /// Reported as posted under a new identifier, which replaces the one before.
    Post(usize, usize, usize),
}

/// One thing the owner, the bank or Plaid does. A number picks one of those there are.
#[derive(Clone, Debug)]
enum Act {
    /// The owner connects the bank and answers for each of its two accounts which closed account it continues, or that it is new. The bank sends what it holds again, or only part of it later. Plaid names the bank, or not yet.
    Connect {
        named: bool,
        answers: [usize; 2],
        again: bool,
    },
    Repair(usize),
    Remove(usize),
    /// Plaid names the bank of a connection later.
    Name(usize),
    Sync(usize, Vec<Word>),
    Import(usize, Vec<i64>),
    Exclude(usize),
    /// The owner takes an exclusion back.
    Include(usize),
    Close(usize),
    /// The owner takes a close back.
    Open(usize),
    /// The owner says which stored account a bank account belongs to, and takes that back at once.
    Correct {
        feed: usize,
        to: usize,
        back: bool,
    },
}

fn word() -> impl Strategy<Value = Word> {
    let purchase = 0..PURCHASES.len();
    prop_oneof![
        6 => (purchase.clone(), 0..2_usize, 0..2_usize, prop::bool::weighted(0.15))
            .prop_map(|(purchase, side, amount, pending)| Word::Report(purchase, side, amount, pending)),
        3 => purchase.clone().prop_map(Word::Withdraw),
        1 => (purchase.clone(), 0..2_usize, 0..2_usize, prop::bool::weighted(0.15))
            .prop_map(|(purchase, side, amount, pending)| Word::ReportAndWithdraw(purchase, side, amount, pending)),
        1 => (purchase, 0..2_usize, 0..2_usize)
            .prop_map(|(purchase, side, amount)| Word::Post(purchase, side, amount)),
    ]
}

fn connect() -> impl Strategy<Value = Act> {
    let answers = [0..6_usize, 0..6_usize];
    (prop::bool::weighted(0.85), answers, any::<bool>()).prop_map(|(named, answers, again)| {
        Act::Connect {
            named,
            answers,
            again,
        }
    })
}

fn act() -> impl Strategy<Value = Act> {
    let pick = 0..8_usize;
    let amount = prop::sample::select(vec![500_i64, 510, 600, 610]);
    prop_oneof![
        3 => connect(),
        1 => pick.clone().prop_map(Act::Repair),
        3 => pick.clone().prop_map(Act::Remove),
        1 => pick.clone().prop_map(Act::Name),
        10 => (pick.clone(), prop::collection::vec(word(), 1..4)).prop_map(|(one, words)| Act::Sync(one, words)),
        2 => (pick.clone(), prop::collection::vec(amount, 1..3)).prop_map(|(one, amounts)| Act::Import(one, amounts)),
        1 => pick.clone().prop_map(Act::Exclude),
        1 => pick.clone().prop_map(Act::Include),
        1 => pick.clone().prop_map(Act::Close),
        1 => pick.clone().prop_map(Act::Open),
        7 => (pick.clone(), pick, prop::bool::weighted(0.3))
            .prop_map(|(feed, to, back)| Act::Correct { feed, to, back }),
    ]
}

/// What a sync says of one of two purchases, mostly of the same amount, that the bank often moves, withdraws and gives a new identifier.
fn word_of_two() -> impl Strategy<Value = Word> {
    let purchase = || prop::sample::select(vec![0_usize, 2]);
    let amount = || prop::bool::weighted(0.15).prop_map(usize::from);
    prop_oneof![
        5 => (purchase(), 0..2_usize, amount(), prop::bool::weighted(0.15))
            .prop_map(|(purchase, side, amount, pending)| Word::Report(purchase, side, amount, pending)),
        3 => purchase().prop_map(Word::Withdraw),
        2 => (purchase(), 0..2_usize, amount(), prop::bool::weighted(0.15))
            .prop_map(|(purchase, side, amount, pending)| Word::ReportAndWithdraw(purchase, side, amount, pending)),
        3 => (purchase(), 0..2_usize, amount())
            .prop_map(|(purchase, side, amount)| Word::Post(purchase, side, amount)),
    ]
}

/// Only what decides which reports a correction says again: connections, removals, syncs and corrections.
fn act_on_two() -> impl Strategy<Value = Act> {
    let pick = 0..8_usize;
    prop_oneof![
        3 => connect(),
        2 => pick.clone().prop_map(Act::Remove),
        9 => (pick.clone(), prop::collection::vec(word_of_two(), 1..3)).prop_map(|(one, words)| Act::Sync(one, words)),
        7 => (pick.clone(), pick, prop::bool::weighted(0.3))
            .prop_map(|(feed, to, back)| Act::Correct { feed, to, back }),
    ]
}

/// A history starts with a connection and its first sync. Half of them do everything the product can do, half only what [`act_on_two`] does.
fn acts() -> impl Strategy<Value = Vec<Act>> {
    let first = prop::collection::vec(word(), 2..5).prop_map(|words| Act::Sync(0, words));
    let every = (connect(), first, prop::collection::vec(act(), 4..18));
    let first = prop::collection::vec(word_of_two(), 1..3).prop_map(|words| Act::Sync(0, words));
    let two = (connect(), first, prop::collection::vec(act_on_two(), 4..18));
    prop_oneof![every, two].prop_map(|(connect, first, acts)| [vec![connect, first], acts].concat())
}

/// A stored account: whether it is closed, and the connection and the bank account it names.
type Stored = (AccountId, bool, Option<(i64, String)>);
/// A posted purchase the bank reports or reported: the bank's account and the amount.
type Posted = (usize, i64);
/// A stored account's number and an amount.
type Place = (i64, i64);

/// A purchase as it was before a bank said something else of it: its identifier, its account and amount, and the connections that were removed by then.
type Left = (String, Posted, Vec<usize>);

/// A connection as its messages describe it.
struct Bank {
    id: ConnectionId,
    item: String,
    named: bool,
    live: bool,
    /// The stored account each of the bank's two accounts belongs to, by the owner's answers.
    holders: [AccountId; 2],
    /// What it reports now under each identifier. A pending purchase is `None`.
    words: BTreeMap<String, Option<Posted>>,
    /// Each posted purchase it once reported and then withdrew, moved or changed: its identifier, what it was before, and the connections that were removed by then.
    left: Vec<Left>,
    /// Each posted purchase it withdrew, as in `left`.
    withdrawn: BTreeMap<String, Left>,
    /// Each posted purchase that moved to the other account under its identifier with the same amount, in one update or by a withdrawal and a new report, as in `left`.
    returned: Vec<Left>,
    /// How often each purchase got a new identifier.
    renamed: [usize; PURCHASES.len()],
}

struct File {
    import: ImportId,
    account: AccountId,
    amounts: Vec<i64>,
    excluded: Option<BatchId>,
}

/// How often each thing was done, in how many histories it was done before or after a correction, and how sharp the bounds were.
type Counts = BTreeMap<String, usize>;

struct World {
    setup: Setup,
    minute: i64,
    banks: Vec<Bank>,
    accounts: Vec<AccountId>,
    files: Vec<File>,
    closed: Vec<BatchId>,
    /// What the bank holds now: where each purchase is, and its amount.
    holds: [Option<Posted>; PURCHASES.len()],
    corrected: bool,
    done: Vec<(&'static str, bool)>,
    counts: Counts,
    /// Whether a purchase counted beside the ones a removed connection reported because another connection changed its amount, and because it reported it again in another account.
    beside: [bool; 2],
}

fn feed(bank: usize, side: usize) -> String {
    format!("account-{bank}-{side}")
}

impl World {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(DATABASE_FILE);
        let Opened::Ready(database) = open(&path).unwrap() else {
            panic!("a new database is never newer");
        };
        // No connection and no account exists yet: the two identifiers are never used.
        let setup = Setup {
            _dir: dir,
            path,
            database,
            connection: ConnectionId(0),
            account: AccountId(0),
        };
        Self {
            setup,
            minute: 0,
            banks: Vec::new(),
            accounts: Vec::new(),
            files: Vec::new(),
            closed: Vec::new(),
            holds: [None; PURCHASES.len()],
            corrected: false,
            done: Vec::new(),
            counts: Counts::new(),
            beside: [false; 2],
        }
    }

    fn count(&mut self, what: impl Into<String>) {
        *self.counts.entry(what.into()).or_default() += 1;
    }

    /// Notes that `what` was done.
    fn did(&mut self, what: &'static str) {
        self.count(format!("done: {what}"));
        self.done.push((what, self.corrected));
    }

    /// The place of a connection that is not removed.
    fn live(&self, pick: usize) -> Option<usize> {
        let live: Vec<usize> = (0..self.banks.len())
            .filter(|at| self.banks[*at].live)
            .collect();
        live.get(pick % live.len().max(1)).copied()
    }

    fn session(&self, kind: SignInKind) -> SignInId {
        let (session, made) = self
            .setup
            .database
            .start_sign_in(NewSignIn {
                kind,
                link_token: Secret::new(format!("sentinel-link-token-{}", self.minute)),
                url: Secret::new("https://hosted.plaid.example/link/sentinel-url".to_owned()),
                expires_at: now(self.minute + 30),
                now: now(self.minute),
            })
            .blocking_recv()
            .unwrap()
            .unwrap();
        assert!(made);
        session.id
    }

    /// Connects the bank as `server::owner` does: a sign-in, its answer from Plaid, and the owner's answers for the two accounts.
    fn connect(&mut self, named: bool, answers: [usize; 2], again: bool) {
        // A named bank with a live connection refuses a second one.
        if self.banks.len() == 4 || named && self.banks.iter().any(|bank| bank.live && bank.named) {
            return;
        }
        // Two connections that Plaid has not named yet are the most a history needs.
        if self.banks.iter().filter(|bank| bank.live).count() == 2 {
            return;
        }
        let place = self.banks.len();
        let item = format!("item-{place}");
        let id = self.session(SignInKind::Connect);
        let database = &self.setup.database;
        let held = HeldConnection {
            access_token: Secret::new(format!("sentinel-access-token-{place}")),
            provider_item: item.clone(),
        };
        assert!(
            database
                .sign_in_answered(id, held)
                .blocking_recv()
                .unwrap()
                .unwrap()
        );
        if named {
            database
                .name_held_institution(id, Environment::Sandbox, item.clone(), "bank-1".to_owned())
                .blocking_recv()
                .unwrap()
                .unwrap();
        }
        // The closed accounts that no live connection reports can be continued, each by one of the bank's accounts.
        let mut closed: Vec<AccountId> = self
            .stored()
            .into_iter()
            .filter(|(account, closed, _)| *closed && !self.reported(*account))
            .map(|(account, ..)| account)
            .collect();
        let accounts: Vec<NewAccount> = (0..2)
            .map(|side| {
                let reopen = (answers[side] < closed.len()).then(|| closed.remove(answers[side]));
                if reopen.is_some() {
                    self.count("answer: continues a closed account");
                } else {
                    self.count("answer: new account");
                }
                NewAccount {
                    provider_account: feed(place, side),
                    name: format!("Checking {side}"),
                    institution: Some("First Bank".to_owned()),
                    last_four: Some("1111".to_owned()),
                    reopen,
                }
            })
            .collect();
        let connected = self
            .setup
            .database
            .finish_connect(id, Environment::Sandbox, accounts, now(self.minute))
            .blocking_recv()
            .unwrap()
            .unwrap();
        for account in &connected.accounts {
            if !self.accounts.contains(account) {
                self.accounts.push(*account);
            }
        }
        self.banks.push(Bank {
            id: connected.connection,
            item,
            named,
            live: true,
            holders: [connected.accounts[0], connected.accounts[1]],
            words: BTreeMap::new(),
            left: Vec::new(),
            withdrawn: BTreeMap::new(),
            returned: Vec::new(),
            renamed: [0; PURCHASES.len()],
        });
        self.did(if place == 0 {
            "connect"
        } else {
            "connect again"
        });
        if again && self.holds.iter().any(Option::is_some) {
            let words = (0..PURCHASES.len())
                .filter_map(|purchase| {
                    let (side, amount) = self.holds[purchase]?;
                    let amount = PURCHASES[purchase]
                        .iter()
                        .position(|one| *one == amount)
                        .unwrap();
                    Some(Word::Report(purchase, side, amount, false))
                })
                .collect();
            self.sync(place, words);
        }
    }

    /// Every stored account: whether it is closed, and the connection and bank account its row names.
    fn stored(&self) -> Vec<Stored> {
        let conn = Connection::open(&self.setup.path).unwrap();
        let mut statement = conn
            .prepare("SELECT id, closed, provider_connection_id, provider_account FROM accounts")
            .unwrap();
        statement
            .query_map([], |row| {
                let connection: Option<i64> = row.get(2)?;
                let feed: Option<String> = row.get(3)?;
                Ok((AccountId(row.get(0)?), row.get(1)?, connection.zip(feed)))
            })
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    /// Whether a live connection reports `account`.
    fn reported(&self, account: AccountId) -> bool {
        self.banks
            .iter()
            .any(|bank| bank.live && bank.holders.contains(&account))
    }

    fn repair(&mut self, pick: usize) {
        let Some(at) = self.live(pick) else { return };
        let id = self.session(SignInKind::Repair(self.banks[at].id));
        let end = self
            .setup
            .database
            .finish_repair(id, now(self.minute))
            .blocking_recv()
            .unwrap()
            .unwrap();
        assert!(matches!(end, RepairEnd::Finished));
        self.did("repair");
    }

    fn sync(&mut self, at: usize, words: Vec<Word>) {
        let removed: Vec<usize> = (0..self.banks.len())
            .filter(|other| !self.banks[*other].live)
            .collect();
        let bank = &mut self.banks[at];
        let (mut sent, mut withdrawn) = (Vec::new(), Vec::new());
        let mut spoken = BTreeSet::new();
        let mut said = BTreeSet::new();
        for word in words {
            let (Word::Report(purchase, ..)
            | Word::Withdraw(purchase)
            | Word::ReportAndWithdraw(purchase, ..)
            | Word::Post(purchase, ..)) = word;
            // One update says one thing of a purchase.
            if !spoken.insert(purchase) {
                continue;
            }
            let name = |renamed: usize| format!("{at}-{purchase}-{renamed}");
            let known = name(bank.renamed[purchase]);
            let (before, was) = (
                bank.words.get(&known).copied().flatten(),
                bank.words.contains_key(&known),
            );
            let mut leave = |now: Option<Posted>| {
                let before = bank.words.remove(&known).flatten();
                let left = before.filter(|before| Some(*before) != now);
                bank.left
                    .extend(left.map(|left| (known.clone(), left, removed.clone())));
            };
            match word {
                Word::Report(_, side, amount, pending) => {
                    let amount = PURCHASES[purchase][amount];
                    let posted = (!pending).then_some((side, amount));
                    leave(posted);
                    said.insert(match (before, posted) {
                        _ if !was => "a purchase is reported",
                        (Some(_), None) => "a posted purchase is pending again",
                        (None, _) => "a pending purchase is reported again",
                        (Some(old), Some(new)) if old.0 != new.0 => {
                            "a purchase moves to the other account"
                        }
                        (Some(old), Some(new)) if old != new => "a purchase gets another amount",
                        _ => "a purchase is reported again unchanged",
                    });
                    sent.push(Transaction {
                        pending,
                        ..sent_by(&feed(at, side), &known, amount)
                    });
                    let gone = before.map(|old| (known.clone(), old, removed.clone()));
                    if let Some(gone) = gone.or(bank.withdrawn.remove(&known))
                        && let Some(new) = posted
                        && gone.1.0 != new.0
                        && gone.1.1 == new.1
                    {
                        bank.returned.push(gone);
                    }
                    bank.words.insert(known, posted);
                    self.holds[purchase] = posted;
                }
                Word::Withdraw(_) | Word::ReportAndWithdraw(..) => {
                    let at_once = if let Word::ReportAndWithdraw(_, side, amount, pending) = word {
                        sent.push(Transaction {
                            pending,
                            ..sent_by(&feed(at, side), &known, PURCHASES[purchase][amount])
                        });
                        true
                    } else {
                        false
                    };
                    leave(None);
                    if let Some(old) = before {
                        let gone = (known.clone(), old, removed.clone());
                        bank.withdrawn.insert(known.clone(), gone);
                    }
                    said.insert(if at_once {
                        "a purchase is reported and withdrawn in one update"
                    } else if was {
                        "a purchase is withdrawn"
                    } else {
                        "an unknown purchase is withdrawn"
                    });
                    withdrawn.push(known);
                    self.holds[purchase] = None;
                }
                Word::Post(_, side, amount) => {
                    let amount = PURCHASES[purchase][amount];
                    leave(Some((side, amount)));
                    said.insert(match before {
                        Some(old) if old.0 != side => "a purchase moves under a new identifier",
                        Some(_) => "a posted purchase gets a new identifier",
                        None if was => "a pending purchase is posted under a new identifier",
                        None => "a purchase is reported under a new identifier",
                    });
                    bank.renamed[purchase] += 1;
                    let next = name(bank.renamed[purchase]);
                    // An equal posted purchase under a new identifier is the same one: it leaves nothing, and what it left before counts once with what it leaves later.
                    if before == Some((side, amount)) {
                        for left in bank.left.iter_mut().filter(|left| left.0 == known) {
                            left.0.clone_from(&next);
                        }
                    }
                    sent.push(Transaction {
                        pending_transaction_id: Some(known.clone()),
                        ..sent_by(&feed(at, side), &next, amount)
                    });
                    withdrawn.push(known);
                    bank.words.insert(next, Some((side, amount)));
                    self.holds[purchase] = Some((side, amount));
                }
            }
        }
        let (id, item) = (bank.id, bank.item.clone());
        let withdrawn: Vec<&str> = withdrawn.iter().map(String::as_str).collect();
        let changes = update(sent, vec![], &withdrawn, &format!("c{}", self.minute));
        let from = super::connection(&self.setup.path, id).cursor;
        self.setup
            .database
            .apply_changes(id, item, from, changes, now(self.minute))
            .blocking_recv()
            .unwrap()
            .unwrap();
        self.did("sync");
        for what in said {
            self.did(what);
        }
    }

    fn import(&mut self, pick: usize, amounts: Vec<i64>) {
        let account = self.accounts[pick % self.accounts.len()];
        let rows: Vec<ImportedRow> = amounts
            .iter()
            .map(|amount| ImportedRow {
                identifier: None,
                posted: day("2026-12-01"),
                amount: Cents::new(*amount),
                description: BankText::new("SHOP".to_owned()),
            })
            .collect();
        let name = format!("file-{}.csv", self.minute);
        let imported = self.setup.owner(Operation::ImportFile, move |journal| {
            journal.import_file(account, &name, Format::Csv, &rows)
        });
        match imported {
            Ok((_, imported)) => {
                self.files.push(File {
                    import: imported.import,
                    account,
                    amounts,
                    excluded: None,
                });
                self.did("import");
            }
            Err(StorageError::AccountClosed) => self.count("refused: import into a closed account"),
            Err(error) => panic!("{error:?}"),
        }
    }

    /// Excludes a file, or takes that back.
    fn exclude(&mut self, pick: usize, exclude: bool) {
        let files: Vec<usize> = (0..self.files.len())
            .filter(|at| self.files[*at].excluded.is_none() == exclude)
            .collect();
        let Some(at) = files.get(pick % files.len().max(1)).copied() else {
            return;
        };
        if let Some(batch) = self.files[at].excluded {
            let undone = self.setup.owner(Operation::Undo, move |journal| {
                journal.owner_undo(batch).map(|_| ())
            });
            if undone.is_ok() {
                self.files[at].excluded = None;
                self.did("undo an exclusion");
            } else {
                self.count("refused: undo of an exclusion");
            }
        } else {
            let import = self.files[at].import;
            let (batch, _) = self
                .setup
                .owner(Operation::ExcludeImport, move |journal| {
                    journal.exclude_import(import)
                })
                .unwrap();
            self.files[at].excluded = batch;
            self.did("exclude");
        }
    }

    fn close(&mut self, pick: usize) {
        let account = self.accounts[pick % self.accounts.len()];
        let closed = self.setup.owner(Operation::CloseAccount, move |journal| {
            journal.close_account(account)
        });
        if let Ok((Some(batch), true)) = closed {
            self.closed.push(batch);
            self.did("close");
        }
    }

    fn open(&mut self, pick: usize) {
        if self.closed.is_empty() {
            return;
        }
        let batch = self.closed.remove(pick % self.closed.len());
        let undone = self.setup.owner(Operation::Undo, move |journal| {
            journal.owner_undo(batch).map(|_| ())
        });
        if undone.is_ok() {
            self.did("undo a close");
        } else {
            self.count("refused: undo of a close");
        }
    }

    fn correct(&mut self, pick: usize, to: usize, back: bool) {
        let feeds: Vec<(usize, usize)> = (0..self.banks.len())
            .flat_map(|at| [(at, 0), (at, 1)])
            .collect();
        let (at, side) = feeds[pick % feeds.len()];
        let from = self.banks[at].holders[side];
        let to = self
            .accounts
            .get(to % (self.accounts.len() + 1))
            .copied()
            .filter(|to| *to != from);
        let before = self.rows();
        if !self.give(at, side, to) || !back {
            return;
        }
        if self.banks[at].holders[side] != from && self.give(at, side, Some(from)) {
            let same = self.rows() == before;
            self.count(if same {
                "there and back: every total as before"
            } else {
                "there and back: another total"
            });
        }
    }

    /// Whether the owner's answer that the account `side` of the bank `at` belongs to `to`, or to a new account, was taken.
    fn give(&mut self, at: usize, side: usize, to: Option<AccountId>) -> bool {
        let from = self.banks[at].holders[side];
        let (connection, name) = (self.banks[at].id, feed(at, side));
        let kind = match (to.is_none(), self.banks[at].live) {
            (true, true) => "correct a live bank account to a new one",
            (true, false) => "correct a removed bank account to a new one",
            (false, true) => "correct a live bank account to a stored one",
            (false, false) => "correct a removed bank account to a stored one",
        };
        let given = self.setup.owner(Operation::CorrectAccount, move |journal| {
            journal.correct_account(connection, &name, from, to)
        });
        match given {
            Ok((_, given)) => {
                self.banks[at].holders[side] = given.account;
                if !self.accounts.contains(&given.account) {
                    self.accounts.push(given.account);
                }
                if given.account != from {
                    self.corrected = true;
                    self.did(kind);
                }
                true
            }
            Err(
                error @ (StorageError::AccountReportedAlready | StorageError::AccountOfAnotherBank),
            ) => {
                self.count(format!("refused: {error:?}"));
                false
            }
            Err(error) => panic!("{error:?}"),
        }
    }

    /// The account and amount of each counted purchase, sorted.
    fn rows(&self) -> Vec<(i64, i64)> {
        let mut rows: Vec<_> = transactions(&self.setup.path)
            .into_iter()
            .filter(|row| row.counted)
            .map(|row| (row.account.0, row.amount))
            .collect();
        rows.sort_unstable();
        rows
    }

    fn act(&mut self, act: Act) {
        self.minute += 1;
        match act {
            Act::Connect {
                named,
                answers,
                again,
            } => self.connect(named, answers, again),
            Act::Repair(pick) => self.repair(pick),
            Act::Remove(pick) => {
                if let Some(at) = self.live(pick) {
                    self.setup
                        .database
                        .remove_connection(self.banks[at].id, now(self.minute))
                        .blocking_recv()
                        .unwrap()
                        .unwrap();
                    self.banks[at].live = false;
                    self.did("remove");
                }
            }
            Act::Name(pick) => {
                let Some(at) = self.live(pick).filter(|at| !self.banks[*at].named) else {
                    return;
                };
                let named = self
                    .setup
                    .database
                    .name_institution(
                        self.banks[at].id,
                        self.banks[at].item.clone(),
                        "bank-1".to_owned(),
                        now(self.minute),
                    )
                    .blocking_recv()
                    .unwrap()
                    .unwrap();
                if named.is_some() {
                    self.banks[at].named = true;
                    self.did("Plaid names the bank later");
                }
            }
            Act::Sync(pick, words) => {
                if let Some(at) = self.live(pick) {
                    self.sync(at, words);
                }
            }
            Act::Import(pick, amounts) => self.import(pick, amounts),
            Act::Exclude(pick) => self.exclude(pick, true),
            Act::Include(pick) => self.exclude(pick, false),
            Act::Close(pick) => self.close(pick),
            Act::Open(pick) => self.open(pick),
            Act::Correct { feed, to, back } => self.correct(feed, to, back),
            #[allow(unreachable_patterns, reason = "main has no correction")]
            _ => {}
        }
    }

    /// The fewest and the most purchases of `amount` that `account` can count, from the messages alone. A live connection, and a file that is not excluded, count as often as they report it, and the one that reports the most decides. A removed connection's purchases stay, except for one that a later connection reported and then withdrew, moved or changed after the removal: whether that was the same purchase, the messages do not say. When it was another one, that is the open fault #573: the total is too low then, and this accepts it.
    fn bounds(&self, account: AccountId, amount: i64) -> (usize, usize) {
        let here =
            |bank: &Bank, posted: &Posted| bank.holders[posted.0] == account && posted.1 == amount;
        let mut sure = 0;
        let mut most = 0;
        for file in self
            .files
            .iter()
            .filter(|file| file.excluded.is_none() && file.account == account)
        {
            sure = sure.max(file.amounts.iter().filter(|one| **one == amount).count());
        }
        for (at, bank) in self.banks.iter().enumerate() {
            let reports = bank
                .words
                .values()
                .flatten()
                .filter(|posted| here(bank, posted))
                .count();
            if bank.live {
                sure = sure.max(reports);
            } else {
                // An identifier that leaves again takes the same purchase along, so it counts once. A purchase under a new identifier can take another one along.
                let taken = |other: &Bank| {
                    let left = other.left.iter().filter(|(_, posted, removed)| {
                        here(other, posted) && removed.contains(&at)
                    });
                    left.map(|(name, ..)| name).collect::<BTreeSet<_>>().len()
                };
                let taken: usize = self.banks[at + 1..].iter().map(taken).sum();
                let lost = exempt_until_fixed(
                    573,
                    "a purchase of a later connection takes one of a removed connection along when it leaves",
                    taken > 0,
                );
                sure = sure.max(if lost {
                    reports.saturating_sub(taken)
                } else {
                    reports
                });
                most = most.max(reports);
            }
        }
        (sure, most.max(sure))
    }

    /// How often `bank` reports a purchase of `amount` for `account`.
    fn reported_by(bank: &Bank, account: AccountId, amount: i64) -> usize {
        let posted = bank.words.values().flatten();
        posted
            .filter(|posted| bank.holders[posted.0] == account && posted.1 == amount)
            .count()
    }

    /// The purchases another connection reports as `now`, an account and an amount, that it reported as something else after the connection `at` was removed: how often it reports `now`, and what each of these purchases was before.
    fn told_anew(&self, at: usize, now: (AccountId, i64)) -> Vec<(usize, Vec<BTreeSet<Place>>)> {
        let banks = self.banks.iter().enumerate();
        banks
            .filter(|(other, _)| *other != at)
            .map(|(_, other)| {
                let here = |posted: &Posted| (other.holders[posted.0].0, posted.1);
                let words = other
                    .words
                    .iter()
                    .filter(|(_, posted)| posted.as_ref().map(here) == Some((now.0.0, now.1)));
                let before = words.map(|(name, _)| {
                    let left = other.left.iter();
                    left.filter(|(left, _, removed)| left == name && removed.contains(&at))
                        .map(|(_, old, _)| here(old))
                        .collect()
                });
                let before: Vec<_> = before.collect();
                (before.len(), before)
            })
            .collect()
    }

    /// How many purchases can count as `now` beside the ones the removed connection `at` reported there. Another connection's purchase was one that `at` reported elsewhere, and then became equal to another one of `at`: both are there. The other one is not there twice when that connection reports it too.
    fn room_beside(&self, at: usize, now: (AccountId, i64)) -> usize {
        let equal = Self::reported_by(&self.banks[at], now.0, now.1);
        let joined = |(account, amount): &Place| {
            (*account, *amount) != (now.0.0, now.1)
                && Self::reported_by(&self.banks[at], AccountId(*account), *amount) > 0
        };
        let rooms = self.told_anew(at, now).into_iter().map(|(all, before)| {
            let became = before
                .iter()
                .filter(|before| before.iter().any(joined))
                .count();
            became.min(equal.saturating_sub(all - became))
        });
        rooms.sum::<usize>().min(equal)
    }

    /// How many purchases that the removed connection `at` reported as `before` can be the ones another connection reports as `now` since the removal. Each of them is counted as `now` only, so the `counted` ones of `before` must leave room for it.
    fn free(&self, at: usize, [before, now]: [(AccountId, i64); 2], counted: usize) -> usize {
        let anew: usize = self
            .told_anew(at, now)
            .iter()
            .flat_map(|(_, words)| words)
            .filter(|words| words.contains(&(before.0.0, before.1)))
            .count();
        let files = self
            .files
            .iter()
            .filter(|file| file.excluded.is_none() && file.account == before.0)
            .map(|file| file.amounts.iter().filter(|one| **one == before.1).count());
        let others = self.banks.iter().enumerate();
        let elsewhere = others
            .filter(|(other, _)| *other != at)
            .map(|(_, other)| Self::reported_by(other, before.0, before.1))
            .chain(files)
            .max()
            .unwrap_or(0);
        let held = Self::reported_by(&self.banks[at], before.0, before.1);
        let room = if counted <= elsewhere {
            held
        } else {
            held.saturating_sub(counted)
        };
        anew.min(room)
    }

    /// What the counted `rows` say that the messages do not allow, and how many purchases count beside the ones a removed connection reported, because another connection changed their amount and because it reported them again in another account.
    fn judge(&self, rows: &[(i64, i64)]) -> (Vec<String>, [usize; 2]) {
        const AMOUNTS: [i64; 4] = [500, 510, 600, 610];
        let count = |(account, amount): (AccountId, i64)| {
            rows.iter()
                .filter(|row| **row == (account.0, amount))
                .count()
        };
        let mut wrong = Vec::new();
        let mut beside = [0; 2];
        // The purchases of a removed connection that already count as something else.
        let mut used = BTreeMap::<(usize, i64, i64), usize>::new();
        let mut anew = BTreeMap::<(i64, i64), usize>::new();
        for account in &self.accounts {
            for amount in AMOUNTS {
                let now = (*account, amount);
                let (sure, most) = self.bounds(*account, amount);
                let counted = count(now);
                let mut over = counted.saturating_sub(most);
                if over > 0 {
                    // The amount changed, or only the account did.
                    let sources: Vec<(usize, (AccountId, i64))> = self
                        .accounts
                        .iter()
                        .flat_map(|other| AMOUNTS.map(|old| (*other, old)))
                        .filter(|before| *before != now)
                        .map(|before| (usize::from(before.1 == amount), before))
                        .collect();
                    let removed = (0..self.banks.len()).filter(|at| !self.banks[*at].live);
                    let (_, best, mut beside_it) = removed
                        .map(|at| {
                            let room = |(shape, before): &(usize, (AccountId, i64))| {
                                let free = self.free(at, [*before, now], count(*before));
                                let from = (at, before.0.0, before.1);
                                let taken = used.get(&from).copied().unwrap_or(0);
                                (*shape, from, free.saturating_sub(taken))
                            };
                            let rooms: Vec<_> = sources.iter().map(room).collect();
                            let all: usize = rooms.iter().map(|room| room.2).sum();
                            let most = self.room_beside(at, now);
                            (all.min(most), rooms, most)
                        })
                        .max_by_key(|(all, ..)| *all)
                        .unwrap_or_default();
                    for (shape, from, free) in best {
                        let taken = free.min(over).min(beside_it);
                        beside_it -= taken;
                        *used.entry(from).or_default() += taken;
                        beside[shape] += taken;
                        if shape == 0 {
                            *anew.entry((account.0, amount)).or_default() += taken;
                        }
                        over -= taken;
                    }
                }
                if counted < sure || over > 0 {
                    wrong.push(format!(
                        "account {} counts {counted} of {amount}, the messages allow {sure} to {}",
                        account.0,
                        counted.max(most) - over
                    ));
                }
            }
        }
        wrong.extend(self.sums(rows, &anew));
        (wrong, beside)
    }

    /// Where a purchase moved from one account to the other and a removed connection had an equal one in each: what the two accounts count together beyond the purchases there. `anew` is how many count in each account because their amount changed.
    fn sums(&self, rows: &[(i64, i64)], anew: &BTreeMap<(i64, i64), usize>) -> Vec<String> {
        let mut wrong = BTreeSet::new();
        for (at, removed) in self.banks.iter().enumerate().filter(|(_, bank)| !bank.live) {
            let others = || {
                let banks = self.banks.iter().enumerate();
                banks.filter(move |(other, _)| *other != at)
            };
            for (_, other) in others() {
                for (name, old, gone) in &other.returned {
                    let Some(Some(new)) = other.words.get(name) else {
                        continue;
                    };
                    let sides = [other.holders[old.0], other.holders[new.0]];
                    let amount = new.1;
                    let had = sides.map(|side| Self::reported_by(removed, side, amount));
                    if sides[0] == sides[1]
                        || old.1 != amount
                        || !gone.contains(&at)
                        || had.contains(&0)
                    {
                        continue;
                    }
                    let there = |side: AccountId| {
                        let files = self
                            .files
                            .iter()
                            .filter(|file| file.excluded.is_none() && file.account == side);
                        files
                            .map(|file| file.amounts.iter().filter(|one| **one == amount).count())
                            .chain(others().map(|(_, bank)| {
                                let moved = std::ptr::eq(bank, other) && side == sides[1];
                                Self::reported_by(bank, side, amount) - usize::from(moved)
                            }))
                            .max()
                            .unwrap_or(0)
                    };
                    let most: usize = had.iter().sum::<usize>()
                        + sides.map(there).iter().sum::<usize>()
                        + sides
                            .iter()
                            .filter_map(|side| anew.get(&(side.0, amount)))
                            .sum::<usize>();
                    let counted = rows
                        .iter()
                        .filter(|row| row.1 == amount && sides.iter().any(|side| side.0 == row.0))
                        .count();
                    if counted > most {
                        wrong.insert(format!(
                            "accounts {} and {} count {counted} of {amount} together, the messages allow {most}",
                            sides[0].0.min(sides[1].0),
                            sides[0].0.max(sides[1].0)
                        ));
                    }
                }
            }
        }
        wrong.into_iter().collect()
    }

    /// Checks every account against the messages, and that every bank account of a live connection is the one its stored account names: this branch replaces none.
    fn check(&mut self) -> Result<(), String> {
        let named: Vec<_> = self
            .stored()
            .into_iter()
            .map(|(account, _, feed)| (account, feed))
            .collect();
        for (at, bank) in self.banks.iter().enumerate().filter(|(_, bank)| bank.live) {
            for side in 0..2 {
                let row = (bank.holders[side], Some((bank.id.0, feed(at, side))));
                if !named.contains(&row) {
                    return Err(format!(
                        "a live bank account was replaced: {row:?} of {named:?}"
                    ));
                }
            }
        }
        let rows = self.rows();
        for account in self.accounts.clone() {
            for amount in [500, 510, 600, 610] {
                let (sure, most) = self.bounds(account, amount);
                if most > 0 {
                    self.count(if sure == most {
                        "totals the messages fix exactly"
                    } else {
                        "totals the messages leave a range for"
                    });
                }
            }
        }
        let (wrong, beside) = self.judge(&rows);
        for (all, now) in self.beside.iter_mut().zip(beside) {
            *all |= now > 0;
        }
        if wrong.is_empty() {
            Ok(())
        } else {
            Err(wrong.join("; "))
        }
    }
}

/// Why a purchase can count beside the ones a removed connection reported: its amount changed, or only its account did.
const BESIDE: [&str; 2] = ["changed", "returned"];

/// Runs a history and checks it after each act: what it counted, with the first act that left a wrong total and whether a correction came before it.
fn run(acts: Vec<Act>) -> (World, Option<(usize, String, bool)>) {
    let mut world = World::new();
    let mut wrong = None;
    for (step, act) in acts.into_iter().enumerate() {
        world.act(act);
        if let Err(why) = world.check() {
            wrong = Some((step, why, world.corrected));
            break;
        }
    }
    // A thing done before a correction, and one done after a correction, once for each history.
    let last = world
        .done
        .iter()
        .rposition(|(what, _)| what.starts_with("correct "));
    let mut combined = BTreeSet::new();
    for (at, (what, after)) in world.done.iter().enumerate() {
        if last.is_some_and(|last| at < last) {
            combined.insert(format!("before a correction: {what}"));
        }
        if *after {
            combined.insert(format!("after a correction: {what}"));
        }
    }
    for one in combined {
        world.count(one);
    }
    for (shape, what) in BESIDE.iter().enumerate() {
        if world.beside[shape] {
            world.count(format!(
                "histories where a {what} purchase counts beside a removed connection's"
            ));
        }
    }
    (world, wrong)
}

fn add(all: &mut Counts, counts: &Counts) {
    for (what, times) in counts {
        *all.entry(what.clone()).or_default() += times;
    }
}

/// Every history the product can make counts what the banks' messages and the files say, after each act, and no account whose connection is live ever has a bank account that was replaced.
#[test]
fn corrections_after_everything_the_product_can_do_count_what_the_banks_say() {
    let all = Mutex::new(Counts::new());
    let mut runner = proptest::test_runner::TestRunner::new(crate::proptest_cases::config(48));
    let done = runner.run(&acts(), |acts| {
        let (world, wrong) = run(acts);
        add(&mut all.lock().unwrap(), &world.counts);
        match wrong {
            None => Ok(()),
            Some((step, why, _)) => Err(TestCaseError::fail(format!("act {step}: {why}"))),
        }
    });
    for (what, times) in all.into_inner().unwrap() {
        println!("{times:>8} {what}");
    }
    if let Err(error) = done {
        panic!("{error}");
    }
}

/// A removed connection reported a purchase of 5.00, and a connection had one and left it. The account can hold none only when that connection is a later one and it happened after the removal: the open fault #573.
#[test]
fn only_a_purchase_that_left_after_the_removal_can_have_taken_one_along() {
    let account = AccountId(1);
    let bank = |live: bool| Bank {
        id: ConnectionId(0),
        item: String::new(),
        named: true,
        live,
        holders: [account, AccountId(2)],
        words: BTreeMap::new(),
        left: Vec::new(),
        withdrawn: BTreeMap::new(),
        returned: Vec::new(),
        renamed: [0; PURCHASES.len()],
    };
    for (case, live, at, posted, removed, expected) in [
        ("after the removal", false, 1, (0, 500), vec![0], 0),
        ("before the removal", false, 1, (0, 500), vec![], 1),
        ("not removed", true, 1, (0, 500), vec![], 1),
        ("another amount", false, 1, (0, 600), vec![0], 1),
        ("another account", false, 1, (1, 500), vec![0], 1),
        ("the same connection", false, 0, (0, 500), vec![], 1),
        ("an earlier connection", false, 1, (0, 500), vec![1], 1),
    ] {
        let mut world = World::new();
        world.banks = vec![bank(live), bank(true)];
        // The other connection comes after the one that reported the purchase, except in the last case.
        let reported = usize::from(case == "an earlier connection");
        if reported == 1 {
            world.banks.reverse();
        }
        let word = ("0-0-0".to_owned(), Some((0, 500)));
        world.banks[reported].words.extend([word]);
        let left = ("1-1-0".to_owned(), posted, removed);
        world.banks[if reported == 1 { 0 } else { at }]
            .left
            .push(left);

        assert_eq!(world.bounds(account, 500), (expected, 1), "{case}");
    }

    for (names, expected) in [(["1-1-0", "1-1-0"], 1), (["1-1-0", "1-1-1"], 0)] {
        let mut world = World::new();
        world.banks = vec![bank(false), bank(true)];
        let words = ["0-0-0", "0-0-1"].map(|name| (name.to_owned(), Some((0, 500))));
        world.banks[0].words.extend(words);
        let left = names.map(|name| (name.to_owned(), (0, 500), vec![0]));
        world.banks[1].left.extend(left);

        assert_eq!(world.bounds(account, 500), (expected, 2), "{names:?}");
    }
}

/// The one case in which a purchase counts beside the ones a removed connection reported: the new connection changed the amount of a purchase the removed one also had. The check still refuses the purchase counted with both its amounts.
#[test]
fn a_purchase_whose_amount_a_new_connection_changed_counts_once() {
    let connect = |answers| Act::Connect {
        named: true,
        answers,
        again: false,
    };
    let (world, wrong) = run(vec![
        connect([5, 5]),
        Act::Sync(
            0,
            vec![Word::Report(0, 0, 1, false), Word::Report(2, 0, 0, false)],
        ),
        Act::Remove(0),
        connect([0, 5]),
        Act::Sync(0, vec![Word::Report(0, 0, 0, false)]),
        Act::Sync(0, vec![Word::Report(0, 0, 1, false)]),
    ]);

    assert_eq!(wrong, None);
    let account = world.accounts[0].0;
    assert_eq!(world.rows(), [(account, 510), (account, 510)]);
    let twice = [(account, 500), (account, 510), (account, 510)];
    let (wrong, _) = world.judge(&twice);
    assert_eq!(
        wrong,
        ["account 1 counts 2 of 510, the messages allow 1 to 1"]
    );
}

/// A removed connection reported two purchases, and the new connection reports one of them, which then changes until it equals the other one: directly, after a withdrawal, after a time in another account, or because the removed connection had moved the other one. The purchase keeps its identifier, so it is the one it was before; the other one is still there, and both count.
#[test]
fn a_changed_purchase_counts_beside_the_other_one_of_a_removed_connection_that_it_now_equals() {
    let connect = |answers| Act::Connect {
        named: true,
        answers,
        again: false,
    };
    let sync = |words| Act::Sync(0, words);
    let report = |purchase, side, amount| Word::Report(purchase, side, amount, false);
    let one = |purchase, side, amount| sync(vec![report(purchase, side, amount)]);
    let histories = [
        // The new connection only changes the amount.
        (
            vec![
                connect([0, 3]),
                sync(vec![report(0, 1, 0), report(3, 1, 0)]),
                Act::Remove(5),
                connect([1, 2]),
                one(1, 0, 0),
                one(1, 0, 1),
            ],
            [(2, 600), (2, 600)],
        ),
        // It withdraws the purchase between.
        (
            vec![
                connect([0, 3]),
                sync(vec![report(0, 1, 0), report(3, 1, 0)]),
                Act::Remove(5),
                connect([1, 2]),
                one(1, 0, 0),
                sync(vec![Word::Withdraw(1)]),
                one(1, 0, 1),
            ],
            [(2, 600), (2, 600)],
        ),
        // It reports the purchase in the other account between.
        (
            vec![
                connect([1, 5]),
                one(2, 0, 1),
                one(1, 0, 1),
                Act::Remove(7),
                connect([0, 4]),
                one(1, 0, 0),
                one(1, 1, 0),
                one(1, 0, 1),
            ],
            [(1, 600), (1, 600)],
        ),
        (
            vec![
                connect([4, 0]),
                sync(vec![report(1, 0, 1), report(3, 0, 1)]),
                Act::Remove(0),
                connect([5, 0]),
                one(3, 1, 1),
                one(3, 0, 1),
                one(3, 1, 0),
            ],
            [(1, 600), (1, 600)],
        ),
        // The removed connection had moved the purchase that stays.
        (
            vec![
                connect([4, 3]),
                sync(vec![report(0, 1, 0), report(3, 1, 0)]),
                one(0, 0, 0),
                Act::Remove(3),
                connect([1, 0]),
                one(1, 0, 1),
                one(1, 1, 0),
            ],
            [(1, 500), (1, 500)],
        ),
    ];
    for (at, (acts, right)) in histories.into_iter().enumerate() {
        let (world, wrong) = run(acts);

        assert_eq!((at, wrong), (at, None));
        assert_eq!((at, world.rows()), (at, right.to_vec()));
        assert_eq!((at, world.beside), (at, [true, false]));
        // A third one is one too many.
        let [(account, amount), _] = right;
        assert_eq!(
            world.judge(&[(account, amount); 3]).0,
            [format!(
                "account {account} counts 3 of {amount}, the messages allow 1 to 2"
            )]
        );
    }
}

/// The new connection also reports the purchase that the changed one now equals. Then the two it reports are all there are.
#[test]
fn a_changed_purchase_that_equals_another_one_its_connection_reports_makes_two() {
    let connect = |answers| Act::Connect {
        named: true,
        answers,
        again: false,
    };
    let report = |purchase, amount| Word::Report(purchase, 0, amount, false);
    let (world, wrong) = run(vec![
        connect([5, 5]),
        Act::Sync(0, vec![report(2, 0), report(3, 0)]),
        Act::Remove(0),
        connect([0, 5]),
        Act::Sync(0, vec![report(1, 0), report(3, 0)]),
        Act::Sync(0, vec![report(1, 1)]),
    ]);

    assert_eq!(wrong, None);
    assert_eq!(world.beside, [false, false]);
    let account = world.accounts[0].0;
    assert_eq!(world.rows(), [(account, 600), (account, 600)]);
    for counted in [3, 4] {
        assert_eq!(
            world.judge(&vec![(account, 600); counted]).0,
            [format!(
                "account 1 counts {counted} of 600, the messages allow 2 to 2"
            )]
        );
    }
}

/// The other case: the removed connection itself had moved one of two equal purchases to the other account, and the new connection reports the one that stayed there too, by a withdrawal and a new report or in one update. The removed connection had both under one identifier each, so both count, in the account they are in now.
#[test]
fn an_equal_purchase_that_a_new_connection_moves_after_the_other_one_counts_beside_it() {
    let connect = |answers| Act::Connect {
        named: true,
        answers,
        again: false,
    };
    let report = |purchase, side| Word::Report(purchase, side, 0, false);
    let before = [
        connect([5, 5]),
        Act::Sync(0, vec![report(0, 0), report(2, 0)]),
        Act::Sync(0, vec![report(2, 1)]),
        Act::Remove(0),
        connect([0, 0]),
        Act::Sync(0, vec![report(0, 0)]),
    ];
    let withdrawn = [
        Act::Sync(0, vec![Word::Withdraw(0)]),
        Act::Sync(0, vec![report(0, 1)]),
    ];
    let moved = [Act::Sync(0, vec![report(0, 1)])];
    for then in [&withdrawn[..], &moved[..]] {
        let (world, wrong) = run([&before[..], then].concat());

        assert_eq!(wrong, None);
        assert_eq!(world.beside, [false, true]);
        let [first, second] = [world.accounts[0].0, world.accounts[1].0];
        assert_eq!(world.rows(), [(second, 500), (second, 500)]);
        // The purchase that moved also stays where it was.
        let stays = [(first, 500), (second, 500), (second, 500)];
        assert_eq!(
            world.judge(&stays).0,
            [
                "account 2 counts 2 of 500, the messages allow 1 to 1",
                "accounts 1 and 2 count 3 of 500 together, the messages allow 2",
            ]
        );
        assert_eq!(
            world.judge(&[(second, 500); 3]).0,
            [
                "account 2 counts 3 of 500, the messages allow 1 to 2",
                "accounts 1 and 2 count 3 of 500 together, the messages allow 2",
            ]
        );
    }
}

/// A removed connection reported two purchases in two accounts, and a new connection moves one of them into the other account, in two updates or in one. Two purchases are right there. When the two are equal, one counts: a known fault, the same without a correction (#432).
#[test]
fn two_purchases_of_a_removed_connection_stay_two_when_a_new_connection_moves_one() {
    let connect = |answers| Act::Connect {
        named: true,
        answers,
        again: false,
    };
    let report = |purchase, side| Act::Sync(0, vec![Word::Report(purchase, side, 0, false)]);
    for (other, amount) in [(2, 500), (3, 600)] {
        let before = [
            connect([5, 5]),
            report(0, 0),
            report(other, 1),
            Act::Remove(0),
            connect([0, 0]),
            report(0, 0),
        ];
        let withdrawn = [Act::Sync(0, vec![Word::Withdraw(0)]), report(0, 1)];
        let moved = [report(0, 1)];
        for then in [&withdrawn[..], &moved[..]] {
            let (world, wrong) = run([&before[..], then].concat());

            assert_eq!(wrong, None);
            let second = world.accounts[1].0;
            let mut right = vec![(second, 500), (second, amount)];
            let equal = right[0] == right[1];
            if exempt_until_fixed(
                432,
                "a purchase that a new connection moves joins an equal one of the removed connection",
                equal,
            ) {
                right.pop();
            }
            assert_eq!(world.rows(), right);
        }
    }
}

/// The bank gives a purchase a new identifier, and a removed connection reported it and an equal one. Both stay counted until the bank withdraws one.
#[test]
fn a_new_identifier_of_a_purchase_leaves_two_of_a_removed_connection() {
    let connect = |answers| Act::Connect {
        named: true,
        answers,
        again: false,
    };
    let say = |word| Act::Sync(0, vec![word]);
    let acts = [
        connect([5, 5]),
        say(Word::Report(0, 0, 0, false)),
        say(Word::Report(2, 0, 0, false)),
        Act::Remove(0),
        connect([0, 0]),
        say(Word::Report(0, 0, 0, false)),
        say(Word::Post(0, 0, 0)),
        say(Word::Withdraw(0)),
    ];
    for (played, counted) in [(acts.len() - 1, 2), (acts.len(), 1)] {
        let (world, wrong) = run(acts[..played].to_vec());
        assert_eq!(wrong, None);
        assert_eq!(world.rows(), vec![(world.accounts[0].0, 500); counted]);
    }
}

/// The same, after the bank moved the purchase to the account where the removed connection reported two equal ones. The purchase then has a link of each account's feed.
#[test]
fn a_new_identifier_of_a_purchase_that_moved_leaves_two_of_a_removed_connection() {
    let connect = |answers| Act::Connect {
        named: true,
        answers,
        again: false,
    };
    let say = |words: Vec<Word>| Act::Sync(0, words);
    let report = |purchase, side| Word::Report(purchase, side, 0, false);
    let (world, wrong) = run(vec![
        connect([5, 5]),
        say(vec![report(0, 0), report(1, 1), report(2, 1)]),
        Act::Remove(0),
        connect([0, 0]),
        say(vec![report(0, 0)]),
        say(vec![report(0, 1)]),
        say(vec![Word::Post(0, 1, 0)]),
    ]);
    assert_eq!(wrong, None);
    assert_eq!(world.rows(), [(world.accounts[1].0, 500); 2]);
}

/// A purchase the bank moved between two accounts it lists side by side, one of which then becomes a new account: the purchase goes with the account that reports it now, and one it withdrew stays withdrawn.
#[test]
fn a_purchase_that_moved_between_two_accounts_goes_with_the_one_that_reports_it() {
    let report = |side| Act::Sync(0, vec![Word::Report(1, side, 1, false)]);
    let withdraw = Act::Sync(0, vec![Word::Withdraw(1)]);
    let start = |sides: [usize; 2]| {
        let connect = Act::Connect {
            named: true,
            answers: [5, 5],
            again: false,
        };
        vec![connect, report(sides[0]), report(sides[1])]
    };
    // Each time the first or the second of the two accounts becomes a new one, the third.
    for (sides, feed, holder) in [
        ([0, 1], 1, 2),
        ([0, 1], 0, 1),
        ([1, 0], 0, 2),
        ([1, 0], 1, 0),
    ] {
        let correct = Act::Correct {
            feed,
            to: 2,
            back: false,
        };
        let (world, wrong) = run([start(sides), vec![correct.clone()]].concat());
        assert_eq!(wrong, None);
        assert_eq!(world.rows(), [(world.accounts[holder].0, 600)]);

        let (world, wrong) = run([start(sides), vec![withdraw.clone(), correct]].concat());
        assert_eq!(wrong, None);
        assert_eq!(world.rows(), []);
    }
}
