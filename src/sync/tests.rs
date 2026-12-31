//! Syncs on the hand-written responses in `tests/fixtures/plaid/sync/`, through a local stand-in for Plaid: a first sync, a pending transaction that posts, a correction, a removal, a failure partway, and a connection the provider no longer knows (#32).

use super::{Outcome, due, next_poll_in, poll, sync, sync_and_note_consent};
use crate::captured_log::capture;
use crate::ops::{
    Agent, Caller, CloseAccountRequest, OpError, OverviewRequest, OwnerUndoRequest,
    SyncStatusRequest, accounts_and_sync_status, close_account, overview, owner_undo,
};
use crate::plaid::tests::{Fake, Reply, fixture, page_of, serve_polls};
use crate::plaid::{History, Skipped};
use crate::secret::Secret;
use crate::storage::testing::{
    account_closed, add_account, add_connection, add_spending_category, batches, classify,
    connection, entries, item_and_consent, links, list_times, refusals, repair_times, set_left_out,
    transactions,
};
use crate::storage::{
    AccountId, Applied, BatchId, ConnectionId, DATABASE_FILE, Database, KeyId, KeyKind, NewSignIn,
    Opened, PolledConnection, RepairEnd, SignInKind, open,
};
use jiff::Timestamp;
use std::path::{Path, PathBuf};
use std::sync::Arc;

const TOKEN: &str = "sentinel-access-token";

struct Setup {
    _dir: tempfile::TempDir,
    path: PathBuf,
    database: Database,
    connection: ConnectionId,
    account: AccountId,
}

fn setup() -> Setup {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(DATABASE_FILE);
    let Opened::Ready(database) = open(&path).unwrap() else {
        panic!("a new database is never newer");
    };
    let connection = add_connection(&path, "item-1", TOKEN);
    let account = add_account(&path, connection, "account-checking-1");
    Setup {
        _dir: dir,
        path,
        database,
        connection,
        account,
    }
}

fn at(minute: i64) -> Timestamp {
    Timestamp::from_millisecond(1_765_000_000_000 + minute * 60_000).unwrap()
}

fn page(name: &str) -> Reply {
    Reply::ok(fixture(&format!("sync/{name}")))
}

impl Setup {
    fn path(&self) -> &Path {
        &self.path
    }

    /// Syncs the setup's connection once against a stand-in that answers with `replies`, and returns the report and the stand-in.
    async fn sync(&self, replies: Vec<Reply>, minute: i64) -> (super::Report, Fake) {
        let fake = serve(replies).await;
        let mut polled = self
            .database
            .read(|reader| reader.connections_to_poll())
            .await
            .unwrap()
            .unwrap();
        let connection = polled.remove(0);
        assert_eq!(connection.id, self.connection);
        let report = sync(&self.database, &fake.client(), connection, at(minute)).await;
        (report, fake)
    }

    /// Syncs the setup's connection and reads its state, as a poll does for it, against a stand-in that answers with `replies`.
    async fn poll_once(&self, replies: Vec<Reply>, minute: i64) -> (super::Report, Fake) {
        let fake = serve(replies).await;
        let mut polled = self
            .database
            .read(|reader| reader.connections_to_poll())
            .await
            .unwrap()
            .unwrap();
        let report =
            sync_and_note_consent(&self.database, &fake.client(), polled.remove(0), at(minute))
                .await;
        (report, fake)
    }
}

/// The `/accounts/get` answer of the connection `item` that names `accounts`.
fn list_of(item: &str, accounts: &[&str]) -> Reply {
    let mut body: serde_json::Value = serde_json::from_str(&fixture("accounts_get.json")).unwrap();
    let account = body["accounts"][0].clone();
    body["accounts"] = accounts
        .iter()
        .map(|id| {
            let mut account = account.clone();
            account["account_id"] = (*id).into();
            account
        })
        .collect();
    body["item"]["item_id"] = item.into();
    Reply::ok(body.to_string())
}

/// A stand-in for polls whose bank lists the setup's account.
async fn serve(replies: Vec<Reply>) -> Fake {
    serve_polls(list_of("item-1", &["account-checking-1"]), replies).await
}

/// The cursor each request to the stand-in sent, none for a first fetch.
fn cursors(fake: Fake) -> Vec<Option<String>> {
    fake.requests()
        .into_iter()
        .map(|request| {
            assert_eq!(request.path, "/transactions/sync");
            request.body["cursor"].as_str().map(str::to_owned)
        })
        .collect()
}

#[tokio::test]
async fn a_first_sync_reports_the_initial_import_running_until_the_history_is_complete() {
    let setup = setup();
    let (report, fake) = setup.sync(vec![page("first_loading.json")], 0).await;
    let Outcome::Synced {
        applied, history, ..
    } = &report.outcome
    else {
        panic!("{report:?}");
    };
    assert_eq!(*history, History::Loading);
    assert_eq!(applied.added, 1);
    assert_eq!(report.summary(), "initial import still running");
    assert_eq!(cursors(fake), [None]);

    let (report, fake) = setup.sync(vec![page("history_complete.json")], 1).await;
    let Outcome::Synced {
        applied,
        skipped,
        history,
    } = &report.outcome
    else {
        panic!("{report:?}");
    };
    assert_eq!(*history, History::Complete);
    assert_eq!((applied.added, applied.unknown_account), (2, 1));
    assert_eq!(
        *skipped,
        Skipped {
            not_usd: 1,
            unreadable: 0
        }
    );
    assert_eq!(
        report.summary(),
        "added 2, linked 0, updated 0, removed 0, pending replaced 0; skipped 1 not in US dollars; kept 1 refused"
    );
    assert_eq!(cursors(fake), [Some("cursor-1".to_owned())]);

    let stored = transactions(setup.path());
    let amounts: Vec<_> = stored
        .iter()
        .map(|row| (row.amount, row.state.as_str(), row.counted))
        .collect();
    assert_eq!(
        amounts,
        [
            (7210, "posted", true),
            (-150_000, "posted", true),
            (2834, "pending", false)
        ]
    );
    assert!(stored.iter().all(|row| row.account == setup.account));
    let connection = connection(setup.path(), setup.connection);
    assert_eq!(connection.cursor, "cursor-2");
    assert!(connection.history_complete);
}

#[tokio::test]
async fn a_pending_transaction_that_posts_is_linked_and_takes_its_category() {
    let setup = setup();
    setup.sync(vec![page("first_loading.json")], 0).await;
    setup.sync(vec![page("history_complete.json")], 1).await;
    let pending = transactions(setup.path())[2].id;
    let coffee = add_spending_category(setup.path(), "Test coffee");
    let classified = classify(setup.path(), pending, coffee);

    let (report, _) = setup.sync(vec![page("pending_posts.json")], 2).await;
    let Outcome::Synced { applied, .. } = report.outcome else {
        panic!("{report:?}");
    };
    assert_eq!(
        (applied.added, applied.removed, applied.replaced_pending),
        (1, 1, 1)
    );
    let stored = transactions(setup.path());
    let posted = stored.last().unwrap();
    assert_eq!(posted.state, "posted");
    assert_eq!(posted.amount, 2834);
    assert_eq!(posted.authorized_date.as_deref(), Some("2026-12-02"));
    assert_eq!(posted.replaced_pending, Some(pending));
    assert_eq!(
        (posted.category, posted.category_set_by),
        (Some(coffee), Some(classified))
    );
    assert!(posted.counted);
    assert!(
        !stored[2].counted,
        "the pending transaction is never counted"
    );
}

#[tokio::test]
async fn a_correction_updates_the_transaction_and_a_removal_ends_its_link() {
    let setup = setup();
    setup.sync(vec![page("first_loading.json")], 0).await;
    setup.sync(vec![page("history_complete.json")], 1).await;

    let (report, _) = setup.sync(vec![page("correction.json")], 2).await;
    let Outcome::Synced { applied, .. } = report.outcome else {
        panic!("{report:?}");
    };
    assert_eq!((applied.added, applied.updated), (0, 1));
    assert_eq!(transactions(setup.path())[0].amount, 7212);

    let (report, _) = setup.sync(vec![page("removal.json")], 3).await;
    let Outcome::Synced { applied, .. } = report.outcome else {
        panic!("{report:?}");
    };
    assert_eq!(applied.removed, 1);
    let stored = transactions(setup.path());
    assert_eq!(stored.len(), 3, "the row is kept");
    assert!(!stored[1].counted);
    assert!(links(setup.path())[1].removed);
}

/// A later copy that is not in US dollars is the bank's latest word, so it replaces the open refusal and the transaction is listed once, with the reason and the warning of that copy. The report counts it as skipped only (ADR-0023 decisions 25 and 36).
#[tokio::test]
async fn a_later_copy_that_is_not_in_us_dollars_replaces_the_refusal_and_its_warning() {
    let setup = setup();
    let correction = fixture("sync/correction.json");
    let refused = correction.replace("72.12", "12.345");
    let skipped = correction.replace("\"USD\"", "\"EUR\"");
    assert_ne!(refused, correction);
    assert_ne!(skipped, correction);

    setup.sync(vec![Reply::ok(refused)], 0).await;
    let (report, _) = setup.sync(vec![Reply::ok(skipped)], 1).await;
    assert_eq!(
        report.summary(),
        "added 0, linked 0, updated 0, removed 0, pending replaced 0; skipped 1 not in US dollars; kept 0 refused"
    );

    let status = accounts_and_sync_status(
        &setup.database,
        Caller::Owner,
        SyncStatusRequest::default(),
        true,
        at(1),
    )
    .await
    .unwrap();
    assert_eq!(
        serde_json::to_value(&status).unwrap()["refused"],
        serde_json::json!([{
            "connection": setup.connection,
            "reason": "not_usd",
            "count": 1,
            "warning": "These bank transactions are not in US dollars, so Bagang does not take them in and no total includes them. Say so when you give the totals. If one was taken in as US dollars before, that earlier amount is still counted. One leaves this count when the bank removes it or sends it in US dollars. For a removed connection it stays, and a new connection may have sent the same transaction again."
        }])
    );
}

/// The identifier and the reason of the one open refusal, when there is one.
type Refusal<'a> = Option<(&'a str, &'a str)>;

/// The amount of a copy that [`Setup::sync_pages`] sends for an account the engine does not know.
const UNKNOWN: &str = "8.88";

/// The lists of one page: the added and the modified copies, each as its identifier and the amount as the bank writes it, and the identifiers the page removes.
type Lists<'a> = (
    &'a [(&'a str, &'a str)],
    &'a [(&'a str, &'a str)],
    &'a [&'a str],
);

impl Setup {
    /// Syncs one update that arrives in `pages`, and returns what it applied.
    async fn sync_pages(&self, pages: &[Lists<'_>], minute: i64) -> Applied {
        let replies = pages
            .iter()
            .enumerate()
            .map(|(index, (added, modified, removed))| {
                let next = format!("cursor-{minute}-{index}");
                let more = index + 1 < pages.len();
                let page = page_of(added, modified, removed, &next, more);
                Reply::ok(page.replace(
                    &format!(r#""account-checking-1", "amount": {UNKNOWN}"#),
                    &format!(r#""account-new-7", "amount": {UNKNOWN}"#),
                ))
            })
            .collect();
        let (report, fake) = self.sync(replies, minute).await;
        assert_eq!(fake.requests().len(), pages.len(), "every page is read");
        let Outcome::Synced { applied, .. } = report.outcome else {
            panic!("{report:?}");
        };
        applied
    }

    /// The amount of each counted transaction, in the order stored.
    fn counted(&self) -> Vec<i64> {
        transactions(self.path())
            .into_iter()
            .filter(|stored| stored.counted)
            .map(|stored| stored.amount)
            .collect()
    }

    /// The identifier and the reason of each refusal still open, in the order stored.
    fn open_refusals(&self) -> Vec<(String, String)> {
        refusals(self.path())
            .into_iter()
            .filter(|refusal| refusal.resolution.is_none())
            .map(|refusal| (refusal.identifier.unwrap(), refusal.reason))
            .collect()
    }
}

/// The later page decides, whichever of its lists holds the copy: a modified copy of page 1 is older than an added copy of page 2 (ADR-0006 decision 14).
#[tokio::test]
async fn an_update_that_names_a_purchase_on_two_pages_stores_the_amount_of_the_later_page() {
    let setup = setup();
    setup.sync_pages(&[(&[("t-1", "5.00")], &[], &[])], 0).await;
    let pages: [Lists<'_>; 2] = [
        (&[], &[("t-1", "6.00")], &[]),
        (&[("t-1", "7.00")], &[], &[]),
    ];
    let applied = setup.sync_pages(&pages, 1).await;
    assert_eq!((applied.added, applied.updated), (0, 1));
    assert_eq!(setup.counted(), [700]);
}

/// A removal and a copy of one identifier on two pages: the purchase is counted once when the copy is on the later page, and not at all when the removal is (ADR-0006 decision 6).
#[tokio::test]
async fn a_purchase_removed_on_one_page_and_sent_on_another_ends_as_the_later_page_says() {
    let sent: Lists<'_> = (&[("t-1", "7.00")], &[], &[]);
    let removed: Lists<'_> = (&[], &[], &["t-1"]);
    for held in [false, true] {
        for (pages, counted) in [([removed, sent], vec![700]), ([sent, removed], vec![])] {
            let setup = setup();
            if held {
                setup.sync_pages(&[(&[("t-1", "5.00")], &[], &[])], 0).await;
            }
            setup.sync_pages(&pages, 1).await;
            assert_eq!(setup.counted(), counted, "held {held}, {pages:?}");
        }
    }
}

/// A purchase that one page removes and a later page sends again unchanged keeps its transaction and its category, as it does when a later update sends it again (ADR-0006 decision 6).
#[tokio::test]
async fn a_purchase_removed_and_sent_again_on_a_later_page_keeps_its_transaction_and_category() {
    let sent: Lists<'_> = (&[("t-1", "5.00")], &[], &[]);
    let removed: Lists<'_> = (&[], &[], &["t-1"]);
    let updates: [&[&[Lists<'_>]]; 2] = [&[&[removed, sent]], &[&[removed], &[sent]]];
    for again in updates {
        let setup = setup();
        setup.sync_pages(&[sent], 0).await;
        let first = transactions(setup.path())[0].id;
        let category = add_spending_category(setup.path(), "Test food");
        classify(setup.path(), first, category);
        for (minute, pages) in (1..).zip(again) {
            setup.sync_pages(pages, minute).await;
        }
        let stored: Vec<_> = transactions(setup.path())
            .into_iter()
            .map(|stored| (stored.id, stored.category, stored.counted))
            .collect();
        assert_eq!(stored, [(first, Some(category), true)], "{again:?}");
    }
}

/// A copy the engine refuses on one page and another word on its identifier on the other page: a later readable copy or removal ends the refusal, and a later refused copy is listed beside what the earlier page left stored (ADR-0023 decision 36).
#[tokio::test]
async fn a_refused_copy_is_listed_unless_a_later_page_sends_a_readable_one_or_a_removal() {
    let refused = [("t-1", "12.345")];
    let readable = [("t-1", "7.00")];
    let removal: Lists<'_> = (&[], &[], &["t-1"]);
    let cases: [([Lists<'_>; 2], &[i64], bool); 6] = [
        ([(&[], &refused, &[]), (&readable, &[], &[])], &[700], false),
        ([(&refused, &[], &[]), (&[], &readable, &[])], &[700], false),
        ([(&[], &readable, &[]), (&refused, &[], &[])], &[700], true),
        ([(&readable, &[], &[]), (&[], &refused, &[])], &[700], true),
        ([(&refused, &[], &[]), removal], &[], false),
        ([removal, (&refused, &[], &[])], &[], true),
    ];
    for (pages, counted, listed) in cases {
        let setup = setup();
        setup.sync_pages(&[(&[("t-1", "5.00")], &[], &[])], 0).await;
        let applied = setup.sync_pages(&pages, 1).await;
        assert_eq!(setup.counted(), counted, "{pages:?}");
        assert_eq!(applied.refused, usize::from(listed), "{pages:?}");
        let open = listed.then(|| ("t-1".to_owned(), "more_than_two_decimals".to_owned()));
        assert_eq!(setup.open_refusals(), Vec::from_iter(open), "{pages:?}");
    }
}

/// A copy for an account the engine does not know is refused like any other, so it changes nothing an earlier page says about its identifier. It is listed unless a later page removes the purchase or sends it for a known account (ADR-0023 decision 36).
#[tokio::test]
async fn a_copy_for_an_unknown_account_leaves_what_an_earlier_page_says() {
    let unknown = [("t-1", UNKNOWN)];
    let corrected = [("t-1", "6.00")];
    let readable = [("t-1", "7.00")];
    let new = [("t-2", "3.00")];
    let new_unknown = [("t-2", UNKNOWN)];
    let removal: Lists<'_> = (&[], &[], &["t-1"]);
    let added_unknown: Lists<'_> = (&unknown, &[], &[]);
    let modified: Lists<'_> = (&[], &corrected, &[]);
    let listed = Some(("t-1", "unknown_account"));
    let cases: [(&[Lists<'_>], &[i64], Refusal<'_>); 15] = [
        (&[removal, added_unknown], &[], listed),
        (&[removal, (&[], &unknown, &[])], &[], listed),
        (&[modified, added_unknown], &[600], listed),
        (
            &[(&corrected, &[], &[]), (&[], &unknown, &[])],
            &[600],
            listed,
        ),
        (&[modified, (&readable, &unknown, &[])], &[600], listed),
        (&[added_unknown, added_unknown], &[500], listed),
        (&[added_unknown, (&[], &unknown, &[])], &[500], listed),
        (
            &[(&new, &[], &[]), (&new_unknown, &[], &[])],
            &[500, 300],
            Some(("t-2", "unknown_account")),
        ),
        (&[added_unknown, modified], &[600], None),
        (&[added_unknown, removal], &[], None),
        (&[modified, (&unknown, &readable, &[])], &[700], None),
        (
            &[modified, added_unknown, (&readable, &[], &[])],
            &[700],
            None,
        ),
        (
            &[removal, added_unknown, (&readable, &[], &[])],
            &[700],
            None,
        ),
        (&[modified, added_unknown, removal], &[], None),
        (
            &[removal, added_unknown, (&[("t-1", "12.345")], &[], &[])],
            &[],
            Some(("t-1", "more_than_two_decimals")),
        ),
    ];
    for (pages, counted, refusal) in cases {
        let setup = setup();
        setup.sync_pages(&[(&[("t-1", "5.00")], &[], &[])], 0).await;
        let applied = setup.sync_pages(pages, 1).await;
        assert_eq!(setup.counted(), counted, "{pages:?}");
        let refused = usize::from(refusal.is_some());
        assert_eq!(
            (applied.refused, applied.unknown_account),
            (refused, refused),
            "{pages:?}"
        );
        assert_eq!(refusals(setup.path()).len(), refused, "{pages:?}");
        let open = refusal.map(|(id, reason)| (id.to_owned(), reason.to_owned()));
        assert_eq!(setup.open_refusals(), Vec::from_iter(open), "{pages:?}");
    }
}

/// A page that removes a purchase and also sends it for an unknown account only removes it: the copy is not listed.
#[tokio::test]
async fn inside_one_page_a_removal_wins_over_a_copy_for_an_unknown_account() {
    let setup = setup();
    setup.sync_pages(&[(&[("t-1", "5.00")], &[], &[])], 0).await;
    let page: Lists<'_> = (&[("t-1", UNKNOWN)], &[("t-1", UNKNOWN)], &["t-1"]);
    let applied = setup.sync_pages(&[page], 1).await;
    assert_eq!((applied.removed, applied.refused), (1, 0));
    assert_eq!(applied.unknown_account, 0);
    assert_eq!(setup.counted(), [0; 0]);
    assert_eq!(setup.open_refusals(), []);
}

/// A page that sends a purchase for a known and for an unknown account is read from the later of the two copies.
#[tokio::test]
async fn inside_one_page_the_later_of_a_known_and_an_unknown_account_decides() {
    let known = [("t-1", "6.00")];
    let unknown = [("t-1", UNKNOWN)];
    let cases: [(Lists<'_>, &[i64], usize); 2] = [
        ((&known, &unknown, &[]), &[500], 1),
        ((&unknown, &known, &[]), &[600], 0),
    ];
    for (page, counted, refused) in cases {
        let setup = setup();
        setup.sync_pages(&[(&[("t-1", "5.00")], &[], &[])], 0).await;
        let applied = setup.sync_pages(&[page], 1).await;
        assert_eq!(setup.counted(), counted, "{page:?}");
        assert_eq!(
            (applied.refused, applied.unknown_account),
            (refused, refused),
            "{page:?}"
        );
        assert_eq!(setup.open_refusals().len(), refused, "{page:?}");
    }
}

/// Inside one page a removal wins over every copy of its identifier, a modified copy over an added one, and the last of a readable and a refused copy decides whether the refusal is kept.
#[tokio::test]
async fn inside_one_page_the_bank_s_latest_word_on_an_identifier_decides() {
    let setup = setup();
    let page: Lists<'_> = (
        &[
            ("t-removed", "12.345"),
            ("t-both", "9.00"),
            ("t-later", "12.345"),
            ("t-later", "1.00"),
            ("t-earlier", "2.00"),
            ("t-modified", "12.345"),
        ],
        &[
            ("t-earlier", "12.345"),
            ("t-modified", "3.00"),
            ("t-both", "4.00"),
            ("t-gone", "5.00"),
        ],
        &["t-removed", "t-gone"],
    );
    let applied = setup.sync_pages(&[page], 0).await;
    assert_eq!((applied.added, applied.refused), (4, 1));
    let mut counted = setup.counted();
    counted.sort_unstable();
    assert_eq!(counted, [100, 200, 300, 400]);
    assert_eq!(
        setup.open_refusals(),
        [("t-earlier".to_owned(), "more_than_two_decimals".to_owned())]
    );
}

/// A copy for an unknown account and a refused copy of one identifier: whichever the bank sent last is the one refusal kept, inside one page and across two.
#[tokio::test]
async fn the_last_of_an_unknown_account_copy_and_a_refused_copy_is_the_one_kept() {
    let unknown = ("t-x", "1.00");
    let refused = ("t-x", "12.345");
    let cases = [
        (vec![vec![unknown, refused]], "more_than_two_decimals"),
        (vec![vec![refused, unknown]], "unknown_account"),
        (vec![vec![unknown], vec![refused]], "more_than_two_decimals"),
        (vec![vec![refused], vec![unknown]], "unknown_account"),
    ];
    for (pages, reason) in cases {
        let setup = setup();
        let replies = (1..)
            .zip(&pages)
            .map(|(number, added)| {
                let next = format!("cursor-{number}");
                let page = page_of(added, &[], &[], &next, number < pages.len());
                Reply::ok(page.replace(
                    r#""account-checking-1", "amount": 1.00"#,
                    r#""account-new-7", "amount": 1.00"#,
                ))
            })
            .collect();
        let (report, _) = setup.sync(replies, 0).await;
        let Outcome::Synced { applied, .. } = report.outcome else {
            panic!("{report:?}");
        };
        assert_eq!(
            (applied.refused, applied.unknown_account),
            (1, 1),
            "{pages:?}: the copy for an unknown account is counted, whichever refusal is kept"
        );
        assert_eq!(setup.counted(), [0; 0], "{pages:?}");
        assert_eq!(
            setup.open_refusals(),
            [("t-x".to_owned(), reason.to_owned())],
            "{pages:?}"
        );
    }
}

#[tokio::test]
async fn a_failure_partway_applies_nothing_and_the_next_sync_starts_from_the_stored_bookmark() {
    let setup = setup();
    setup.sync(vec![page("first_loading.json")], 0).await;
    let rows = transactions(setup.path());
    let batches_before = batches(setup.path()).len();

    let (report, fake) = setup
        .sync(vec![page("two_pages_1.json"), Reply::status(500, "{}")], 1)
        .await;
    assert!(report.failed(), "{report:?}");
    assert_eq!(
        cursors(fake),
        [Some("cursor-1".to_owned()), Some("cursor-6a".to_owned())]
    );
    assert_eq!(
        transactions(setup.path()),
        rows,
        "the first page is dropped"
    );
    assert_eq!(batches(setup.path()).len(), batches_before);
    let stored = connection(setup.path(), setup.connection);
    assert_eq!(stored.cursor, "cursor-1");
    assert_eq!(
        stored.last_error.as_deref(),
        Some("Plaid refused the call with HTTP status 500 and error code none")
    );

    let (report, fake) = setup
        .sync(vec![page("two_pages_1.json"), page("two_pages_2.json")], 2)
        .await;
    assert!(!report.failed(), "{report:?}");
    assert_eq!(
        cursors(fake),
        [Some("cursor-1".to_owned()), Some("cursor-6a".to_owned())],
        "the update starts again from the stored bookmark"
    );
    let stored = transactions(setup.path());
    assert_eq!(stored.len(), 3);
    assert!(
        !stored[0].counted,
        "the removal on the second page is applied"
    );
    let stored = connection(setup.path(), setup.connection);
    assert_eq!(
        (stored.cursor.as_str(), stored.last_error),
        ("cursor-6b", None)
    );
}

#[tokio::test]
async fn a_connection_the_provider_no_longer_knows_is_marked_removed_and_named_in_the_report() {
    let setup = setup();
    setup.sync(vec![page("first_loading.json")], 0).await;
    let (report, _) = setup
        .sync(
            vec![Reply::status(400, fixture("error_item_not_found.json"))],
            1,
        )
        .await;
    assert_eq!(report.outcome, Outcome::Removed);
    assert!(!report.failed());
    assert_eq!(
        report.summary(),
        format!(
            "the provider no longer knows bank connection {}; it is marked removed",
            setup.connection.0
        )
    );
    assert_eq!(
        connection(setup.path(), setup.connection).removed_at,
        Some(at(1).as_millisecond())
    );
    assert!(account_closed(setup.path(), setup.account));
    assert!(transactions(setup.path())[0].counted, "its links stay live");
}

#[tokio::test]
async fn an_update_fetched_before_the_owner_removed_the_connection_saves_nothing_and_is_no_failure()
{
    let setup = setup();
    let fake = serve(vec![page("first_loading.json")]).await;
    let polled = setup
        .database
        .read(|reader| reader.connections_to_poll())
        .await
        .unwrap()
        .unwrap()
        .remove(0);
    assert!(
        setup
            .database
            .remove_connection(setup.connection, at(0))
            .await
            .unwrap()
            .unwrap()
    );
    let before = batches(setup.path()).len();
    let report = sync(&setup.database, &fake.client(), polled, at(1)).await;
    assert_eq!(report.outcome, Outcome::RemovedMeanwhile);
    assert!(!report.failed());
    assert_eq!(
        report.summary(),
        format!(
            "bank connection {} was removed while its update was fetched; nothing was saved",
            setup.connection.0
        )
    );
    assert!(transactions(setup.path()).is_empty());
    assert_eq!(batches(setup.path()).len(), before);
    let stored = connection(setup.path(), setup.connection);
    assert_eq!(stored.cursor, "");
    assert_eq!(stored.last_ok_at, None);
    assert_eq!(stored.last_error, None);
}

#[tokio::test]
async fn a_poll_syncs_every_connection_and_one_failure_never_stops_the_others() {
    let setup = setup();
    let second = add_connection(setup.path(), "item-2", "sentinel-second-token");
    add_account(setup.path(), second, "account-checking-1");
    let fake = serve(vec![
        Reply::status(400, fixture("error_item_login_required.json")),
        item_get_with_consent(None),
        page("first_loading.json"),
        item_get_with_consent(None),
    ])
    .await;
    let reports = poll(&setup.database, &fake.client(), at(0)).await.unwrap();
    let outcomes: Vec<_> = reports
        .iter()
        .map(|report| (report.connection, report.failed()))
        .collect();
    assert_eq!(outcomes, [(setup.connection, true), (second, false)]);
    assert_eq!(
        connection(setup.path(), setup.connection)
            .last_error
            .as_deref(),
        Some("the bank connection needs the owner to sign in again")
    );
    assert_eq!(transactions(setup.path()).len(), 1);
    assert_eq!(
        tokens(fake),
        [
            TOKEN,
            TOKEN,
            TOKEN,
            "sentinel-second-token",
            "sentinel-second-token",
            "sentinel-second-token"
        ],
        "each connection's sync is followed by the reads of its state and its account list"
    );
}

/// The requests the stand-in received, as the access token each one carried.
fn tokens(fake: Fake) -> Vec<String> {
    fake.requests()
        .into_iter()
        .map(|request| request.body["access_token"].as_str().unwrap().to_owned())
        .collect()
}

#[tokio::test]
async fn a_retry_syncs_and_reads_the_state_of_only_the_connection_that_failed() {
    let setup = setup();
    let second = add_connection(setup.path(), "item-2", "sentinel-second-token");
    add_account(setup.path(), second, "account-checking-1");
    let fake = serve(vec![
        page("history_complete.json"),
        item_get_with_consent(None),
        Reply::status(500, "{}"),
        item_get_with_consent(None),
        page("history_complete.json"),
        item_get_with_consent(None),
    ])
    .await;
    let client = fake.client();
    let reports = poll(&setup.database, &client, at(0)).await.unwrap();
    let failed: Vec<_> = reports.iter().map(|report| report.failed()).collect();
    assert_eq!(failed, [false, true]);
    let reports = poll(&setup.database, &client, at(15)).await.unwrap();
    assert_eq!(reports.len(), 1);
    assert_eq!(reports[0].connection, second);
    assert!(!reports[0].failed());
    assert!(
        poll(&setup.database, &client, at(30))
            .await
            .unwrap()
            .is_empty(),
        "both synced, so neither is due 15 minutes later"
    );
    let sent: Vec<_> = fake
        .requests()
        .into_iter()
        .map(|request| {
            let token = request.body["access_token"].as_str().unwrap().to_owned();
            (request.path, token)
        })
        .collect();
    let polled = |token: &str| {
        ["/transactions/sync", "/item/get", "/accounts/get"]
            .map(|path| (path.to_owned(), token.to_owned()))
    };
    assert_eq!(
        sent,
        [
            polled(TOKEN),
            polled("sentinel-second-token"),
            polled("sentinel-second-token"),
        ]
        .concat(),
        "the healthy connection is neither synced nor read again"
    );
}

/// The words stored as the error of a connection that needs a repair.
const SIGN_IN_AGAIN: &str = "the bank connection needs the owner to sign in again";

/// The refusal of a sync because the owner must sign in again.
fn login_required() -> Reply {
    Reply::status(400, fixture("error_item_login_required.json"))
}

/// The `/item/get` answer of a connection that needs a repair.
fn state_needs_repair() -> Reply {
    Reply::ok(fixture("item_get_login_required.json"))
}

impl Setup {
    /// Asserts that the setup's connection needs a repair, first learned at minute `since`, and shows the owner why.
    fn assert_marked(&self, since: i64) {
        assert_eq!(
            repair_times(self.path(), self.connection),
            (Some(at(since).as_millisecond()), None)
        );
        assert_eq!(
            connection(self.path(), self.connection)
                .last_error
                .as_deref(),
            Some(SIGN_IN_AGAIN)
        );
    }
}

#[tokio::test]
async fn a_connection_waiting_for_a_repair_is_synced_again_after_4_hours() {
    let setup = setup();
    let fake = serve(vec![
        login_required(),
        state_needs_repair(),
        login_required(),
        state_needs_repair(),
    ])
    .await;
    let client = fake.client();
    for (minute, synced) in [(0, 1), (1, 0), (15, 0), (4 * 60 - 1, 0), (4 * 60, 1)] {
        let reports = poll(&setup.database, &client, at(minute)).await.unwrap();
        assert_eq!(reports.len(), synced, "at minute {minute}");
    }
    assert_eq!(
        fake.requests().len(),
        6,
        "two syncs, each with a state read and a list read"
    );
}

#[tokio::test]
async fn a_healed_connection_clears_the_repair_and_counts_its_purchases_once() {
    let setup = setup();
    let update =
        |added: &[(&str, &str)], next: &str| Reply::ok(page_of(added, &[], &[], next, false));
    let fake = serve(vec![
        update(&[("t-1", "5.00")], "cursor-1"),
        item_get_with_consent(None),
        login_required(),
        state_needs_repair(),
        update(&[("t-1", "5.00"), ("t-2", "7.00")], "cursor-2"),
        item_get_with_consent(None),
        update(&[], "cursor-3"),
        item_get_with_consent(None),
    ])
    .await;
    let client = fake.client();
    let period = 4 * 60;
    for minute in [0, period] {
        poll(&setup.database, &client, at(minute)).await.unwrap();
    }
    setup.assert_marked(period);
    assert_eq!(setup.counted(), [500]);

    for minute in [2 * period, 3 * period] {
        let reports = poll(&setup.database, &client, at(minute)).await.unwrap();
        assert_eq!(reports.len(), 1, "at minute {minute}");
        assert!(!reports[0].failed());
        assert_eq!(repair_times(setup.path(), setup.connection), (None, None));
        assert_eq!(connection(setup.path(), setup.connection).last_error, None);
        assert_eq!(setup.counted(), [500, 700], "at minute {minute}");
    }
    let bookmarks: Vec<_> = fake
        .requests()
        .into_iter()
        .filter(|request| request.path == "/transactions/sync")
        .map(|request| request.body["cursor"].as_str().map(str::to_owned))
        .collect();
    assert_eq!(
        bookmarks,
        [None, Some("cursor-1"), Some("cursor-1"), Some("cursor-2")]
            .map(|cursor| cursor.map(str::to_owned)),
        "the healed connection is read from where it stopped"
    );
}

#[tokio::test]
async fn a_failed_retry_keeps_the_repair_mark_and_its_first_time() {
    for failure in [login_required(), Reply::status(500, "{}")] {
        let setup = setup();
        let fake = serve(vec![
            login_required(),
            state_needs_repair(),
            failure,
            state_needs_repair(),
        ])
        .await;
        let client = fake.client();
        for minute in [0, 4 * 60] {
            let reports = poll(&setup.database, &client, at(minute)).await.unwrap();
            assert_eq!(reports.len(), 1, "at minute {minute}");
            assert!(reports[0].failed());
            setup.assert_marked(0);
        }
        assert!(
            poll(&setup.database, &client, at(4 * 60 + 15))
                .await
                .unwrap()
                .is_empty(),
            "a marked connection waits 4 hours after any failure"
        );
    }
}

#[tokio::test]
async fn a_failure_with_no_state_read_keeps_the_repair_mark() {
    let setup = setup();
    setup.sync(vec![login_required()], 0).await;
    let (report, _) = setup
        .poll_once(
            vec![Reply::status(500, "{}"), Reply::status(500, "{}")],
            4 * 60,
        )
        .await;
    assert!(report.failed());
    assert_eq!(
        repair_times(setup.path(), setup.connection),
        (Some(at(0).as_millisecond()), None)
    );
}

#[tokio::test]
async fn a_sync_that_succeeds_while_the_state_still_needs_repair_keeps_the_mark_and_waits_4_hours()
{
    let setup = setup();
    let period = 4 * 60;
    let fake = serve(vec![
        login_required(),
        state_needs_repair(),
        page("history_complete.json"),
        state_needs_repair(),
        login_required(),
        state_needs_repair(),
    ])
    .await;
    let client = fake.client();
    for (minute, synced) in [
        (0, 1),
        (period, 1),
        (period + 1, 0),
        (2 * period - 1, 0),
        (2 * period, 1),
    ] {
        let reports = poll(&setup.database, &client, at(minute)).await.unwrap();
        assert_eq!(reports.len(), synced, "at minute {minute}");
        // The successful sync cleared the mark, and the state read after it set the mark again.
        setup.assert_marked(if minute < period { 0 } else { period });
    }
    assert_eq!(setup.counted(), [-150_000], "the update was applied");
}

#[tokio::test]
async fn a_state_read_that_needs_repair_marks_a_connection_that_synced() {
    let mut unreadable_consent: serde_json::Value =
        serde_json::from_str(&fixture("item_get_login_required.json")).unwrap();
    unreadable_consent["item"]["consent_expiration_time"] = "2025-12-16T00:00:00".into();
    for state in [
        state_needs_repair(),
        Reply::ok(fixture("item_get_access_not_granted.json")),
        Reply::ok(unreadable_consent.to_string()),
        login_required(),
    ] {
        let setup = setup();
        let (report, _) = setup
            .poll_once(vec![page("history_complete.json"), state], 0)
            .await;
        assert!(!report.failed(), "the update was applied");
        setup.assert_marked(0);
    }
}

#[tokio::test]
async fn a_load_that_synced_and_needs_a_repair_is_stopped_and_asks_for_a_new_sign_in() {
    let setup = setup();
    let (report, _) = setup
        .poll_once(vec![page("first_loading.json"), state_needs_repair()], 0)
        .await;
    assert!(!report.failed(), "the update was applied");
    let caller = Caller::Agent(Agent {
        id: KeyId(1),
        name: "reader".to_owned(),
        kind: KeyKind::ReadOnly,
    });
    let request = OverviewRequest {
        from: "2026-11-01".parse().unwrap(),
        to: "2026-11-30".parse().unwrap(),
        cursor: None,
    };
    let answer = overview(&setup.database, caller, request, true, at(1))
        .await
        .unwrap();
    let notice = &serde_json::to_value(&answer).unwrap()["still_loading"][0];
    assert_eq!(
        notice["last_sync_failed"], true,
        "a sync that found a needed repair counts as failed"
    );
    let warning = notice["warning"].as_str().unwrap();
    assert!(
        warning.starts_with("This bank needs the owner to sign in again"),
        "{warning}"
    );
}

#[tokio::test]
async fn a_state_that_fails_for_another_reason_marks_no_connection_that_synced() {
    for state in ["item_get_locked.json", "item_get_other_error.json"] {
        let setup = setup();
        let state = Reply::ok(fixture(state));
        setup
            .poll_once(vec![page("history_complete.json"), state], 0)
            .await;
        assert_eq!(repair_times(setup.path(), setup.connection), (None, None));
        assert_eq!(connection(setup.path(), setup.connection).last_error, None);
    }
}

/// A connection that waits for a repair since a sync that failed at minute `failed`, or at an unknown time.
fn waiting(failed: Option<i64>) -> PolledConnection {
    PolledConnection {
        repair_needed: true,
        failing: true,
        poll_failed_at: failed.map(|minute| at(minute).as_millisecond()),
        ..polled()
    }
}

#[test]
fn the_next_poll_comes_4_hours_after_a_connection_that_waits_for_a_repair_failed() {
    let next = |failed, minute| next_poll_in(&[waiting(failed)], at(minute), &[]).as_mins();
    assert_eq!(next(Some(10), 10), 4 * 60);
    assert_eq!(next(Some(10), 25), 4 * 60 - 15);
    assert_eq!(next(Some(10), 10 * 60), 0, "the engine was stopped");
    assert_eq!(next(None, 10), 0);
}

fn polled() -> PolledConnection {
    PolledConnection {
        id: ConnectionId(1),
        provider_item: "item-1".to_owned(),
        access_token: Secret::new(TOKEN.to_owned()),
        cursor: String::new(),
        last_ok_at: Some(at(0).as_millisecond()),
        failing: false,
        repair_needed: false,
        repaired_at: None,
        poll_failed_at: None,
        history_complete: true,
    }
}

#[test]
fn a_connection_whose_history_is_loading_is_due_2_minutes_after_its_last_success() {
    let loading = PolledConnection {
        history_complete: false,
        ..polled()
    };
    assert!(!due(&loading, at(1)));
    assert!(due(&loading, at(2)), "2 minutes after its last success");
    assert!(!due(&polled(), at(2)), "a complete history waits 4 hours");
    let failing = PolledConnection {
        failing: true,
        poll_failed_at: Some(at(2).as_millisecond()),
        history_complete: false,
        ..polled()
    };
    assert!(
        !due(&failing, at(16)),
        "a failure waits 15 minutes while the history is loading too"
    );
    assert!(due(&failing, at(17)));
    let waiting = PolledConnection {
        history_complete: false,
        ..waiting(Some(2))
    };
    assert!(
        !due(&waiting, at(4 * 60 + 1)),
        "a needed repair waits 4 hours while the history is loading too"
    );
    assert!(due(&waiting, at(4 * 60 + 2)));
}

#[test]
fn a_connection_is_due_by_its_own_state() {
    let period = 4 * 60;
    let fresh = polled();
    assert!(!due(&fresh, at(1)));
    assert!(!due(&fresh, at(period - 1)));
    assert!(due(&fresh, at(period)), "4 hours after its last success");
    let never = PolledConnection {
        last_ok_at: None,
        ..polled()
    };
    assert!(due(&never, at(0)), "a connection that never synced");
    let failing = PolledConnection {
        failing: true,
        ..polled()
    };
    assert!(due(&failing, at(1)), "a connection whose last sync failed");
    let repaired = PolledConnection {
        repaired_at: Some(at(5).as_millisecond()),
        ..polled()
    };
    assert!(due(&repaired, at(6)), "a repair after the last success");
    let synced_after_repair = PolledConnection {
        last_ok_at: Some(at(10).as_millisecond()),
        repaired_at: Some(at(5).as_millisecond()),
        ..polled()
    };
    assert!(!due(&synced_after_repair, at(11)));
    assert!(
        due(&fresh, at(-1)),
        "a last success in the future, the clock having been set back"
    );
    assert!(!due(&waiting(Some(5)), at(period + 4)));
    assert!(
        due(&waiting(Some(5)), at(period + 5)),
        "4 hours after the sync that failed because of a needed repair"
    );
    assert!(
        due(&waiting(Some(10_000)), at(1)),
        "a failure in the future, the clock having been set back"
    );
    assert!(due(&waiting(None), at(1)), "a failure at an unknown time");
}

#[test]
fn a_repair_time_in_the_future_does_not_make_a_healthy_connection_due() {
    let repaired = PolledConnection {
        repaired_at: Some(at(10_000).as_millisecond()),
        ..polled()
    };
    assert!(!due(&repaired, at(1)), "the clock was set back");
    assert!(due(&repaired, at(4 * 60)), "4 hours after its last success");
}

#[tokio::test]
async fn a_failure_of_a_sync_that_began_before_a_repair_does_not_undo_the_repair() {
    for failure in [
        Reply::status(400, fixture("error_item_login_required.json")),
        Reply::status(500, "{}"),
    ] {
        let setup = setup();
        let read = setup
            .database
            .read(|reader| reader.connections_to_poll())
            .await
            .unwrap()
            .unwrap()
            .remove(0);
        // The owner finishes a repair while the sync waits for the bank.
        let (session, _) = setup
            .database
            .start_sign_in(NewSignIn {
                kind: SignInKind::Repair(setup.connection),
                link_token: Secret::new("sentinel-link-token".to_owned()),
                url: Secret::new("https://example.com/link".to_owned()),
                expires_at: at(30),
                now: at(0),
            })
            .await
            .unwrap()
            .unwrap();
        let end = setup.database.finish_repair(session.id, at(1)).await;
        assert_eq!(end.unwrap().unwrap(), RepairEnd::Finished);
        let fake = serve(vec![failure]).await;
        let report = sync(&setup.database, &fake.client(), read, at(0)).await;
        assert!(report.failed());
        assert_eq!(
            repair_times(setup.path(), setup.connection),
            (None, Some(at(1).as_millisecond()))
        );
        assert_eq!(connection(setup.path(), setup.connection).last_error, None);
        let fake = serve(vec![page("first_loading.json")]).await;
        let reports = poll(&setup.database, &fake.client(), at(2)).await.unwrap();
        assert_eq!(reports.len(), 1, "the repaired connection is due at once");
        assert!(!reports[0].failed());
    }
}

#[tokio::test]
async fn a_state_read_after_a_sync_that_began_before_a_repair_does_not_undo_the_repair() {
    let setup = setup();
    let read = setup
        .database
        .read(|reader| reader.connections_to_poll())
        .await
        .unwrap()
        .unwrap()
        .remove(0);
    let repaired = at(1).as_millisecond();
    rusqlite::Connection::open(setup.path())
        .unwrap()
        .execute(
            "UPDATE provider_connections SET repaired_at = ?1",
            [repaired],
        )
        .unwrap();
    let fake = serve(vec![page("history_complete.json"), state_needs_repair()]).await;
    sync_and_note_consent(&setup.database, &fake.client(), read, at(0)).await;
    assert_eq!(fake.requests().len(), 3, "the state and the list were read");
    assert_eq!(
        repair_times(setup.path(), setup.connection),
        (None, Some(repaired))
    );
    assert_eq!(connection(setup.path(), setup.connection).last_error, None);
}

#[tokio::test]
async fn no_key_or_token_appears_in_a_report_an_error_a_journal_entry_or_a_log_line() {
    let (captured, _guard) = capture();

    let setup = setup();
    let fake = serve(vec![
        page("first_loading.json"),
        item_get_with_consent(None),
        page("two_pages_1.json"),
        Reply::status(500, "{}"),
        item_get_with_consent(None),
        Reply::status(400, fixture("error_item_login_required.json")),
        item_get_with_consent(None),
        Reply::status(400, fixture("error_item_not_found.json")),
    ])
    .await;
    let client = fake.client();
    let mut outside = String::new();
    // Each poll comes when the connection is due: 4 hours after a success and 15 minutes after a failure.
    for minute in [0, 4 * 60, 4 * 60 + 15] {
        for report in poll(&setup.database, &client, at(minute)).await.unwrap() {
            outside.push_str(&format!("{report:?} {}\n", report.summary()));
        }
    }
    // The connection waits for a repair now, so the provider's answer that it is gone is read through a direct sync.
    let polled = setup
        .database
        .read(|reader| reader.connections_to_poll())
        .await
        .unwrap()
        .unwrap()
        .remove(0);
    let report = sync(&setup.database, &client, polled, at(4 * 60 + 16)).await;
    outside.push_str(&format!("{report:?} {}\n", report.summary()));
    outside.push_str(&format!(
        "{:?}\n",
        connection(setup.path(), setup.connection)
    ));
    outside.push_str(&captured.text());
    assert!(
        outside.contains("bank_sync"),
        "the poll logs each sync: {outside}"
    );
    // The journal holds bank text as received (ADR-0008 decision 6), and never a secret.
    let journal: String = entries(setup.path())
        .iter()
        .map(|entry| format!("{entry:?}\n"))
        .collect();
    assert!(journal.contains("GROCERY"));
    for (printed, secrets) in [
        (&outside, ["sentinel", "GROCERY"].as_slice()),
        (&journal, ["sentinel"].as_slice()),
    ] {
        for secret in secrets {
            assert!(!printed.contains(secret), "{secret} printed in: {printed}");
        }
    }
}

#[tokio::test]
async fn a_database_failure_while_applying_saves_nothing_and_is_recorded_on_the_connection() {
    let setup = setup();
    crate::storage::testing::fail_links_to(setup.path(), "transaction-1");
    let (report, _) = setup.sync(vec![page("first_loading.json")], 0).await;
    assert_eq!(
        report.outcome,
        Outcome::Failed {
            reason: "the database failed".to_owned()
        }
    );
    assert_eq!(
        report.summary(),
        format!(
            "bank connection {} failed to sync: the database failed",
            setup.connection.0
        )
    );
    assert!(transactions(setup.path()).is_empty());
    let stored = connection(setup.path(), setup.connection);
    assert_eq!(stored.cursor, "");
    assert_eq!(stored.last_error.as_deref(), Some("the database failed"));
}

#[tokio::test]
async fn a_login_the_bank_requires_again_marks_the_connection_for_repair_until_an_update_succeeds()
{
    let setup = setup();
    let login_required = || Reply::status(400, fixture("error_item_login_required.json"));
    for minute in [1, 2] {
        let (report, _) = setup.sync(vec![login_required()], minute).await;
        assert!(report.failed(), "{report:?}");
        assert_eq!(
            report.outcome,
            Outcome::Failed {
                reason: "the bank connection needs the owner to sign in again".to_owned()
            }
        );
    }
    assert_eq!(
        repair_times(setup.path(), setup.connection),
        (Some(at(1).as_millisecond()), None),
        "the time it was first learned is kept"
    );
    assert_eq!(
        connection(setup.path(), setup.connection)
            .last_error
            .as_deref(),
        Some("the bank connection needs the owner to sign in again")
    );
    assert_eq!(batches(setup.path()).len(), 1, "no batch is written");
    setup.sync(vec![page("first_loading.json")], 3).await;
    assert_eq!(repair_times(setup.path(), setup.connection), (None, None));
}

#[tokio::test]
async fn a_refused_grant_of_access_marks_the_connection_for_repair() {
    let setup = setup();
    let (report, _) = setup
        .sync(
            vec![Reply::status(400, fixture("error_access_not_granted.json"))],
            1,
        )
        .await;
    assert!(report.failed(), "{report:?}");
    assert_eq!(
        repair_times(setup.path(), setup.connection),
        (Some(at(1).as_millisecond()), None)
    );
}

#[tokio::test]
async fn a_locked_or_unfinished_login_tells_the_owner_what_to_do_and_asks_for_no_repair() {
    for (file, words) in [
        ("error_item_locked.json", "unlock"),
        (
            "error_insufficient_credentials.json",
            "run bagang bank repair",
        ),
    ] {
        let setup = setup();
        let (report, _) = setup.sync(vec![Reply::status(400, fixture(file))], 1).await;
        let Outcome::Failed { reason } = &report.outcome else {
            panic!("{report:?}");
        };
        assert!(reason.contains(words), "{file}: {reason}");
        assert!(!reason.contains("Plaid"), "{file}: {reason}");
        if file == "error_item_locked.json" {
            assert!(
                !reason.contains("connect the bank"),
                "unlocking is the only step: {reason}"
            );
        } else {
            assert_eq!(
                reason,
                "the bank asks for more sign-in details: run bagang bank repair <connection>; if the repair does not help, leave the bank connected: its posted purchases stay counted, and bagang sync-status --owner shows its state; one more account of that bank cannot be shared in this version"
            );
        }
        assert_eq!(
            connection(setup.path(), setup.connection)
                .last_error
                .as_deref(),
            Some(reason.as_str())
        );
        assert_eq!(
            repair_times(setup.path(), setup.connection),
            (None, None),
            "{file}: Plaid does not say that update mode fixes it"
        );
    }
}

#[tokio::test]
async fn a_connection_that_needs_repair_is_shown_in_accounts_and_sync_status_until_an_update_succeeds()
 {
    let setup = setup();
    let needs_repair = async || {
        let caller = Caller::Agent(Agent {
            id: KeyId(1),
            name: "agent".to_owned(),
            kind: KeyKind::ReadOnly,
        });
        let status = accounts_and_sync_status(
            &setup.database,
            caller,
            SyncStatusRequest::default(),
            true,
            jiff::Timestamp::now(),
        )
        .await
        .unwrap();
        let answer = serde_json::to_value(&status).unwrap();
        assert_eq!(answer["accounts"][0]["id"], setup.account.0);
        answer["accounts"][0]["connection"]["needs_repair"].clone()
    };
    assert_eq!(needs_repair().await, false);
    let login_required = Reply::status(400, fixture("error_item_login_required.json"));
    setup.sync(vec![login_required], 1).await;
    assert_eq!(needs_repair().await, true);
    setup.sync(vec![page("first_loading.json")], 2).await;
    assert_eq!(needs_repair().await, false);
}

#[test]
fn a_failing_connection_is_due_15_minutes_after_the_poll_failed() {
    let failing = PolledConnection {
        failing: true,
        poll_failed_at: Some(at(10).as_millisecond()),
        ..polled()
    };
    assert!(!due(&failing, at(11)), "a poll made due early waits");
    assert!(!due(&failing, at(24)));
    assert!(due(&failing, at(25)), "15 minutes after the failure");
}

#[test]
fn a_failing_connection_whose_poll_failure_lies_in_the_future_is_due_at_once() {
    let failing = PolledConnection {
        failing: true,
        poll_failed_at: Some(at(10_000).as_millisecond()),
        ..polled()
    };
    assert!(due(&failing, at(100)), "the clock was set back");
}

#[tokio::test]
async fn the_owner_reads_each_connection_s_last_sync_and_the_reason_of_a_failure_with_no_token() {
    let setup = setup();
    let connection = async || {
        let status = accounts_and_sync_status(
            &setup.database,
            Caller::Owner,
            SyncStatusRequest::default(),
            true,
            jiff::Timestamp::now(),
        )
        .await
        .unwrap();
        let answer = serde_json::to_value(&status).unwrap();
        assert!(!answer.to_string().contains(TOKEN), "{answer}");
        assert_eq!(answer["accounts"][0]["id"], setup.account.0);
        answer["accounts"][0]["connection"].clone()
    };
    let before = connection().await;
    assert_eq!(before["id"], setup.connection.0);
    assert_eq!(before["last_ok_at"], serde_json::Value::Null);
    assert_eq!(before["error"], serde_json::Value::Null);
    setup.sync(vec![page("first_loading.json")], 1).await;
    let synced = connection().await;
    assert_eq!(synced["last_ok_at"], serde_json::json!(at(1)));
    assert_eq!(synced["error"], serde_json::Value::Null);
    let login_required = Reply::status(400, fixture("error_item_login_required.json"));
    setup.sync(vec![login_required], 2).await;
    let failed = connection().await;
    assert_eq!(
        failed["last_ok_at"],
        serde_json::json!(at(1)),
        "the last successful sync is kept"
    );
    assert_eq!(
        failed["error"],
        "the bank connection needs the owner to sign in again"
    );
    assert_eq!(failed["needs_repair"], true);
}

/// The `/item/get` answer of the healthy fixture, with `consent_expiration_time` set to `time`.
fn item_get_with_consent(time: Option<&str>) -> Reply {
    let mut body: serde_json::Value =
        serde_json::from_str(&fixture("item_get_healthy.json")).unwrap();
    body["item"]["consent_expiration_time"] = time.map_or(serde_json::Value::Null, Into::into);
    Reply::ok(body.to_string())
}

/// The consent time and warning the status shows for the setup's account, read at `at(minute)`.
async fn consent_in_status(setup: &Setup, minute: i64) -> (serde_json::Value, serde_json::Value) {
    let caller = Caller::Agent(Agent {
        id: KeyId(1),
        name: "reader".to_owned(),
        kind: KeyKind::ReadOnly,
    });
    let status = accounts_and_sync_status(
        &setup.database,
        caller,
        SyncStatusRequest::default(),
        true,
        at(minute),
    )
    .await
    .unwrap();
    let answer = serde_json::to_value(&status).unwrap();
    let connection = &answer["accounts"][0]["connection"];
    (
        connection["consent_expires_at"].clone(),
        connection["consent_warning"].clone(),
    )
}

#[tokio::test]
async fn a_sync_stores_when_the_consent_ends_and_the_next_one_clears_it_when_plaid_reports_none() {
    let setup = setup();
    let (report, fake) = setup
        .poll_once(
            vec![
                page("first_loading.json"),
                item_get_with_consent(Some("2025-12-15T00:00:00Z")),
            ],
            0,
        )
        .await;
    assert!(!report.failed());
    let paths: Vec<_> = fake
        .requests()
        .into_iter()
        .map(|request| request.path)
        .collect();
    assert_eq!(
        paths,
        ["/transactions/sync", "/item/get", "/accounts/get"],
        "one state read and one list read per sync"
    );
    let (ends, warning) = consent_in_status(&setup, 0).await;
    assert_eq!(ends, "2025-12-15T00:00:00Z");
    assert!(warning.is_string(), "{warning}");
    setup
        .poll_once(
            vec![page("history_complete.json"), item_get_with_consent(None)],
            1,
        )
        .await;
    let (ends, warning) = consent_in_status(&setup, 1).await;
    assert_eq!(
        (ends, warning),
        (serde_json::Value::Null, serde_json::Value::Null)
    );
}

#[tokio::test]
async fn a_state_that_cannot_be_read_is_logged_and_leaves_the_sync_result_and_the_stored_time_alone()
 {
    for (state, line) in [
        (
            Reply::status(500, "{\"error_code\":\"INTERNAL_SERVER_ERROR\"}"),
            "a connection's state could not be read",
        ),
        (
            item_get_with_consent(Some("2025-12-16T00:00:00")),
            "a consent time could not be read",
        ),
    ] {
        let setup = setup();
        setup
            .poll_once(
                vec![
                    page("first_loading.json"),
                    item_get_with_consent(Some("2025-12-15T00:00:00Z")),
                ],
                0,
            )
            .await;
        let (captured, _guard) = capture();
        let (report, _) = setup
            .poll_once(vec![page("history_complete.json"), state], 1)
            .await;
        assert!(!report.failed(), "{}", report.summary());
        assert_eq!(consent_in_status(&setup, 1).await.0, "2025-12-15T00:00:00Z");
        let log = captured.text();
        assert!(log.contains(line), "{line} missing in: {log}");
        assert!(!log.contains("2025-12-16"), "the value is logged: {log}");
    }
}

#[tokio::test]
async fn no_state_is_read_for_a_connection_the_provider_no_longer_knows() {
    let setup = setup();
    setup
        .poll_once(
            vec![page("first_loading.json"), item_get_with_consent(None)],
            0,
        )
        .await;
    let (report, fake) = setup
        .poll_once(
            vec![
                Reply::status(400, fixture("error_item_not_found.json")),
                item_get_with_consent(None),
            ],
            1,
        )
        .await;
    assert_eq!(report.outcome, Outcome::Removed);
    assert_eq!(fake.requests().len(), 1, "only the failed fetch was sent");
}

#[tokio::test]
async fn no_state_is_read_for_a_connection_the_owner_removed_while_its_update_was_fetched() {
    let removed_meanwhile: fn(&Outcome) -> bool =
        |outcome| matches!(outcome, Outcome::RemovedMeanwhile);
    let failed: fn(&Outcome) -> bool = |outcome| matches!(outcome, Outcome::Failed { .. });
    for (fetch, expected) in [
        (page("first_loading.json"), removed_meanwhile),
        (Reply::status(500, "{}"), failed),
    ] {
        let setup = setup();
        let fake = serve(vec![fetch, item_get_with_consent(None)]).await;
        let polled = setup
            .database
            .read(|reader| reader.connections_to_poll())
            .await
            .unwrap()
            .unwrap()
            .remove(0);
        assert!(
            setup
                .database
                .remove_connection(setup.connection, at(0))
                .await
                .unwrap()
                .unwrap()
        );
        let report = sync_and_note_consent(&setup.database, &fake.client(), polled, at(1)).await;
        assert!(expected(&report.outcome), "{}", report.summary());
        assert_eq!(fake.requests().len(), 1, "only the fetch was sent");
    }
}

#[tokio::test]
async fn no_state_is_read_for_a_connection_the_provider_no_longer_knows_when_its_removal_cannot_be_saved()
 {
    let setup = setup();
    setup
        .poll_once(
            vec![page("first_loading.json"), item_get_with_consent(None)],
            0,
        )
        .await;
    rusqlite::Connection::open(setup.path())
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER refuse_removal BEFORE UPDATE OF removed_at ON provider_connections
             BEGIN SELECT RAISE(ABORT, 'refused'); END;",
        )
        .unwrap();
    let (report, fake) = setup
        .poll_once(
            vec![
                Reply::status(400, fixture("error_item_not_found.json")),
                item_get_with_consent(None),
            ],
            1,
        )
        .await;
    assert!(report.failed(), "{}", report.summary());
    assert_eq!(fake.requests().len(), 1, "only the failed fetch was sent");
}

#[tokio::test]
async fn a_token_that_cannot_be_read_after_a_sync_is_logged_in_its_own_words() {
    let setup = setup();
    let fake = serve(vec![
        page("first_loading.json"),
        item_get_with_consent(None),
    ])
    .await;
    let polled = setup
        .database
        .read(|reader| reader.connections_to_poll())
        .await
        .unwrap()
        .unwrap()
        .remove(0);
    rusqlite::Connection::open(setup.path())
        .unwrap()
        .execute(
            "UPDATE provider_connections SET access_token = CAST(X'FF' AS TEXT)",
            [],
        )
        .unwrap();
    let (captured, _guard) = capture();
    let report = sync_and_note_consent(&setup.database, &fake.client(), polled, at(1)).await;
    assert!(!report.failed(), "{}", report.summary());
    assert_eq!(fake.requests().len(), 1, "only the fetch was sent");
    let log = captured.text();
    assert!(
        log.contains("a connection's token could not be read"),
        "missing in: {log}"
    );
    assert!(!log.contains("a sync could not be saved"), "in: {log}");
}

#[tokio::test]
async fn a_restore_during_a_sync_never_puts_one_items_consent_end_on_another() {
    let other = tempfile::tempdir().unwrap();
    let other_path = other.path().join(DATABASE_FILE);
    let backups = other.path().join("backups");
    let Opened::Ready(other_database) = open(&other_path).unwrap() else {
        panic!("a new database is never newer");
    };
    add_connection(&other_path, "item-2", "sentinel-other-token");
    let backup = other_database.backup(&backups, at(0)).await.unwrap();

    let Setup {
        _dir,
        path,
        database,
        connection,
        ..
    } = setup();
    let database = Arc::new(database);
    let fake = serve(vec![
        page("first_loading.json"),
        item_get_with_consent(Some("2025-12-15T00:00:00Z")),
    ])
    .await;
    let polled = database
        .read(|reader| reader.connections_to_poll())
        .await
        .unwrap()
        .unwrap()
        .remove(0);
    database
        .restore(&backup, &backups, None, &[connection], at(0))
        .await
        .unwrap();
    let report = sync_and_note_consent(&database, &fake.client(), polled, at(1)).await;
    assert!(report.failed(), "{}", report.summary());
    assert_eq!(fake.requests().len(), 1, "only the fetch was sent");
    assert_eq!(
        item_and_consent(&path, connection),
        ("item-2".to_owned(), None)
    );
}

#[tokio::test]
async fn a_consent_end_that_arrives_after_the_removal_changes_nothing() {
    let setup = setup();
    setup
        .poll_once(
            vec![
                page("first_loading.json"),
                item_get_with_consent(Some("2025-12-15T00:00:00Z")),
            ],
            0,
        )
        .await;
    let stored = item_and_consent(setup.path(), setup.connection);
    assert!(stored.1.is_some());
    setup
        .database
        .remove_connection(setup.connection, at(1))
        .await
        .unwrap()
        .unwrap();
    setup
        .database
        .record_consent_expiry(setup.connection, "item-1".to_owned(), None)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(item_and_consent(setup.path(), setup.connection), stored);
}

/// Each stored connection's identifier for its bank, in the order made.
fn institutions(path: &Path) -> Vec<Option<String>> {
    rusqlite::Connection::open(path)
        .unwrap()
        .prepare("SELECT provider_institution FROM provider_connections ORDER BY id")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

/// Each stored connection's name for its bank, in the order made.
fn bank_names(path: &Path) -> Vec<Option<String>> {
    rusqlite::Connection::open(path)
        .unwrap()
        .prepare("SELECT bank_name FROM provider_connections ORDER BY id")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

/// The `/item/get` answer of the healthy fixture, with `institution_name` set to `name`.
fn item_get_named(name: impl Into<serde_json::Value>) -> Reply {
    let mut body: serde_json::Value =
        serde_json::from_str(&fixture("item_get_healthy.json")).unwrap();
    body["item"]["institution_name"] = name.into();
    Reply::ok(body.to_string())
}

/// The bank that the question before a removal of `connection` names.
async fn asked_bank(database: &Database, connection: ConnectionId) -> Option<String> {
    database
        .read(move |reader| reader.removable_connection(connection))
        .await
        .unwrap()
        .unwrap()
        .unwrap()
        .institution
}

#[tokio::test]
async fn the_removal_question_names_the_bank_as_the_last_sync_read_it() {
    let setup = setup();
    add_account(&setup.path, setup.connection, "account-card-1");
    let raw = rusqlite::Connection::open(setup.path()).unwrap();
    raw.execute_batch(
        "UPDATE accounts SET institution = CASE provider_account WHEN 'account-card-1' THEN 'Zebra Bank' ELSE 'Alpha Bank' END;",
    )
    .unwrap();
    let asked = || asked_bank(&setup.database, setup.connection);
    assert_eq!(asked().await.as_deref(), Some("Zebra Bank"));

    // Kept as received, like every bank text.
    let long = "Long Bank ".repeat(1_000);
    for (minute, sent, expected) in [
        (0, "New Bank".into(), "New Bank"),
        (1, "Newer Bank".into(), "Newer Bank"),
        (2, serde_json::Value::Null, "Newer Bank"),
        (3, "".into(), "Newer Bank"),
        (4, "   ".into(), "Newer Bank"),
        (5, "\u{200b}".into(), "Newer Bank"),
        (6, "\u{3164}".into(), "Newer Bank"),
        (7, "\u{7}...".into(), "Newer Bank"),
        (8, 7.into(), "Newer Bank"),
        (9, serde_json::json!({"en": "Other Bank"}), "Newer Bank"),
        (10, long.as_str().into(), &long),
        (11, "さくら銀行".into(), "さくら銀行"),
        (12, "بنك".into(), "بنك"),
    ] {
        setup
            .poll_once(
                vec![page("first_loading.json"), item_get_named(sent)],
                minute,
            )
            .await;
        assert_eq!(asked().await.as_deref(), Some(expected), "{minute}");
    }
    let accounts: String = raw
        .query_row(
            "SELECT group_concat(institution, ', ' ORDER BY id) FROM accounts",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(accounts, "Alpha Bank, Zebra Bank");
}

/// The stored database of `v0.0.3` holds one bank connection and no name for its bank: the question shows the name of its accounts until a sync reads one.
#[tokio::test]
async fn a_connection_of_v0_0_3_is_named_by_its_accounts_until_the_first_sync_after_the_upgrade() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(DATABASE_FILE);
    let released = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/upgrades/v0.0.3.sqlite3");
    std::fs::copy(released, &path).unwrap();
    let Opened::Ready(database) = open(&path).unwrap() else {
        panic!("a released database is never newer");
    };
    let polled = database
        .read(|reader| reader.connections_to_poll())
        .await
        .unwrap()
        .unwrap()
        .remove(0);
    let connection = polled.id;
    assert_eq!(bank_names(&path), [None]);
    assert_eq!(
        asked_bank(&database, connection).await.as_deref(),
        Some("Placeholder Bank")
    );

    let fake = serve(vec![page("first_loading.json"), item_get_named("New Bank")]).await;
    sync_and_note_consent(&database, &fake.client(), polled, Timestamp::now()).await;
    assert_eq!(
        asked_bank(&database, connection).await.as_deref(),
        Some("New Bank")
    );
}

/// The name only serves the question before a removal, so no form of it stops the rest of the state from being stored.
#[tokio::test]
async fn a_bank_name_in_an_unknown_form_leaves_the_rest_of_the_state_readable() {
    let healthy = fixture("item_get_healthy.json");
    let given = r#""institution_name": "Placeholder Bank""#;
    assert!(healthy.contains(given));
    for form in [
        r#""no_name": true"#,
        r#""institution_name": null"#,
        r#""institution_name": {"en": "Other Bank"}"#,
        r#""institution_name": ["Other Bank"]"#,
        r#""institution_name": 7"#,
        r#""institution_name": "One Bank", "institution_name": "Other Bank""#,
        r#""institution_name": "\ud800""#,
    ] {
        let setup = setup();
        let state = healthy.replace(given, form).replace(
            r#""consent_expiration_time": null"#,
            r#""consent_expiration_time": "2025-12-15T00:00:00Z""#,
        );
        setup
            .poll_once(vec![page("first_loading.json"), Reply::ok(state)], 0)
            .await;
        let consent = consent_in_status(&setup, 0).await.0;
        assert_eq!(consent, "2025-12-15T00:00:00Z", "{form}");
        assert_eq!(
            asked_bank(&setup.database, setup.connection).await,
            None,
            "{form}"
        );
    }
}

#[tokio::test]
async fn a_bank_name_that_cannot_be_saved_is_logged_without_the_name_and_leaves_the_rest_alone() {
    let setup = setup();
    rusqlite::Connection::open(setup.path())
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER refuse_name BEFORE UPDATE OF bank_name ON provider_connections
             BEGIN SELECT RAISE(ABORT, 'refused'); END;",
        )
        .unwrap();
    let (captured, _guard) = capture();
    let mut state: serde_json::Value =
        serde_json::from_str(&fixture("item_get_healthy.json")).unwrap();
    state["item"]["institution_name"] = "Sentinel Bank".into();
    state["item"]["consent_expiration_time"] = "2025-12-15T00:00:00Z".into();
    let (report, _) = setup
        .poll_once(
            vec![page("first_loading.json"), Reply::ok(state.to_string())],
            0,
        )
        .await;
    assert!(!report.failed(), "{}", report.summary());
    assert_eq!(bank_names(setup.path()), [None]);
    assert_eq!(consent_in_status(&setup, 0).await.0, "2025-12-15T00:00:00Z");
    let log = captured.text();
    let line = "the name of a connection's bank could not be recorded";
    assert!(log.contains(line), "{line} missing in: {log}");
    assert!(!log.contains("Sentinel"), "{log}");
}

#[tokio::test]
async fn a_poll_stores_the_bank_of_a_connection_that_has_none_once_and_in_the_journal() {
    let setup = setup();
    let named = [Some("institution-placeholder-1".to_owned())];
    for minute in [0, 400] {
        setup
            .poll_once(
                vec![page("first_loading.json"), item_get_with_consent(None)],
                minute,
            )
            .await;
        assert_eq!(institutions(setup.path()), named);
        let journaled: i64 = rusqlite::Connection::open(setup.path())
            .unwrap()
            .query_row(
                "SELECT count(*) FROM journal_entries JOIN batches ON batches.id = batch_id
                 WHERE provider_connection_id = ?1 AND field = 'provider_institution' AND old_value IS NULL
                     AND new_value = '\"institution-placeholder-1\"' AND actor = 'engine'",
                [setup.connection.0],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(journaled, 1);
    }
    // A second live connection at the same bank, let through before the first was named, stays without the identifier.
    add_connection(setup.path(), "item-2", "sentinel-second-token");
    let mut polled = setup
        .database
        .read(|reader| reader.connections_to_poll())
        .await
        .unwrap()
        .unwrap();
    let fake = serve(vec![
        page("first_loading.json"),
        item_get_with_consent(None),
    ])
    .await;
    sync_and_note_consent(&setup.database, &fake.client(), polled.remove(1), at(800)).await;
    assert_eq!(institutions(setup.path()), [named[0].clone(), None]);
}

#[tokio::test]
async fn a_restore_during_a_sync_leaves_the_state_of_another_bank_alone() {
    for name in [
        "error_item_not_found.json",
        "error_item_login_required.json",
    ] {
        let other = tempfile::tempdir().unwrap();
        let other_path = other.path().join(DATABASE_FILE);
        let backups = other.path().join("backups");
        let Opened::Ready(other_database) = open(&other_path).unwrap() else {
            panic!("a new database is never newer");
        };
        add_connection(&other_path, "item-2", "sentinel-other-token");
        let backup = other_database.backup(&backups, at(0)).await.unwrap();
        let Setup {
            _dir,
            path,
            database,
            connection: id,
            ..
        } = setup();
        let database = Arc::new(database);
        let polled = database
            .read(|reader| reader.connections_to_poll())
            .await
            .unwrap()
            .unwrap()
            .remove(0);
        database
            .restore(&backup, &backups, None, &[id], at(0))
            .await
            .unwrap();
        let fake = serve(vec![Reply::status(400, fixture(name))]).await;
        let report = sync(&database, &fake.client(), polled, at(1)).await;
        assert!(report.failed(), "{name}: {}", report.summary());
        let stored = connection(&path, id);
        assert_eq!(stored.removed_at, None, "{name}");
        assert_eq!(stored.last_error, None, "{name}");
        assert_eq!(repair_times(&path, id), (None, None));
    }
}

#[tokio::test]
async fn an_empty_bank_identifier_in_the_state_of_a_connection_is_none() {
    let setup = setup();
    let mut state: serde_json::Value =
        serde_json::from_str(&fixture("item_get_healthy.json")).unwrap();
    state["item"]["institution_id"] = "".into();
    setup
        .poll_once(
            vec![page("first_loading.json"), Reply::ok(state.to_string())],
            0,
        )
        .await;
    assert_eq!(institutions(setup.path()), [None]);
}

#[tokio::test]
async fn a_poll_names_the_bank_of_a_connection_when_the_other_environment_has_one_there() {
    let setup = setup();
    rusqlite::Connection::open(setup.path())
        .unwrap()
        .execute_batch(
            "INSERT INTO batches (id, created_at, actor, operation) VALUES (900, 1, 'owner', 'connect_bank');
             INSERT INTO provider_connections (environment, provider_item, access_token, created_batch_id, provider_institution)
                 VALUES ('production', 'item-production', 'token-production', 900, 'institution-placeholder-1');",
        )
        .unwrap();
    setup
        .poll_once(
            vec![page("first_loading.json"), item_get_with_consent(None)],
            0,
        )
        .await;
    let named = Some("institution-placeholder-1".to_owned());
    assert_eq!(institutions(setup.path()), [named.clone(), named]);
}

#[tokio::test]
async fn a_restore_or_a_removal_while_the_state_is_read_stores_no_bank() {
    for restored in [false, true] {
        let other = tempfile::tempdir().unwrap();
        let other_path = other.path().join(DATABASE_FILE);
        let backups = other.path().join("backups");
        let Opened::Ready(other_database) = open(&other_path).unwrap() else {
            panic!("a new database is never newer");
        };
        add_connection(&other_path, "item-2", "sentinel-other-token");
        let backup = other_database.backup(&backups, at(0)).await.unwrap();

        let Setup {
            _dir,
            path,
            database,
            connection,
            ..
        } = setup();
        let database = Arc::new(database);
        let fake = serve(vec![
            page("first_loading.json"),
            item_get_with_consent(None).after(std::time::Duration::from_secs(2)),
        ])
        .await;
        let polled = database
            .read(|reader| reader.connections_to_poll())
            .await
            .unwrap()
            .unwrap()
            .remove(0);
        let client = fake.client();
        let changed = async {
            while fake.received() < 2 {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
            if restored {
                database
                    .restore(&backup, &backups, None, &[connection], at(0))
                    .await
                    .unwrap();
            } else {
                let removed = database.remove_connection(connection, at(0)).await;
                assert!(removed.unwrap().unwrap());
            }
        };
        let (report, ()) = tokio::join!(
            sync_and_note_consent(&database, &client, polled, at(1)),
            changed
        );
        assert!(!report.failed(), "{}", report.summary());
        assert_eq!(institutions(&path), [None], "restored: {restored}");
        assert_eq!(bank_names(&path), [None], "restored: {restored}");
    }
}

/// A restore brings back a connection the owner removed after the backup, but Plaid no longer knows it: the next sync marks it removed again. Its posted purchases stay counted once, and its pending purchase ends (ADR-0013 decision 13).
#[tokio::test]
async fn a_connection_a_restore_brought_back_is_removed_again_when_the_provider_no_longer_knows_it()
{
    let setup = setup();
    setup.sync(vec![page("first_loading.json")], 0).await;
    setup.sync(vec![page("history_complete.json")], 1).await;
    let Setup {
        _dir: dir,
        path,
        database,
        connection: id,
        account,
    } = setup;
    let database = Arc::new(database);
    let backups = dir.path().join("backups");
    let backup = database.backup(&backups, at(2)).await.unwrap();
    assert!(
        database
            .remove_connection(id, at(3))
            .await
            .unwrap()
            .unwrap()
    );
    database
        .restore(&backup, &backups, None, &[], at(4))
        .await
        .unwrap();
    assert_eq!(connection(&path, id).removed_at, None, "brought back");
    assert!(!account_closed(&path, account));
    let ended = || -> Vec<(String, bool)> {
        links(&path)
            .into_iter()
            .map(|link| (link.identifier, link.removed))
            .collect()
    };
    let link = |identifier: &str, removed| (identifier.to_owned(), removed);
    assert_eq!(
        ended(),
        [
            link("transaction-1", false),
            link("transaction-2", false),
            link("transaction-3", false)
        ]
    );

    let fake = serve(vec![Reply::status(
        400,
        fixture("error_item_not_found.json"),
    )])
    .await;
    let polled = database
        .read(|reader| reader.connections_to_poll())
        .await
        .unwrap()
        .unwrap()
        .remove(0);
    let report = sync(&database, &fake.client(), polled, at(5)).await;
    assert_eq!(report.outcome, Outcome::Removed);
    assert_eq!(
        connection(&path, id).removed_at,
        Some(at(5).as_millisecond())
    );
    assert!(account_closed(&path, account));
    let stored: Vec<_> = transactions(&path)
        .into_iter()
        .map(|row| (row.amount, row.state, row.counted))
        .collect();
    assert_eq!(
        stored,
        [
            (7210, "posted".to_owned(), true),
            (-150_000, "posted".to_owned(), true),
            (2834, "pending".to_owned(), false)
        ]
    );
    assert_eq!(
        ended(),
        [
            link("transaction-1", false),
            link("transaction-2", false),
            link("transaction-3", true)
        ],
        "only the pending purchase ends"
    );
}

/// The `/item/get` answer of the healthy fixture, with `status` as given, or without one.
fn item_get_with_status(status: Option<serde_json::Value>) -> Reply {
    let mut body: serde_json::Value =
        serde_json::from_str(&fixture("item_get_healthy.json")).unwrap();
    match status {
        Some(status) => body["status"] = status,
        None => drop(body.as_object_mut().unwrap().remove("status")),
    }
    Reply::ok(body.to_string())
}

/// The `/item/get` answer when Plaid last reached the bank at `time`.
fn item_get_reached(time: impl Into<serde_json::Value>) -> Reply {
    item_get_with_status(Some(
        serde_json::json!({"transactions": {"last_successful_update": time.into(), "last_failed_update": null}}),
    ))
}

/// When Plaid last reached the bank of the setup's account, as the status shows it.
async fn reached_in_status(setup: &Setup) -> serde_json::Value {
    let caller = Caller::Agent(Agent {
        id: KeyId(1),
        name: "reader".to_owned(),
        kind: KeyKind::ReadOnly,
    });
    let status = accounts_and_sync_status(
        &setup.database,
        caller,
        SyncStatusRequest::default(),
        true,
        at(1),
    )
    .await
    .unwrap();
    let answer = serde_json::to_value(&status).unwrap();
    answer["accounts"][0]["connection"]["provider_reached_at"].clone()
}

#[tokio::test]
async fn a_sync_stores_when_plaid_last_reached_the_bank_from_the_one_state_read_it_makes() {
    let setup = setup();
    assert_eq!(reached_in_status(&setup).await, serde_json::Value::Null);
    for (minute, time) in [(0, "2025-12-06T01:00:00Z"), (1, "2025-12-06T05:00:00Z")] {
        let (report, fake) = setup
            .poll_once(
                vec![page("first_loading.json"), item_get_reached(time)],
                minute,
            )
            .await;
        assert!(!report.failed(), "{}", report.summary());
        let paths: Vec<_> = fake
            .requests()
            .into_iter()
            .map(|request| request.path)
            .collect();
        assert_eq!(paths, ["/transactions/sync", "/item/get", "/accounts/get"]);
        assert_eq!(reached_in_status(&setup).await, time);
    }
}

#[tokio::test]
async fn without_a_readable_time_the_stored_one_stays_and_the_sync_succeeds() {
    let stored = "2025-12-06T01:00:00Z";
    let unreadable = "the time Plaid last reached a bank could not be read";
    for (state, line) in [
        (item_get_reached(serde_json::Value::Null), None),
        (item_get_with_status(Some(serde_json::json!({}))), None),
        (item_get_with_status(Some(serde_json::Value::Null)), None),
        (item_get_with_status(None), None),
        (item_get_reached("2025-12-07T01:00:00"), Some(unreadable)),
        (
            Reply::status(500, "{\"error_code\":\"INTERNAL_SERVER_ERROR\"}"),
            Some("a connection's state could not be read"),
        ),
    ] {
        let setup = setup();
        setup
            .poll_once(
                vec![page("first_loading.json"), item_get_reached(stored)],
                0,
            )
            .await;
        let (captured, _guard) = capture();
        let (report, _) = setup
            .poll_once(vec![page("history_complete.json"), state], 1)
            .await;
        assert!(!report.failed(), "{}", report.summary());
        assert_eq!(reached_in_status(&setup).await, stored);
        let log = captured.text();
        match line {
            Some(line) => assert!(log.contains(line), "{line} missing in: {log}"),
            None => assert!(!log.contains(unreadable), "{log}"),
        }
        assert!(!log.contains("2025-12-07"), "the value is logged: {log}");
    }
}

#[tokio::test]
async fn a_consent_end_and_a_reached_time_are_stored_even_when_the_other_cannot_be_read() {
    let consent = "2025-12-15T00:00:00Z";
    let reached = "2025-12-06T01:00:00Z";
    for (sent_consent, sent_reached, expected) in [
        (
            consent,
            "not a time",
            (consent.into(), serde_json::Value::Null),
        ),
        (
            "not a time",
            reached,
            (serde_json::Value::Null, reached.into()),
        ),
    ] {
        let setup = setup();
        let mut body: serde_json::Value =
            serde_json::from_str(&fixture("item_get_healthy.json")).unwrap();
        body["item"]["consent_expiration_time"] = sent_consent.into();
        body["status"]["transactions"]["last_successful_update"] = sent_reached.into();
        setup
            .poll_once(
                vec![page("first_loading.json"), Reply::ok(body.to_string())],
                0,
            )
            .await;
        assert_eq!(
            (
                consent_in_status(&setup, 0).await.0,
                reached_in_status(&setup).await
            ),
            expected
        );
    }
}

#[tokio::test]
async fn a_reached_time_is_stored_only_on_the_live_connection_it_was_read_for() {
    let setup = setup();
    let record = async |item: &str, minute| {
        setup
            .database
            .record_provider_reached(setup.connection, item.to_owned(), at(minute))
            .await
            .unwrap()
            .unwrap();
        reached_in_status(&setup).await
    };
    let first = serde_json::json!(at(1));
    assert_eq!(record("item-1", 1).await, first);
    assert_eq!(record("item-2", 2).await, first, "another item");
    setup
        .database
        .remove_connection(setup.connection, at(1))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(record("item-1", 3).await, first, "a removed connection");
}

#[tokio::test]
async fn a_reached_time_that_cannot_be_saved_is_logged_and_leaves_the_sync_and_the_consent_end_alone()
 {
    let setup = setup();
    rusqlite::Connection::open(setup.path())
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER refuse_time BEFORE UPDATE OF provider_reached_at ON provider_connections
             BEGIN SELECT RAISE(ABORT, 'refused'); END;",
        )
        .unwrap();
    let (captured, _guard) = capture();
    let (report, _) = setup
        .poll_once(
            vec![
                page("first_loading.json"),
                item_get_with_consent(Some("2025-12-15T00:00:00Z")),
            ],
            0,
        )
        .await;
    assert!(!report.failed(), "{}", report.summary());
    assert_eq!(reached_in_status(&setup).await, serde_json::Value::Null);
    assert_eq!(consent_in_status(&setup, 0).await.0, "2025-12-15T00:00:00Z");
    let log = captured.text();
    let line = "the time Plaid last reached a bank could not be recorded";
    assert!(log.contains(line), "{line} missing in: {log}");
}

/// The warning for an account that the bank's lists have left out for more than 24 hours.
const NOT_LISTED: &str = "The bank has not listed this account for more than 24 hours, so its new purchases and refunds can be missing and the totals can be too low or too high. Say so when you give them. The account may be unticked, closed or replaced at the bank.";

/// Minutes in 24 hours.
const DAY: i64 = 24 * 60;

impl Setup {
    /// Polls once at `minute`: the bank sends `added` for the setup's account, its state is healthy and as new, and the read of its account list gets `list`. Returns the stand-in.
    async fn list_poll(&self, added: &[(&str, &str)], list: Reply, minute: i64) -> Fake {
        let next = format!("cursor-{minute}");
        let replies = vec![
            Reply::ok(page_of(added, &[], &[], &next, false)),
            item_get_reached(at(minute).to_string()),
        ];
        let fake = serve_polls(list, replies).await;
        let reports = poll(&self.database, &fake.client(), at(minute))
            .await
            .unwrap();
        assert_eq!(reports.len(), 1, "at minute {minute}");
        assert!(!reports[0].failed(), "{}", reports[0].summary());
        fake
    }

    /// The overview's `not_updating` and the accounts of sync status, read at `minute`.
    async fn warnings(&self, keys_stored: bool, minute: i64) -> [serde_json::Value; 2] {
        let reader = || {
            Caller::Agent(Agent {
                id: KeyId(1),
                name: "reader".to_owned(),
                kind: KeyKind::ReadOnly,
            })
        };
        let request = OverviewRequest {
            from: "2026-12-01".parse().unwrap(),
            to: "2026-12-31".parse().unwrap(),
            cursor: None,
        };
        let read = overview(&self.database, reader(), request, keys_stored, at(minute))
            .await
            .unwrap();
        let status = accounts_and_sync_status(
            &self.database,
            reader(),
            SyncStatusRequest::default(),
            keys_stored,
            at(minute),
        )
        .await
        .unwrap();
        let read = serde_json::to_value(&read).unwrap();
        let status = serde_json::to_value(&status).unwrap();
        [read["not_updating"].clone(), status["accounts"].clone()]
    }

    /// The accounts the list warning names at `minute`, after a check that the overview and sync status name the same ones.
    async fn unlisted(&self, keys_stored: bool, minute: i64) -> Vec<i64> {
        let [overview, accounts] = self.warnings(keys_stored, minute).await;
        let overview: Vec<_> = overview
            .as_array()
            .unwrap()
            .iter()
            .filter(|notice| notice["warning"] == NOT_LISTED)
            .map(|notice| notice["account"].as_i64().unwrap())
            .collect();
        let status: Vec<_> = accounts
            .as_array()
            .unwrap()
            .iter()
            .filter(|account| !account["not_listed_warning"].is_null())
            .map(|account| {
                assert_eq!(account["not_listed_warning"], NOT_LISTED);
                account["id"].as_i64().unwrap()
            })
            .collect();
        assert_eq!(overview, status, "at minute {minute}");
        overview
    }

    async fn close(&self, account: AccountId, minute: i64) -> Result<bool, OpError> {
        let request = CloseAccountRequest { id: account };
        close_account(&self.database, Caller::Owner, request, true, at(minute))
            .await
            .map(|answer| answer.closed)
    }
}

#[tokio::test]
async fn the_account_list_is_read_once_per_poll() {
    let setup = setup();
    let mut written = Vec::new();
    for minute in [0, 4 * 60] {
        let fake = setup
            .list_poll(&[], list_of("item-1", &["account-checking-1"]), minute)
            .await;
        let asked: Vec<_> = fake
            .requests()
            .into_iter()
            .map(|request| (request.path, request.body["access_token"].clone()))
            .collect();
        assert_eq!(
            asked,
            ["/transactions/sync", "/item/get", "/accounts/get"]
                .map(|path| (path.to_owned(), TOKEN.into()))
        );
        assert_eq!(
            list_times(setup.path(), setup.account),
            (None, Some(at(minute).as_millisecond()))
        );
        written.push(entries(setup.path()).len());
    }
    assert_eq!(written[0], written[1], "the time writes no journal entry");
    let fake = serve(vec![]).await;
    let reports = poll(&setup.database, &fake.client(), at(5 * 60))
        .await
        .unwrap();
    assert_eq!((reports.len(), fake.requests().len()), (0, 0));
}

#[tokio::test]
async fn an_account_the_lists_leave_out_for_24_hours_is_warned_about_and_stays_counted() {
    let setup = setup();
    let card = add_account(setup.path(), setup.connection, "account-card-1");
    let both = list_of("item-1", &["account-checking-1", "account-card-1"]);
    setup.list_poll(&[("t-1", "5.00")], both, 0).await;
    let synced = DAY + 8 * 60;
    for minute in [4 * 60, synced] {
        assert_eq!(setup.unlisted(true, minute).await, [0_i64; 0]);
        setup
            .list_poll(&[], list_of("item-1", &["account-card-1"]), minute)
            .await;
    }
    assert_eq!(setup.unlisted(true, synced).await, [setup.account.0]);
    let [notices, accounts] = setup.warnings(true, synced).await;
    assert_eq!(
        notices,
        serde_json::json!([{
            "connection": setup.connection.0,
            "account": setup.account.0,
            "last_ok_at": at(synced).to_string(),
            "warning": NOT_LISTED,
        }])
    );
    assert_eq!(accounts[0]["closed"], false);
    assert_eq!(
        accounts[0]["connection"]["not_updating_warning"],
        serde_json::Value::Null
    );
    assert_eq!(accounts[1]["id"], card.0);
    assert_eq!(accounts[1]["not_listed_warning"], serde_json::Value::Null);
    assert_eq!(setup.counted(), [500]);
}

#[tokio::test]
async fn an_unlisted_account_of_a_bank_that_still_loads_is_named_beside_the_load() {
    let setup = setup();
    let (report, _) = setup.sync(vec![page("first_loading.json")], DAY).await;
    assert!(!report.failed());
    for (answered, named) in [(DAY, &[][..]), (DAY + 1, &[setup.account.0])] {
        let (path, connection) = (setup.path(), setup.connection);
        set_left_out(path, connection, setup.account, at(0), at(answered));
        assert_eq!(setup.unlisted(true, DAY + 1).await, named);
    }
}

/// What a poll of [`LIST_CASES`] gets from the bank.
#[derive(Clone, Copy, Debug)]
enum Gets {
    /// A list that names the setup's account.
    Named,
    /// A list that leaves it out.
    LeftOut,
    /// Plaid's answer for a list with no account in it.
    NoAccounts,
    /// A list that cannot be read, beside a sync that works.
    NoList,
    /// A list that leaves it out and cannot be stored.
    NotStored,
    /// An error for every request.
    Outage,
    /// A sync that works, and a state that asks for a repair.
    Repair,
}

impl Gets {
    /// The replies of a poll at `minute`: to the read of the account list, then to the sync and to the read of the state.
    fn replies(self, minute: i64) -> (Reply, Vec<Reply>) {
        let fails = || Reply::status(500, "{\"error_code\":\"INTERNAL_SERVER_ERROR\"}");
        let list = match self {
            Self::Named => list_of("item-1", &["account-checking-1"]),
            Self::LeftOut | Self::NotStored => list_of("item-1", &[]),
            Self::NoAccounts => Reply::status(400, "{\"error_code\":\"NO_ACCOUNTS\"}"),
            Self::NoList | Self::Outage => fails(),
            Self::Repair => login_required(),
        };
        let sent = Reply::ok(page_of(&[], &[], &[], &format!("cursor-{minute}"), false));
        let others = match self {
            Self::Outage => vec![fails(), fails()],
            Self::Repair => vec![sent, state_needs_repair()],
            _ => vec![sent, item_get_reached(at(minute).to_string())],
        };
        (list, others)
    }
}

/// One poll: its minute, what it gets, and whether the account is unlisted before and after the answer to the list is stored.
type ListPoll = (i64, Gets, [bool; 2]);

/// Only two lists of the bank more than 24 hours apart, with none between them that names the account, say that it is unlisted.
const LIST_CASES: &[(&str, &[ListPoll])] = &[
    (
        "the engine runs",
        &[
            (0, Gets::Named, [false, false]),
            (4 * 60, Gets::LeftOut, [false, false]),
            (DAY + 4 * 60, Gets::LeftOut, [false, false]),
            (DAY + 8 * 60, Gets::LeftOut, [false, true]),
            (DAY + 12 * 60, Gets::LeftOut, [true, true]),
            (DAY + 16 * 60, Gets::Named, [true, false]),
            (3 * DAY, Gets::LeftOut, [false, false]),
        ],
    ),
    (
        "the engine stands still",
        &[
            (0, Gets::Named, [false, false]),
            (3 * DAY, Gets::Named, [false, false]),
            (6 * DAY, Gets::LeftOut, [false, false]),
            (9 * DAY, Gets::LeftOut, [false, true]),
        ],
    ),
    (
        "every request fails",
        &[
            (0, Gets::Named, [false, false]),
            (4 * 60, Gets::Outage, [false, false]),
            (DAY + 60, Gets::Outage, [false, false]),
            (2 * DAY, Gets::Outage, [false, false]),
            (2 * DAY + 60, Gets::LeftOut, [false, false]),
            (3 * DAY, Gets::Outage, [false, false]),
            (4 * DAY, Gets::Outage, [false, false]),
            (4 * DAY + 60, Gets::Named, [false, false]),
        ],
    ),
    (
        "the state asks for a repair",
        &[
            (0, Gets::Named, [false, false]),
            (4 * 60, Gets::LeftOut, [false, false]),
            (DAY, Gets::Repair, [false, false]),
            (3 * DAY, Gets::Repair, [false, false]),
            (3 * DAY + 4 * 60, Gets::LeftOut, [false, true]),
            (3 * DAY + 8 * 60, Gets::Repair, [false, false]),
        ],
    ),
    (
        "only the list cannot be read",
        &[
            (0, Gets::Named, [false, false]),
            (4 * 60, Gets::LeftOut, [false, false]),
            (DAY, Gets::NoList, [false, false]),
            (2 * DAY, Gets::NoList, [false, false]),
            (2 * DAY + 4 * 60, Gets::LeftOut, [false, true]),
            (2 * DAY + 8 * 60, Gets::NoList, [true, true]),
        ],
    ),
    (
        "the list cannot be stored",
        &[
            (0, Gets::Named, [false, false]),
            (4 * 60, Gets::LeftOut, [false, false]),
            (2 * DAY, Gets::NotStored, [false, false]),
            (2 * DAY + 4 * 60, Gets::Named, [false, false]),
        ],
    ),
    (
        "one answer without accounts after a stop",
        &[
            (0, Gets::Named, [false, false]),
            (5 * DAY, Gets::NoAccounts, [false, false]),
            (5 * DAY + 4 * 60, Gets::Named, [false, false]),
            (7 * DAY, Gets::NoAccounts, [false, false]),
        ],
    ),
    (
        "two answers without accounts",
        &[
            (0, Gets::Named, [false, false]),
            (5 * DAY, Gets::NoAccounts, [false, false]),
            (6 * DAY + 60, Gets::NoAccounts, [false, true]),
            (6 * DAY + 5 * 60, Gets::Named, [true, false]),
        ],
    ),
    (
        "the clock is set back",
        &[
            (3 * DAY, Gets::LeftOut, [false, false]),
            (0, Gets::LeftOut, [false, false]),
            (DAY, Gets::LeftOut, [false, false]),
            (DAY + 4 * 60, Gets::LeftOut, [false, true]),
        ],
    ),
    (
        "the clock is set back after the account is unlisted",
        &[
            (0, Gets::LeftOut, [false, false]),
            (DAY + 60, Gets::LeftOut, [false, true]),
            (5 * 60, Gets::LeftOut, [true, true]),
            (9 * 60, Gets::LeftOut, [true, true]),
            (13 * 60, Gets::Named, [true, false]),
            (17 * 60, Gets::LeftOut, [false, false]),
        ],
    ),
    (
        "the clock was ahead when a list named the account",
        &[
            (10 * DAY, Gets::Named, [false, false]),
            (0, Gets::LeftOut, [false, false]),
            (DAY, Gets::LeftOut, [false, false]),
            (DAY + 4 * 60, Gets::LeftOut, [false, true]),
        ],
    ),
];

impl Setup {
    /// Whether the setup's account is unlisted at `minute`, after a check that the notices and the close agree. A close that is accepted is undone.
    async fn is_unlisted(&self, minute: i64) -> bool {
        let named = self.unlisted(true, minute).await == [self.account.0];
        let closed = match self.close(self.account, minute).await {
            Ok(closed) => closed,
            Err(OpError::AccountConnected) => false,
            Err(error) => panic!("{error}"),
        };
        assert_eq!(named, closed, "at minute {minute}");
        if closed {
            let undo = OwnerUndoRequest {
                batch: BatchId(entries(self.path()).last().unwrap().batch),
            };
            owner_undo(&self.database, Caller::Owner, undo, at(minute))
                .await
                .unwrap();
        }
        named
    }
}

#[tokio::test]
async fn only_two_lists_a_day_apart_make_an_account_unlisted() {
    for (case, polls) in LIST_CASES {
        let setup = setup();
        for &(minute, gets, expected) in *polls {
            let raw = rusqlite::Connection::open(setup.path()).unwrap();
            if matches!(gets, Gets::NotStored) {
                raw.execute_batch(
                    "CREATE TRIGGER refuse BEFORE UPDATE OF list_answered_at ON provider_connections
                     BEGIN SELECT RAISE(ABORT, 'refused'); END;",
                )
                .unwrap();
            }
            let times = list_times(setup.path(), setup.account);
            let gate = Arc::new(tokio::sync::Notify::new());
            let (list, others) = gets.replies(minute);
            let fake = serve_polls(list.once(&gate), others).await;
            let client = fake.client();
            let look = async {
                while fake.received() < 3 {
                    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
                }
                let before = setup.is_unlisted(minute).await;
                gate.notify_one();
                before
            };
            let polled = async { tokio::join!(poll(&setup.database, &client, at(minute)), look) };
            let (reports, before) =
                tokio::time::timeout(std::time::Duration::from_secs(20), polled)
                    .await
                    .unwrap_or_else(|_| panic!("{case}, minute {minute}, {gets:?}: no answer"));
            assert_eq!(reports.unwrap().len(), 1, "{case}, minute {minute}");
            let after = setup.is_unlisted(minute).await;
            assert_eq!(
                [before, after],
                expected,
                "{case}, minute {minute}, {gets:?}"
            );
            if !matches!(gets, Gets::Named | Gets::LeftOut | Gets::NoAccounts) {
                let kept = list_times(setup.path(), setup.account);
                assert_eq!(kept, times, "{case}, minute {minute}, {gets:?}");
            }
            raw.execute_batch("DROP TRIGGER IF EXISTS refuse").unwrap();
        }
    }
}

#[tokio::test]
async fn a_failed_list_read_changes_no_account_and_gives_no_warning() {
    for list in [
        Reply::status(500, "{\"error_code\":\"INTERNAL_SERVER_ERROR\"}"),
        Reply::status(400, fixture("error_item_login_required.json")),
        Reply::status(400, fixture("error_item_not_found.json")),
        Reply::ok("{\"accounts\": 7}"),
        list_of("item-of-another-connection", &["account-checking-1"]),
    ] {
        let setup = setup();
        setup
            .list_poll(
                &[("t-1", "5.00")],
                list_of("item-1", &["account-checking-1"]),
                0,
            )
            .await;
        let before = entries(setup.path()).len();
        let (captured, _guard) = capture();
        setup.list_poll(&[], list, DAY - 60).await;
        assert_eq!(entries(setup.path()).len(), before);
        assert_eq!(
            list_times(setup.path(), setup.account),
            (None, Some(at(0).as_millisecond()))
        );
        let stored = connection(setup.path(), setup.connection);
        assert_eq!(stored.last_error, None);
        assert_eq!(repair_times(setup.path(), setup.connection), (None, None));
        assert_eq!(setup.unlisted(true, DAY + 1).await, [0_i64; 0]);
        assert!(!account_closed(setup.path(), setup.account));
        assert_eq!(setup.counted(), [500]);
        let log = captured.text();
        for hidden in [TOKEN, "account-checking-1", "item-1"] {
            assert!(!log.contains(hidden), "{hidden} is logged: {log}");
        }
    }
}

#[tokio::test]
async fn the_list_is_read_also_when_the_state_cannot_be_read() {
    let setup = setup();
    setup
        .poll_once(
            vec![page("history_complete.json"), Reply::status(500, "{}")],
            1,
        )
        .await;
    assert_eq!(
        list_times(setup.path(), setup.account),
        (None, Some(at(1).as_millisecond()))
    );
}

#[tokio::test]
async fn a_closed_account_and_a_removed_connection_are_never_warned_about() {
    let setup = setup();
    let card = add_account(setup.path(), setup.connection, "account-card-1");
    for account in [setup.account, card] {
        set_left_out(setup.path(), setup.connection, account, at(0), at(0));
    }
    setup.list_poll(&[], list_of("item-1", &[]), 2 * DAY).await;
    assert_eq!(
        setup.unlisted(true, 2 * DAY).await,
        [setup.account.0, card.0]
    );
    assert!(setup.close(card, 2 * DAY).await.unwrap());
    assert_eq!(setup.unlisted(true, 2 * DAY).await, [setup.account.0]);
    setup
        .database
        .remove_connection(setup.connection, at(2 * DAY))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(setup.unlisted(true, 2 * DAY).await, [0_i64; 0]);
}

/// While the connection has a warning of its own, which says already that the bank is not read, no account of it is called unticked, closed or replaced.
#[tokio::test]
async fn no_account_is_warned_about_or_closed_while_its_connection_has_a_warning() {
    let setup = setup();
    for minute in [0, DAY + 60] {
        setup.list_poll(&[], list_of("item-1", &[]), minute).await;
    }
    assert_eq!(setup.unlisted(true, DAY + 60).await, [setup.account.0]);
    assert_eq!(
        setup.unlisted(true, 3 * DAY).await,
        [0_i64; 0],
        "a stopped engine"
    );
    assert!(matches!(
        setup.close(setup.account, 3 * DAY).await,
        Err(OpError::AccountConnected)
    ));

    setup.list_poll(&[], list_of("item-1", &[]), 3 * DAY).await;
    assert_eq!(setup.unlisted(true, 3 * DAY).await, [setup.account.0]);
    assert_eq!(
        setup.unlisted(false, 3 * DAY).await,
        [0_i64; 0],
        "no Plaid keys"
    );
    let request = CloseAccountRequest { id: setup.account };
    assert!(matches!(
        close_account(&setup.database, Caller::Owner, request, false, at(3 * DAY)).await,
        Err(OpError::AccountConnected)
    ));
    assert!(!account_closed(setup.path(), setup.account));
    setup
        .database
        .record_repair_needed(setup.connection, SIGN_IN_AGAIN.to_owned(), at(3 * DAY))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(setup.unlisted(true, 3 * DAY).await, [0_i64; 0], "a repair");
    assert!(matches!(
        setup.close(setup.account, 3 * DAY).await,
        Err(OpError::AccountConnected)
    ));
    assert!(!account_closed(setup.path(), setup.account));
}

#[tokio::test]
async fn an_unlisted_account_can_be_closed_and_a_listed_one_cannot() {
    let setup = setup();
    let card = add_account(setup.path(), setup.connection, "account-card-1");
    let both = list_of("item-1", &["account-checking-1", "account-card-1"]);
    setup.list_poll(&[("t-1", "5.00")], both, 0).await;
    let only_card = || list_of("item-1", &["account-card-1"]);
    setup.list_poll(&[], only_card(), 4 * 60).await;
    assert!(matches!(
        setup.close(setup.account, 4 * 60).await,
        Err(OpError::AccountConnected)
    ));

    let now = DAY + 8 * 60;
    setup.list_poll(&[], only_card(), now).await;
    assert!(matches!(
        setup.close(card, now).await,
        Err(OpError::AccountConnected)
    ));
    assert!(setup.close(setup.account, now).await.unwrap());
    assert!(account_closed(setup.path(), setup.account));
    assert!(!account_closed(setup.path(), card));
    assert_eq!(setup.counted(), [500], "its purchases stay counted");
    let last = batches(setup.path()).len();
    assert!(
        !setup.close(setup.account, now).await.unwrap(),
        "a second close changes nothing"
    );
    assert_eq!(batches(setup.path()).len(), last);

    let undo = OwnerUndoRequest {
        batch: BatchId(entries(setup.path()).last().unwrap().batch),
    };
    owner_undo(&setup.database, Caller::Owner, undo, at(now))
        .await
        .unwrap();
    assert!(!account_closed(setup.path(), setup.account));
    assert_eq!(setup.unlisted(true, now).await, [setup.account.0]);
}

/// The removal of a connection writes no entry for an account that is closed already, so the undo of that close must see the removal itself: an account of a removed connection gets no purchases and is offered to a new one only while it is closed.
#[tokio::test]
async fn the_close_of_an_unlisted_account_is_not_undone_after_its_bank_was_removed() {
    let setup = setup();
    set_left_out(setup.path(), setup.connection, setup.account, at(0), at(0));
    setup
        .list_poll(&[("t-1", "5.00")], list_of("item-1", &[]), 2 * DAY)
        .await;
    assert!(setup.close(setup.account, 2 * DAY).await.unwrap());
    let undo = OwnerUndoRequest {
        batch: BatchId(entries(setup.path()).last().unwrap().batch),
    };
    setup
        .database
        .remove_connection(setup.connection, at(2 * DAY))
        .await
        .unwrap()
        .unwrap();
    let batch = undo.batch;
    let written = entries(setup.path()).len();
    let refused = owner_undo(&setup.database, Caller::Owner, undo, at(2 * DAY))
        .await
        .unwrap_err();
    assert_eq!(refused.code(), "batch_not_undoable");
    assert_eq!(
        refused.to_string(),
        format!(
            "batch {} cannot be undone: it closed an account that gets no purchases now, because its bank was removed or a correction moved the bank's account away from it; its posted purchases stay counted while it is closed, and in this version totals can be wrong after the same bank is connected again",
            batch.0
        )
    );
    assert_eq!(entries(setup.path()).len(), written);
    assert!(account_closed(setup.path(), setup.account));
    assert_eq!(setup.counted(), [500], "the refused undo loses no purchase");
}

/// A closed account that the bank lists again takes purchases again, so it is open (ADR-0013 decision 8).
#[tokio::test]
async fn a_closed_account_that_a_later_list_names_is_opened_again_through_the_journal() {
    let setup = setup();
    let listed = || list_of("item-1", &["account-checking-1"]);
    set_left_out(setup.path(), setup.connection, setup.account, at(0), at(0));
    setup
        .list_poll(&[("t-1", "5.00")], list_of("item-1", &[]), 2 * DAY)
        .await;
    assert!(setup.close(setup.account, 2 * DAY).await.unwrap());
    let closed = entries(setup.path()).len();
    setup
        .list_poll(&[], list_of("item-1", &[]), 2 * DAY + 4 * 60)
        .await;
    assert!(account_closed(setup.path(), setup.account));
    assert_eq!(entries(setup.path()).len(), closed);

    let again = 2 * DAY + 8 * 60;
    setup.list_poll(&[], listed(), again).await;
    assert!(!account_closed(setup.path(), setup.account));
    assert_eq!(setup.unlisted(true, again).await, [0_i64; 0]);
    let written = entries(setup.path());
    assert_eq!(written.len(), closed + 1);
    let entry = written.last().unwrap();
    assert_eq!(entry.record, ("account_id", setup.account.0));
    assert_eq!(
        (
            entry.field.as_deref(),
            entry.old.as_deref(),
            entry.new.as_deref()
        ),
        (Some("closed"), Some("true"), Some("false"))
    );
    let batch = batches(setup.path()).pop().unwrap();
    assert_eq!(
        (batch.actor.as_str(), batch.operation.as_str()),
        ("engine", "provider_sync")
    );

    setup.list_poll(&[], listed(), again + 4 * 60).await;
    assert_eq!(
        entries(setup.path()).len(),
        closed + 1,
        "a second list that names it changes nothing"
    );
    assert_eq!(setup.counted(), [500]);
}

/// A list read with another item than the connection has now, as after a repair that changed it, says nothing about the accounts of the connection.
#[tokio::test]
async fn a_list_of_another_item_opens_no_account_and_changes_no_time() {
    let setup = setup();
    set_left_out(setup.path(), setup.connection, setup.account, at(0), at(0));
    setup.list_poll(&[], list_of("item-1", &[]), 2 * DAY).await;
    assert!(setup.close(setup.account, 2 * DAY).await.unwrap());
    let opened = setup
        .database
        .record_listed(
            setup.connection,
            "item-2".to_owned(),
            vec!["account-checking-1".to_owned()],
            at(3 * DAY),
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(opened, None);
    assert!(account_closed(setup.path(), setup.account));
    assert_eq!(
        list_times(setup.path(), setup.account),
        (
            Some(at(0).as_millisecond()),
            Some(at(2 * DAY).as_millisecond())
        )
    );
}

/// A list that arrives after the owner removed the connection says nothing about the accounts stored now.
#[tokio::test]
async fn a_list_that_arrives_after_the_owner_removed_the_connection_opens_no_account() {
    let setup = setup();
    set_left_out(setup.path(), setup.connection, setup.account, at(0), at(0));
    let gate = Arc::new(tokio::sync::Notify::new());
    let list = list_of("item-1", &["account-checking-1"]).once(&gate);
    let fake = serve_polls(
        list,
        vec![page("history_complete.json"), item_get_with_consent(None)],
    )
    .await;
    let client = fake.client();
    let remove = async {
        while fake.received() < 3 {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        setup
            .database
            .remove_connection(setup.connection, at(1))
            .await
            .unwrap()
            .unwrap();
        gate.notify_one();
    };
    let (reports, ()) = tokio::join!(poll(&setup.database, &client, at(1)), remove);
    assert!(!reports.unwrap()[0].failed());
    assert!(account_closed(setup.path(), setup.account));
    assert_eq!(
        list_times(setup.path(), setup.account),
        (Some(at(0).as_millisecond()), Some(at(0).as_millisecond()))
    );
}
